//! Live preview: a small model transcribes while you speak, so the words can be shown
//! at the caret before you let go. It never changes what is pasted: Parakeet still decodes the
//! dictation, and each chunk Parakeet decodes at a pause replaces the preview's words for that
//! stretch, so the caption firms up as you go.

pub use crate::model_fetch::is_installed;
use crate::model_fetch::MODEL_FILES as FILES;
use anyhow::{anyhow, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub enum PreviewCmd {
    /// A dictation started: forget the last one.
    Start,
    /// Mic audio, 16 kHz mono, as the pipeline receives it.
    Audio(Vec<f32>),
    /// Parakeet decoded the speech up to here (at a pause); its text stands for that stretch.
    Commit(String),
    /// The key was let go or the dictation cancelled: no more text until the next Start.
    Stop,
}

/// No words before this much audio: a fragment decodes to noise.
const FIRST: usize = 16_000 / 2;
/// Decode again after this much new audio. Streaming models were tried first: Kroko only
/// updates every 1.3 s, so a short dictation showed nothing (Windows laptop, 2026-10-28).
const EVERY: usize = 16_000 * 4 / 10;
/// Decode at most the last this-much: the caption shows only the end, and the time a decode
/// takes grows with its length (8 s took 0.35 s on 2 threads of a 4-core cloud VM).
const WINDOW: usize = 16_000 * 8;
/// Recognition threads: the final decode keeps the rest of the cores.
const THREADS: i32 = 2;

/// A small Parakeet (110M) that re-reads the speech since the last commit as it grows, the way
/// FluidVoice previews with offline models. It never streams, so its text is cased and
/// punctuated like the final.
pub struct Engine {
    rec: OfflineRecognizer,
    audio: PreviewAudio,
}

/// The preview only rereads the most recent eight seconds. Count new samples separately
/// so the decode cadence doesn't change when the window fills.
#[derive(Default)]
struct PreviewAudio {
    samples: VecDeque<f32>,
    fresh: usize,
}

impl PreviewAudio {
    fn push(&mut self, samples: &[f32]) {
        crate::audio::push_recent(&mut self.samples, samples, WINDOW);
        self.fresh += samples.len();
    }

    fn due(&mut self) -> Option<&[f32]> {
        if self.samples.len() < FIRST || self.fresh < EVERY {
            return None;
        }
        self.fresh = 0;
        Some(self.samples.make_contiguous())
    }

    fn restart(&mut self) {
        self.samples.clear();
        self.fresh = 0;
    }
}

impl Engine {
    pub fn load(dir: &Path) -> Result<Engine> {
        for f in FILES {
            if !crate::model_fetch::nonempty_file(&dir.join(f)) {
                return Err(anyhow!("preview model file missing: {}", dir.join(f).display()));
            }
        }
        let p = |f: &str| Some(dir.join(f).to_string_lossy().into_owned());
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer.encoder = p(FILES[0]);
        config.model_config.transducer.decoder = p(FILES[1]);
        config.model_config.transducer.joiner = p(FILES[2]);
        config.model_config.tokens = p(FILES[3]);
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.num_threads = THREADS;
        config.model_config.provider = Some("cpu".into());
        let t0 = Instant::now();
        let rec = OfflineRecognizer::create(&config).ok_or_else(|| anyhow!("create preview recognizer from {}", dir.display()))?;
        log::info!("preview model loaded in {:.2}s", t0.elapsed().as_secs_f32());
        Ok(Engine { rec, audio: PreviewAudio::default() })
    }

    fn decode_due(&mut self) -> Option<String> {
        let samples = self.audio.due()?;
        let stream = self.rec.create_stream();
        stream.accept_waveform(16_000, samples);
        self.rec.decode(&stream);
        Some(stream.get_result().map(|r| r.text.trim().to_string()).unwrap_or_default())
    }
}

/// Parakeet chunks kept in the caption's text; each is at least 3 s of speech.
const RECENT_CHUNKS: usize = 2;

/// The preview's raw text: Parakeet's chunks so far, then the preview model's words since.
#[derive(Debug, Default)]
pub struct Composer {
    committed: Vec<String>,
    tail: String,
}

impl Composer {
    pub fn reset(&mut self) {
        self.committed.clear();
        self.tail.clear();
    }

    /// Parakeet's text for the speech up to the last pause; the live words for it are dropped.
    pub fn commit(&mut self, text: String) {
        if !text.is_empty() {
            if self.committed.len() == RECENT_CHUNKS {
                self.committed.remove(0);
            }
            self.committed.push(text);
        }
        self.tail.clear();
    }

    pub fn tail(&mut self, text: String) {
        self.tail = text;
    }

    fn append_tail(&self, mut head: String) -> String {
        if !self.tail.is_empty() {
            if !head.is_empty() {
                head.push(' ');
            }
            head.push_str(&self.tail);
        }
        head
    }

    pub fn raw(&self) -> String {
        self.append_tail(self.committed.join(" "))
    }
}

/// Runs the preview on its own thread, so it keeps up while Parakeet decodes a chunk. `clean`
/// shapes the raw text as a paste would be; `out` gets each new caption. The model loads on the
/// first Start, and again after `idle_unload` without one (zero: never unloaded).
pub fn spawn<C, O>(dir: PathBuf, idle_unload: Duration, clean: C, rx: Receiver<PreviewCmd>, out: O) -> JoinHandle<()>
where
    C: Fn(&str) -> String + Send + 'static,
    O: Fn(String) + Send + 'static,
{
    thread::Builder::new()
        .name("preview".into())
        .spawn(move || {
            let mut engine: Option<Engine> = None;
            // a load that failed isn't retried until Murmur restarts; it would fail every dictation
            let mut broken = false;
            let mut active = false;
            let mut text = Composer::default();
            let mut sent = String::new();
            let mut last_used = Instant::now();
            let mut next: Option<PreviewCmd> = None;
            let mut stats = Stats::default();
            loop {
                let cmd = match next.take() {
                    Some(c) => c,
                    None => match rx.recv_timeout(Duration::from_secs(30)) {
                        Ok(c) => c,
                        Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => {
                            if !idle_unload.is_zero() && !active && engine.is_some() && last_used.elapsed() > idle_unload {
                                log::info!("unloading preview model after idle");
                                engine = None;
                            }
                            continue;
                        }
                    },
                };
                match cmd {
                    PreviewCmd::Start => {
                        last_used = Instant::now();
                        stats = Stats { pressed: Some(last_used), ..Stats::default() };
                        text.reset();
                        sent.clear();
                        if engine.is_none() && !broken && is_installed(&dir) {
                            match Engine::load(&dir) {
                                Ok(e) => engine = Some(e),
                                Err(e) => {
                                    log::error!("preview: {e:#}");
                                    broken = true;
                                }
                            }
                        }
                        if let Some(e) = engine.as_mut() {
                            e.audio.restart();
                        }
                        active = engine.is_some();
                    }
                    PreviewCmd::Audio(samples) => {
                        let Some(e) = engine.as_mut().filter(|_| active) else { continue };
                        e.audio.push(&samples);
                        // a slow machine falls behind: take everything queued in one decode
                        loop {
                            match rx.try_recv() {
                                Ok(PreviewCmd::Audio(more)) => e.audio.push(&more),
                                Ok(other) => {
                                    next = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        // A queued Commit or Start supersedes this audio window; Stop still
                        // flushes any pending audio sent before it.
                        if matches!(next, Some(PreviewCmd::Commit(_) | PreviewCmd::Start)) {
                            continue;
                        }
                        let t0 = Instant::now();
                        if let Some(heard) = e.decode_due() {
                            stats.decoded(t0.elapsed(), !heard.is_empty());
                            if heard != text.tail {
                                text.tail(heard);
                                emit(&text, &clean, &mut sent, &out);
                            }
                        }
                    }
                    PreviewCmd::Commit(t) => {
                        if let (true, Some(e)) = (active, engine.as_mut()) {
                            text.commit(t);
                            e.audio.restart();
                            emit(&text, &clean, &mut sent, &out);
                        }
                    }
                    PreviewCmd::Stop => {
                        if active {
                            stats.log();
                        }
                        active = false;
                        last_used = Instant::now();
                    }
                }
            }
        })
        .expect("spawn preview")
}

/// One dictation's preview timing, logged on Stop: a slow machine shows here as late first words
/// or decodes slower than the 0.4 s between them.
#[derive(Default)]
struct Stats {
    pressed: Option<Instant>,
    updates: u32,
    slowest: Duration,
    /// time from the key press to the first words
    first_words: Option<Duration>,
}

impl Stats {
    fn decoded(&mut self, took: Duration, words: bool) {
        self.updates += 1;
        self.slowest = self.slowest.max(took);
        if words && self.first_words.is_none() {
            self.first_words = self.pressed.map(|p| p.elapsed());
        }
    }

    fn log(&self) {
        let first = self.first_words.map_or("none".to_string(), |d| format!("{:.2}s", d.as_secs_f32()));
        log::info!("preview: {} updates, first words after {first}, slowest {}ms", self.updates, self.slowest.as_millis());
    }
}

/// Sends the caption if it changed. When committed chunks already end a sentence, clean the live
/// tail separately so an unfinalized lowercase fragment doesn't drop the committed period.
fn emit(text: &Composer, clean: &impl Fn(&str) -> String, sent: &mut String, out: &impl Fn(String)) {
    let committed = text.committed.join(" ");
    let caption = if !committed.is_empty() && !text.tail.is_empty() && committed.ends_with(['.', '?', '!']) {
        let head = clean(&committed);
        let tail = clean(&text.tail);
        match (head.is_empty(), tail.is_empty()) {
            (true, true) => String::new(),
            (false, true) => head,
            (true, false) => tail,
            (false, false) => format!("{head} {tail}"),
        }
    } else {
        let raw = text.append_tail(committed);
        if raw.is_empty() { String::new() } else { clean(&raw) }
    };
    if caption != *sent {
        *sent = caption.clone();
        out(caption);
    }
}

/// The end of `text` that fits in `max` characters, cut at a word and led by an ellipsis, so the
/// words being spoken stay in view.
pub fn tail_of(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    // Walk only the visible suffix. Keep the first word if it fits exactly.
    let mut chars = text.char_indices().rev();
    let Some((boundary, previous)) = chars.nth(max - 1) else { return text.to_string() };
    if boundary == 0 {
        return text.to_string();
    }
    let mut keep = &text[boundary + previous.len_utf8()..];
    if !previous.is_whitespace() {
        if let Some((_, rest)) = keep.split_once(char::is_whitespace) {
            if !rest.is_empty() {
                keep = rest;
            }
        }
    }
    format!("…{}", keep.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cleanup, config::Config, context::Profile, dictionary::Dictionary, snippets::Snippets};
    use sherpa_onnx::Wave;

    #[test]
    fn committed_chunks_come_before_the_live_words() {
        let mut c = Composer::default();
        c.tail("so I wanted".into());
        assert_eq!(c.raw(), "so I wanted");
        c.commit("So I wanted to set up the meeting.".into());
        assert_eq!(c.raw(), "So I wanted to set up the meeting.");
        c.tail("Can you".into());
        assert_eq!(c.raw(), "So I wanted to set up the meeting. Can you");
    }

    #[test]
    fn only_the_last_chunks_are_kept() {
        let mut c = Composer::default();
        for t in ["One.", "Two.", "Three."] {
            c.commit(t.into());
        }
        c.tail("four".into());
        assert_eq!(c.committed.len(), RECENT_CHUNKS);
        assert_eq!(c.raw(), "Two. Three. four");
    }

    #[test]
    fn an_empty_commit_still_drops_the_live_words() {
        let mut c = Composer::default();
        c.tail("um".into());
        c.commit(String::new());
        assert_eq!(c.raw(), "");
    }

    #[test]
    fn reset_forgets_the_last_dictation() {
        let mut c = Composer::default();
        c.commit("Hello.".into());
        c.tail("there".into());
        c.reset();
        assert_eq!(c.raw(), "");
    }

    #[test]
    fn exact_word_boundary_and_tiny_caption_limits() {
        assert_eq!(tail_of("first café now", 9), "…café now");
        assert_eq!(tail_of("first café now", 1), "…");
        assert_eq!(tail_of("first café now", 0), "");
    }

    #[test]
    fn short_text_is_shown_whole() {
        assert_eq!(tail_of("Send it Friday.", 40), "Send it Friday.");
    }

    #[test]
    fn long_text_keeps_its_end_from_a_word() {
        let t = tail_of("the quick brown fox jumps over the lazy dog", 20);
        assert_eq!(t, "…over the lazy dog");
        assert!(t.chars().count() <= 20);
    }

    #[test]
    fn one_long_word_is_cut_not_dropped() {
        assert_eq!(tail_of("abcdefghijklmnop", 6), "…lmnop");
    }

    #[test]
    fn emit_skips_unchanged_text() {
        let sent_log = std::cell::RefCell::new(Vec::new());
        let out = |s: String| sent_log.borrow_mut().push(s);
        let clean = |s: &str| s.to_uppercase();
        let mut sent = String::new();
        let mut c = Composer::default();
        c.tail("hi".into());
        emit(&c, &clean, &mut sent, &out);
        emit(&c, &clean, &mut sent, &out);
        c.tail("hi there".into());
        emit(&c, &clean, &mut sent, &out);
        assert_eq!(*sent_log.borrow(), vec!["HI".to_string(), "HI THERE".to_string()]);
    }

    #[test]
    fn the_first_decode_waits_for_half_a_second_then_every_400_ms() {
        let mut audio = PreviewAudio::default();
        for n in [FIRST, EVERY] {
            audio.push(&vec![0.0; n - 1]);
            assert!(audio.due().is_none());
            audio.push(&[0.0]);
            assert!(audio.due().is_some());
        }
    }

    #[test]
    fn preview_rolls_over_without_changing_cadence_and_restarts_empty() {
        let mut audio = PreviewAudio::default();
        let input: Vec<f32> = (0..WINDOW * 3).map(|n| n as f32).collect();
        audio.push(&input[..2 * WINDOW]);
        assert_eq!(audio.due().unwrap(), &input[WINDOW..2 * WINDOW]);
        for chunk in input[2 * WINDOW..].chunks(EVERY) {
            audio.push(&chunk[..EVERY - 1]);
            assert!(audio.due().is_none());
            audio.push(&chunk[EVERY - 1..]);
            let end = chunk[EVERY - 1] as usize + 1;
            assert_eq!(audio.due().unwrap(), &input[end - WINDOW..end]);
        }
        audio.push(&[1.0; 100]);
        audio.restart();
        assert!(audio.samples.is_empty());
        assert_eq!(audio.fresh, 0);
    }

    /// The preview model on the speech WAV it ships with: words arrive before the audio ends.
    #[test]
    fn engine_hears_words_while_audio_streams() {
        let dir = Config::default().preview_model_dir();
        let wav = dir.join("test_wavs").join("0.wav");
        if !is_installed(&dir) || !wav.exists() {
            eprintln!("preview model not installed; skipped");
            return;
        }
        let wave = Wave::read(&wav.to_string_lossy()).expect("read wav");
        let mut e = Engine::load(&dir).unwrap();
        let mut texts = Vec::new();
        for c in wave.samples().chunks(1_600) {
            let t0 = Instant::now();
            e.audio.push(c);
            if let Some(t) = e.decode_due() {
                texts.push((e.audio.samples.len() as f32 / 16_000.0, t0.elapsed().as_millis(), t));
            }
        }
        for (at, ms, t) in &texts {
            eprintln!("{at:.1}s [{ms}ms] {t}");
        }
        let (first_at, _, first) = texts.iter().find(|(_, _, t)| !t.is_empty()).expect("words while streaming");
        assert!(*first_at <= 1.5, "first words by 1.5 s of audio, got {first_at} s: {first}");
    }

    /// The preview thread on the WAV its model ships with, fed in 100 ms chunks the way the mic
    /// does, with a commit halfway as the pipeline sends at a pause: captions arrive while the audio
    /// streams, the committed text replaces the live words for its stretch, and Stop ends them.
    #[test]
    fn captions_follow_the_speech_and_take_committed_text() {
        let cfg = Config::default();
        let dir = cfg.preview_model_dir();
        let wav = dir.join("test_wavs").join("0.wav");
        if !is_installed(&dir) || !wav.exists() {
            eprintln!("preview model not installed; skipping");
            return;
        }
        let wave = Wave::read(&wav.to_string_lossy()).expect("read wav");
        let dict = Dictionary::seed();
        let clean_cfg = cfg.clone();
        let clean = move |raw: &str| cleanup::clean(raw, &dict, &Snippets::default(), &clean_cfg, Profile::Plain);
        let (tx, rx) = crossbeam_channel::unbounded();
        let (out_tx, out_rx) = crossbeam_channel::unbounded::<String>();
        let handle = spawn(dir, Duration::ZERO, clean, rx, move |t| {
            let _ = out_tx.send(t);
        });
        tx.send(PreviewCmd::Start).unwrap();
        let samples = wave.samples();
        let half = samples.len() / 2;
        for c in samples[..half].chunks(1_600) {
            tx.send(PreviewCmd::Audio(c.to_vec())).unwrap();
        }
        // wait for the first half's words, as a live dictation would show them
        let early = out_rx.recv_timeout(Duration::from_secs(60)).expect("a caption during the first half");
        eprintln!("early: {early}");
        tx.send(PreviewCmd::Commit("Um, committed words here.".into())).unwrap();
        for c in samples[half..].chunks(1_600) {
            tx.send(PreviewCmd::Audio(c.to_vec())).unwrap();
        }
        tx.send(PreviewCmd::Stop).unwrap();
        // a later caption than any sent before Stop can't come: collect until the thread goes quiet
        drop(tx);
        handle.join().unwrap();
        let captions: Vec<String> = out_rx.try_iter().collect();
        eprintln!("{captions:#?}");
        let last = captions.last().expect("captions after the commit");
        assert!(last.starts_with("Committed words here."), "cleaned committed text leads: {last}");
        assert!(last.len() > "Committed words here.".len(), "live words follow it: {last}");
        assert!(!last.contains("Ask not what your country can do for you. Ask not"), "no repeat of the first half");
    }
}
