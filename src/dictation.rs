//! One recording's speech: buffered between VAD segments and decoded in chunks at long pauses.
//! The model punctuates each chunk as if it were whole, so a chunk can end with a period where
//! the speaker only paused ("demons that are. being spawned"), or start the next with a capital
//! ("because the Spring is squeaking"). Each split is checked by decoding
//! the audio on both sides of it together, and the chunks are joined the way the model punctuates
//! them when it hears both sides.

use crate::stt::Recognizer;
use crate::vad::Segment;
use std::time::Instant;

/// Silence inserted between VAD segments so the model hears the pause but sees one utterance.
const SEGMENT_GAP: usize = 16_000 * 200 / 1000;
/// Long recordings are decoded in chunks while they are still being made: whole-utterance
/// decode time and memory grow faster than the audio (283 s took 56 s and 3 GB).
const CHUNK_MIN: usize = 16_000 * 20;
/// The VAD force-splits speech at 15 s (`max_speech_duration`); a segment this long may end
/// mid-word, so a chunk only ends on a segment shorter than this.
const NATURAL_MAX: usize = 16_000 * 14;
/// A pause this long usually ends a sentence, so decoding there doesn't put a period mid-sentence
/// the way decoding at every 500 ms VAD pause did. 1 s still split a sentence at a short
/// hesitation (Mac, 2026-10-28).
const LONG_PAUSE: usize = 16_000 * 16 / 10;
/// Less speech than this waits for the next pause: a short fragment decodes poorly on its own.
const PAUSE_MIN: usize = 16_000 * 3;
/// Audio from each side of a split decoded together to judge it: enough for a few words.
const SEAM_SIDE: usize = 16_000 * 3;

/// True when the buffered speech is long enough to decode now and the last segment ended at a pause.
fn chunk_ready(buffered: usize, last_segment: usize) -> bool {
    buffered >= CHUNK_MIN && last_segment < NATURAL_MAX
}

/// True when the speaker has paused long enough to decode what's buffered while they're quiet,
/// so a release only waits for the speech after the last long pause.
fn pause_ready(buffered: usize, quiet: usize) -> bool {
    buffered >= PAUSE_MIN && quiet >= LONG_PAUSE
}

#[derive(Default)]
pub struct Dictation {
    /// Speech not yet decoded.
    buf: Vec<f32>,
    /// Speech heard in the whole recording, without the gaps and pre-roll.
    speech_samples: usize,
    /// Text of the chunks already decoded.
    texts: Vec<String>,
    /// The end of the last decoded chunk's audio, for checking the split after it.
    seam_tail: Vec<f32>,
}

impl Dictation {
    pub fn clear(&mut self) {
        *self = Dictation::default();
    }

    /// Speech not yet decoded, in samples.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    pub fn speech_samples(&self) -> usize {
        self.speech_samples
    }

    /// Segments are buffered, not transcribed: the model punctuates whatever it is
    /// given as a full sentence, so per-segment decoding turned every pause into a period.
    /// Returns the speech length of the last segment, 0 if there were none.
    pub fn add(&mut self, segs: Vec<Segment>) -> usize {
        let mut last = 0;
        for s in segs {
            last = s.speech;
            self.speech_samples += last;
            if self.buf.is_empty() {
                self.buf = s.samples;
            } else {
                self.buf.reserve(SEGMENT_GAP + s.samples.len());
                self.buf.extend(std::iter::repeat_n(0.0, SEGMENT_GAP));
                self.buf.extend(s.samples);
            }
        }
        last
    }

    /// True when what's buffered should be decoded now, mid-recording: the speaker has been
    /// `quiet` this long, and the segment that just ended (0 if none did) was `last` long.
    pub fn ready(&self, quiet: usize, last: usize) -> bool {
        // chunk_ready judges the segment that just ended, so it waits for one to arrive
        pause_ready(self.buf.len(), quiet) || (last > 0 && chunk_ready(self.buf.len(), last))
    }

    /// Decodes the buffered speech and keeps its text. Returns the chunk's text as decoded, before
    /// the split before it is checked, and the milliseconds that check took.
    pub fn decode(&mut self, rec: &Recognizer) -> (String, u128) {
        self.decode_chunk(rec, true)
    }

    /// The last chunk still checks its leading split, but has no following split
    /// to save three seconds of audio for.
    pub fn decode_final(&mut self, rec: &Recognizer) -> u128 {
        self.decode_chunk(rec, false).1
    }

    fn decode_chunk(&mut self, rec: &Recognizer, more: bool) -> (String, u128) {
        let mut text = rec.transcribe(&self.buf);
        let mut split_ms = 0;
        if !text.is_empty() {
            let mut next = if more { text.clone() } else { std::mem::take(&mut text) };
            // a sentence end before the split or a capital after it may be the model's, not the speaker's
            if let Some(prev) = self.texts.last_mut().filter(|p| suspect_seam(p, &next) && !self.seam_tail.is_empty()) {
                let t0 = Instant::now();
                let seam = &mut self.seam_tail;
                seam.extend(std::iter::repeat_n(0.0, SEGMENT_GAP));
                seam.extend_from_slice(&self.buf[..self.buf.len().min(SEAM_SIDE)]);
                let joined = join_seam(prev, &next, &rec.transcribe(seam));
                split_ms = t0.elapsed().as_millis();
                log::info!("split: {} in {split_ms} ms", if joined.is_some() { "one sentence" } else { "kept" });
                if let Some((p, n)) = joined {
                    *prev = p;
                    next = n;
                }
            }
            self.texts.push(next);
            self.seam_tail.clear();
            if more {
                self.seam_tail.extend_from_slice(&self.buf[self.buf.len().saturating_sub(SEAM_SIDE)..]);
            }
        }
        self.buf = Vec::new();
        (text, split_ms)
    }

    /// Ends the last chunk's text with a period, as the model sometimes does at a pause: for
    /// replaying a recording the model happened not to end that way.
    #[doc(hidden)]
    pub fn end_with_period(&mut self) {
        if let Some(t) = self.texts.last_mut().filter(|t| !t.ends_with(['.', '?', '!'])) {
            t.push('.');
        }
    }

    /// The whole recording's text, which leaves this empty.
    pub fn take_text(&mut self) -> String {
        let text = if self.texts.len() == 1 { self.texts.pop().unwrap() } else { self.texts.join(" ") };
        self.clear();
        text
    }
}

/// True when a chunk split may have been punctuated or capitalised by the model rather than the speaker.
fn suspect_seam(prev: &str, next: &str) -> bool {
    prev.ends_with(['.', '?', '!']) || next.starts_with(char::is_uppercase)
}

fn bare(tok: &str) -> String {
    tok.chars().filter(|c| c.is_alphanumeric() || *c == '\'').flat_map(char::to_lowercase).collect()
}

/// Replaces the first sentence-ending '.' (not part of an ellipsis or word like "3.5") with '?'.
fn move_question_mark(text: &str) -> String {
    let bytes = text.as_bytes();
    for (i, ch) in text.char_indices() {
        if ch == '.' {
            let prev_dot = i > 0 && bytes[i - 1] == b'.';
            let next_byte = bytes.get(i + 1).copied();
            let at_end = next_byte.is_none_or(|b| b.is_ascii_whitespace());
            let abbrev = text[..=i]
                .split_whitespace()
                .next_back()
                .is_some_and(|tok| crate::lists::shortened(tok).is_some());
            if !prev_dot && at_end && !abbrev {
                let mut out = String::with_capacity(text.len());
                out.push_str(&text[..i]);
                out.push('?');
                out.push_str(&text[i + 1..]);
                return out;
            }
        } else if matches!(ch, '?' | '!') {
            return text.to_string();
        }
    }
    text.to_string()
}

/// `prev` and `next`, two chunks either side of a split, joined as one sentence when `heard`, the audio across the split decoded together, has no sentence end
/// between `prev`'s last word and `next`'s first. None keeps the sentence break, also when `heard`
/// doesn't have those two words side by side.
pub fn join_seam(prev: &str, next: &str, heard: &str) -> Option<(String, String)> {
    let last = bare(prev.split_whitespace().last()?);
    let first = bare(next.split_whitespace().next()?);
    if last.is_empty() || first.is_empty() {
        return None;
    }
    let toks: Vec<&str> = heard.split_whitespace().collect();
    let i = toks.windows(2).rposition(|w| bare(w[0]) == last && bare(w[1]) == first)?;
    let (end, start) = (toks[i], toks[i + 1]);
    if end.ends_with(['.', '?', '!']) {
        return None;
    }
    // the model's own mark at the split, a comma or nothing
    let mark = if end.ends_with(',') { "," } else { "" };
    let was_question = prev.ends_with('?');
    let joined_prev = format!("{}{mark}", prev.trim_end_matches(['.', '?', '!', ',']));
    let mut joined_next = if start.starts_with(char::is_lowercase) {
        let mut c = next.chars();
        c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default()
    } else {
        next.to_string()
    };
    if was_question {
        joined_next = move_question_mark(&joined_next);
    }
    Some((joined_prev, joined_next))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(prev: &str, next: &str, heard: &str) -> Option<String> {
        join_seam(prev, next, heard).map(|(p, n)| format!("{p} {n}"))
    }

    #[test]
    fn a_pause_mid_sentence_joins_the_chunks() {
        // Jeff, 2026-12-03: a 1.6 s pause after "that are"
        assert_eq!(
            joined("It literally feels like a fight against demons that are.", "being spawned from my own heart and mind.", "against demons that are being spawned from"),
            Some("It literally feels like a fight against demons that are being spawned from my own heart and mind.".into())
        );
    }

    #[test]
    fn the_models_comma_at_the_split_is_kept() {
        assert_eq!(
            joined("We finished working through multiple builds.", "I noticed something else.", "through multiple builds, I noticed something"),
            Some("We finished working through multiple builds, I noticed something else.".into())
        );
    }

    #[test]
    fn a_capital_the_model_hears_mid_sentence_is_kept() {
        assert_eq!(joined("I sent it to.", "Bob yesterday.", "sent it to Bob yesterday"), Some("I sent it to Bob yesterday.".into()));
    }

    #[test]
    fn a_capital_the_model_drops_mid_sentence_is_lowered() {
        assert_eq!(joined("The demons that are.", "Being spawned.", "demons that are being spawned"), Some("The demons that are being spawned.".into()));
    }

    #[test]
    fn a_capital_after_a_split_mid_sentence_is_lowered() {
        // Jeff, 2026-12-03: a pause after "because the"
        assert_eq!(
            joined("I was going to call the guy who fixed our garage door last spring because the", "Spring is squeaking again.", "spring because the spring is squeaking"),
            Some("I was going to call the guy who fixed our garage door last spring because the spring is squeaking again.".into())
        );
    }

    #[test]
    fn a_comma_is_not_doubled() {
        assert_eq!(joined("When it rained,", "We stayed in.", "when it rained, we stayed"), Some("When it rained, we stayed in.".into()));
    }

    #[test]
    fn a_sentence_end_heard_across_the_split_stays() {
        assert_eq!(joined("That build passed.", "Now ship it.", "build passed. Now ship it"), None);
        assert_eq!(joined("Did it pass.", "Ship it.", "did it pass? Ship it"), None);
    }

    #[test]
    fn words_missing_from_the_seam_keep_the_break() {
        assert_eq!(joined("The demons that are.", "being spawned.", "the demons there being spawned"), None);
    }

    #[test]
    fn the_last_match_is_judged() {
        // "it. so" earlier in the seam audio is a real sentence end; the split is at the second
        assert_eq!(joined("Do it. So we do it.", "so we can ship.", "do it. So we do it so we can ship"), Some("Do it. So we do it so we can ship.".into()));
    }

    #[test]
    fn short_recordings_are_never_chunked() {
        assert!(!chunk_ready(16_000 * 19, 16_000 * 2));
    }

    #[test]
    fn long_buffer_chunks_at_a_natural_pause() {
        assert!(chunk_ready(16_000 * 25, 16_000 * 6));
    }

    #[test]
    fn force_split_segment_does_not_end_a_chunk() {
        assert!(!chunk_ready(16_000 * 25, 16_000 * 15));
    }

    #[test]
    fn long_pause_decodes_what_is_buffered() {
        assert!(pause_ready(16_000 * 5, LONG_PAUSE));
    }

    #[test]
    fn short_pause_keeps_buffering() {
        assert!(!pause_ready(16_000 * 5, 16_000 * 6 / 10));
        // a hesitation mid-sentence: decoding here would end the sentence with a period
        assert!(!pause_ready(16_000 * 5, 16_000 * 12 / 10));
    }

    #[test]
    fn short_fragment_waits_for_more_speech() {
        assert!(!pause_ready(16_000 * 2, 16_000 * 2));
    }

    #[test]
    fn a_question_mark_split_mid_sentence_joins_and_moves_the_mark() {
        assert!(suspect_seam("Should we start a new master orchestrator?", "to pick up the remaining Jira items."));
        assert!(suspect_seam("Wait!", "what happened."));
        assert!(!suspect_seam("when it rained,", "we stayed in."));
        // Jeff, 2026-12-06: pause after "orchestrator" produced "? to pick up..."
        assert_eq!(
            joined(
                "Should we start a new master orchestrator?",
                "to pick up the remaining Jira items.",
                "new master orchestrator to pick up the remaining"
            ),
            Some("Should we start a new master orchestrator to pick up the remaining Jira items?".into())
        );
        // Jeff, 2026-12-06: pause after "against" produced "? three branches..."
        assert_eq!(
            joined(
                "Can you give me a count of PRs merged against?",
                "three branches in two repositories.",
                "PRs merged against three branches in"
            ),
            Some("Can you give me a count of PRs merged against three branches in two repositories?".into())
        );
        // Multi-sentence continuation moves "?" only to the first sentence end.
        assert_eq!(
            joined(
                "Should we start a new orchestrator?",
                "to pick up the items. Thanks.",
                "new orchestrator to pick up"
            ),
            Some("Should we start a new orchestrator to pick up the items? Thanks.".into())
        );
        // Trailing non-comma punctuation is never doubled, and abbreviations keep their period.
        assert_eq!(joined("Check (foo).", "now.", "check (foo) now"), Some("Check (foo) now.".into()));
        assert_eq!(
            joined("Can we meet?", "Dr. Smith tomorrow.", "can we meet Dr. Smith tomorrow"),
            Some("Can we meet Dr. Smith tomorrow?".into())
        );
    }
}
