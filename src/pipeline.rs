use crate::cleanup;
use crate::config::Config;
use crate::context::{self, Profile};
use crate::dictionary::{self, Dictionary, DictionaryFile};
use crate::history::Entry;
use crate::inject;
use crate::notice::{self, FileProblem};
use crate::preview::PreviewCmd;
use crate::snippets::SnippetFile;
use crate::stt::Recognizer;
use crate::vad::Vad;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub enum PipelineCmd {
    Start,
    /// Carries the moment the hotkey was released, for the release-to-text timing.
    Stop(Instant),
    /// Like Stop, but the words are an instruction for the selected text, which they rewrite.
    Edit(Instant),
    Abort,
    Audio(Vec<f32>),
    Shutdown,
}

pub enum PipelineMsg {
    Processing,
    Done(Entry),
    /// "Scratch that": nothing was pasted. `undo` when it was said on its own, so the
    /// dictation before it should come back out.
    Scratch { undo: bool },
    /// "Scratch that. <new text>": cleaned but not pasted. The app takes the last dictation back
    /// out, if it can, and pastes this in its place.
    Replace(Entry),
    /// Said above the pill: the dictation couldn't go ahead.
    Error(String),
    /// A settings file changed and is broken; the previous version stays in use.
    FileProblem(FileProblem),
}

/// A one-word answer ("yes", "done") can have under 300 ms of voiced speech.
const MIN_SPEECH_SAMPLES: usize = 16_000 * 120 / 1000;
// silence inserted between VAD segments so the model hears the pause but sees one utterance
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

/// True when the buffered speech is long enough to decode now and the last segment ended at a pause.
fn chunk_ready(buffered: usize, last_segment: usize) -> bool {
    buffered >= CHUNK_MIN && last_segment < NATURAL_MAX
}

/// True when the speaker has paused long enough to decode what's buffered while they're quiet,
/// so a release only waits for the speech after the last long pause.
fn pause_ready(buffered: usize, quiet: usize) -> bool {
    buffered >= PAUSE_MIN && quiet >= LONG_PAUSE
}

/// How many samples at the end of the recording came after the key was released: the mic stays
/// open for `RELEASE_TAIL`, however long the stop then waited behind a decode.
fn audio_after_release(queued: Duration) -> usize {
    queued.min(crate::app::RELEASE_TAIL).as_millis() as usize * 16
}

struct State {
    cfg: Config,
    dict: Arc<Mutex<Dictionary>>,
    snippets: SnippetFile,
    dict_file: DictionaryFile,
    tx: Sender<PipelineMsg>,
    vad: Option<Vad>,
    rec: Option<Recognizer>,
    speech: Vec<f32>,
    speech_samples: usize,
    /// Text of chunks already decoded during this recording.
    texts: Vec<String>,
    recording: bool,
    last_used: Instant,
    /// The live preview's thread, when it's on: it hears the same audio and each chunk's text.
    preview: Option<Sender<PreviewCmd>>,
    /// Names being read from the field dictated into, started as the key goes down.
    screen: Option<JoinHandle<Vec<String>>>,
}

impl State {
    fn ensure_loaded(&mut self) -> anyhow::Result<()> {
        if self.vad.is_none() {
            self.vad = Some(Vad::new(&self.cfg.vad_model_path(), self.cfg.min_silence_ms)?);
        }
        if self.rec.is_none() {
            self.rec = Some(Recognizer::load(&self.cfg.model_dir_path(), self.cfg.recognition_threads())?);
        }
        self.last_used = Instant::now();
        Ok(())
    }

    /// Segments are buffered, not transcribed: the model punctuates whatever it is
    /// given as a full sentence, so per-segment decoding turned every pause into a period.
    /// Returns the speech length of the last segment, 0 if there were none.
    fn collect_segments(&mut self, segs: Vec<crate::vad::Segment>) -> usize {
        let mut last = 0;
        for s in segs {
            last = s.speech;
            self.speech_samples += last;
            if !self.speech.is_empty() {
                self.speech.extend(std::iter::repeat_n(0.0, SEGMENT_GAP));
            }
            self.speech.extend(s.samples);
        }
        last
    }

    fn tell_preview(&self, cmd: PreviewCmd) {
        if let Some(p) = &self.preview {
            let _ = p.send(cmd);
        }
    }

    /// Decode the buffered speech and keep its text for the final paste.
    fn decode_chunk(&mut self) {
        if let Some(rec) = self.rec.as_ref() {
            let t0 = Instant::now();
            let before = crate::stt::Usage::now();
            let text = rec.transcribe(&self.speech);
            let ms = t0.elapsed().as_millis();
            // "slow" marks the stalls: what the process used across one says what it waited on
            let slow = if ms > 3 * crate::stt::expected_ms(self.speech.len()) { " slow" } else { "" };
            log::info!("chunk: {:.1}s audio decoded in {ms}ms{slow}{}", self.speech.len() as f32 / 16_000.0, before.spent());
            // mid-recording, at a pause: this text replaces the preview's words for the stretch
            if self.recording {
                self.tell_preview(PreviewCmd::Commit(text.clone()));
            }
            if !text.is_empty() {
                self.texts.push(text);
            }
        }
        self.speech.clear();
    }

    fn start(&mut self) {
        // first, so the preview model loads while the speech model does, not after it
        self.tell_preview(PreviewCmd::Start);
        if let Err(e) = self.ensure_loaded() {
            log::error!("load model: {e:#}");
            self.tell_preview(PreviewCmd::Stop);
            let _ = self.tx.send(PipelineMsg::Error(notice::MODEL_LOAD.into()));
            return;
        }
        self.vad.as_mut().unwrap().reset();
        crate::rewrite::warm(&self.cfg);
        // read while you speak: an Accessibility round trip to the app can take tens of ms
        self.screen = self.cfg.screen_words.then(|| {
            thread::spawn(|| crate::caret::field_text().map(|t| context::screen_words(&t)).unwrap_or_default())
        });
        self.speech.clear();
        self.speech_samples = 0;
        self.texts.clear();
        self.recording = true;
    }

    fn audio(&mut self, chunk: Vec<f32>) {
        if !self.recording {
            return;
        }
        if self.preview.is_some() {
            self.tell_preview(PreviewCmd::Audio(chunk.clone()));
        }
        let Some(vad) = self.vad.as_mut() else { return };
        let segs = vad.push(&chunk);
        let quiet = vad.quiet_samples();
        let last = self.collect_segments(segs);
        // chunk_ready judges the segment that just ended, so it waits for one to arrive
        if pause_ready(self.speech.len(), quiet) || (last > 0 && chunk_ready(self.speech.len(), last)) {
            self.decode_chunk();
        }
    }

    fn stop(&mut self, released: Instant, edit: bool) {
        if !self.recording {
            return;
        }
        let picked_up = Instant::now();
        self.recording = false;
        self.tell_preview(PreviewCmd::Stop);
        let _ = self.tx.send(PipelineMsg::Processing);
        // How long the words had all been in when the key came up. Decides whether a decode
        // started in that quiet could be done by then.
        let tail = audio_after_release(picked_up.duration_since(released));
        let quiet_ms = self.vad.as_ref().map_or(0, |v| v.voice_ended(tail) / 16);
        let segs = self.vad.as_mut().map(|v| v.flush()).unwrap_or_default();
        self.collect_segments(segs);
        // Both are Accessibility round trips to the app in front, so they run while the speech
        // decodes. Read at release: the profile belongs to the window that receives the text.
        // An edit pastes over the selection and needs neither.
        let screen = self.screen.take();
        let lookup = (!edit).then(|| {
            let cfg = self.cfg.clone();
            thread::spawn(move || {
                let profile = if cfg.format_by_context { context::detect(&cfg) } else { Profile::Plain };
                let before = crate::caret::char_before();
                // An app's first Accessibility query can come back empty while it builds its tree
                // (Outlook, 2026-11-20: 0 names at key-down, 24 once asked again), so ask again.
                let screen = screen.map(|h| h.join().unwrap_or_default()).map(|w| {
                    if w.is_empty() { crate::caret::field_text().map(|t| context::screen_words(&t)).unwrap_or_default() } else { w }
                });
                (profile, before, screen.unwrap_or_default())
            })
        });
        self.last_used = Instant::now();
        let tail_secs = self.speech.len() as f32 / 16_000.0;
        if self.speech_samples >= MIN_SPEECH_SAMPLES && !self.speech.is_empty() {
            self.decode_chunk();
        }
        let decoded = Instant::now();
        let raw = std::mem::take(&mut self.texts).join(" ");
        self.speech.clear();
        if raw.is_empty() {
            let _ = self.tx.send(PipelineMsg::Done(Entry { raw: String::new(), cleaned: String::new(), inject: None, at: Instant::now() }));
            return;
        }
        log::debug!("raw: {raw}");
        if edit {
            self.edit(raw);
            return;
        }
        if cleanup::scratches_itself(&raw, &self.cfg) {
            let undo = cleanup::is_scratch(&raw, &self.cfg);
            log::info!("scratch that (undo {undo})");
            let _ = self.tx.send(PipelineMsg::Scratch { undo });
            return;
        }
        if let Some(p) = self.snippets.refresh() {
            let _ = self.tx.send(PipelineMsg::FileProblem(p));
        }
        if let Some(p) = self.dict_file.refresh(&self.dict) {
            let _ = self.tx.send(PipelineMsg::FileProblem(p));
        }
        let (profile, before, screen) = lookup.and_then(|h| h.join().ok()).unwrap_or((Profile::Plain, None, Vec::new()));
        log::info!("profile: {}, {} names on screen", profile.name(), screen.len());
        let cleaned = {
            let d = self.dict.lock().unwrap_or_else(|e| e.into_inner());
            if screen.is_empty() {
                cleanup::clean(&raw, &d, &self.snippets.current, &self.cfg, profile)
            } else {
                cleanup::clean(&raw, &d.with_screen_words(screen), &self.snippets.current, &self.cfg, profile)
            }
        };
        let cleaned = crate::rewrite::rewrite(&self.cfg, &cleaned).unwrap_or(cleaned);
        let cleaned_at = Instant::now();
        if self.cfg.keep_corpus {
            murmur_lib::corpus::dictated(&raw, &cleaned, profile);
        }
        if cleanup::opens_with_scratch(&raw, &self.cfg) {
            log::info!("scratch that, then {} chars", cleaned.chars().count());
            let _ = self.tx.send(PipelineMsg::Replace(Entry { raw, cleaned, inject: None, at: Instant::now() }));
            return;
        }
        // paste falls back to typing the text in, so an error here is only logged
        let pasted = cleanup::spaced_after(before, &cleaned);
        let inject = inject::paste(&pasted).map_err(|e| log::error!("paste: {e:#}")).ok();
        let ms = |a: Instant, b: Instant| b.duration_since(a).as_millis();
        log::info!(
            "dictated {} chars, release_to_text_ms={} (queue {}, decode {} on {tail_secs:.1}s tail, clean {}, paste {}, voice ended {quiet_ms} ms before release)",
            cleaned.chars().count(),
            released.elapsed().as_millis(),
            ms(released, picked_up),
            ms(picked_up, decoded),
            ms(decoded, cleaned_at),
            cleaned_at.elapsed().as_millis()
        );
        let _ = self.tx.send(PipelineMsg::Done(Entry { raw, cleaned, inject, at: Instant::now() }));
    }

    /// Rewrites the selected text by the spoken instruction and pastes the result over it.
    fn edit(&mut self, instruction: String) {
        let Some(selected) = crate::caret::selected_text().filter(|s| !s.trim().is_empty()) else {
            let _ = self.tx.send(PipelineMsg::Error(notice::EDIT_NO_SELECTION.into()));
            return;
        };
        let t0 = Instant::now();
        let keep = self.dict.lock().unwrap_or_else(|e| e.into_inner()).terms_in(&selected);
        let result = crate::rewrite::edit(&self.cfg, &instruction, &selected, &keep);
        log::info!("edit: {} chars selected, {} in {} ms", selected.chars().count(), if result.is_ok() { "rewritten" } else { "failed" }, t0.elapsed().as_millis());
        match result {
            Ok(text) => {
                let inject = inject::paste(&text).map_err(|e| log::error!("paste: {e:#}")).ok();
                let _ = self.tx.send(PipelineMsg::Done(Entry { raw: instruction, cleaned: text, inject, at: Instant::now() }));
            }
            Err(e) => {
                log::warn!("edit: {e:#}");
                let _ = self.tx.send(PipelineMsg::Error(notice::EDIT_FAILED.into()));
            }
        }
    }

    fn abort(&mut self) {
        self.recording = false;
        self.screen = None;
        self.tell_preview(PreviewCmd::Stop);
        self.speech.clear();
        self.speech_samples = 0;
        self.texts.clear();
        if let Some(v) = self.vad.as_mut() {
            v.reset();
        }
        let _ = self.tx.send(PipelineMsg::Done(Entry { raw: String::new(), cleaned: String::new(), inject: None, at: Instant::now() }));
    }

    fn maybe_unload(&mut self) {
        let mins = self.cfg.idle_unload_minutes;
        if mins > 0 && !self.recording && self.rec.is_some() && self.last_used.elapsed() > Duration::from_secs(mins * 60) {
            log::info!("unloading model after idle");
            self.rec = None;
        }
    }
}

pub fn spawn(
    cfg: Config,
    dict: Arc<Mutex<Dictionary>>,
    snippets: SnippetFile,
    rx: Receiver<PipelineCmd>,
    tx: Sender<PipelineMsg>,
    preview: Option<Sender<PreviewCmd>>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("pipeline".into())
        .spawn(move || {
            let mut st = State { cfg, dict, snippets, dict_file: DictionaryFile::new(dictionary::path()), tx, vad: None, rec: None, speech: vec![], speech_samples: 0, texts: vec![], recording: false, last_used: Instant::now(), preview, screen: None };
            // Spec § Error handling: a panic is logged and the loop restarts; the tray survives.
            loop {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut st, &rx)));
                match result {
                    Ok(()) => break,
                    Err(_) => {
                        log::error!("pipeline panicked; restarting");
                        let _ = st.tx.send(PipelineMsg::Error(notice::RESTARTED.into()));
                        st.recording = false;
                        st.vad = None;
                        st.rec = None;
                    }
                }
            }
        })
        .expect("spawn pipeline")
}

/// Returns when Shutdown arrives or the channel closes.
fn run(st: &mut State, rx: &Receiver<PipelineCmd>) {
    loop {
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(PipelineCmd::Start) => st.start(),
            Ok(PipelineCmd::Audio(c)) => st.audio(c),
            Ok(PipelineCmd::Stop(at)) => st.stop(at, false),
            Ok(PipelineCmd::Edit(at)) => st.stop(at, true),
            Ok(PipelineCmd::Abort) => st.abort(),
            Ok(PipelineCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => st.maybe_unload(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_stop_that_waited_behind_a_decode_still_has_only_the_tail_after_release() {
        assert_eq!(audio_after_release(Duration::from_millis(4_184)), 1_600);
        assert_eq!(audio_after_release(Duration::from_millis(40)), 640);
    }

    #[test]
    fn short_fragment_waits_for_more_speech() {
        assert!(!pause_ready(16_000 * 2, 16_000 * 2));
    }
}
