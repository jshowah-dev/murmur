use crate::cleanup;
use murmur_lib::{code_names, shape};
use crate::config::Config;
use crate::context::{self, Profile};
use crate::dictionary::{self, Dictionary, DictionaryFile};
use murmur_lib::dictation::Dictation;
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
use std::time::{Duration, Instant, SystemTime};

pub enum PipelineCmd {
    Start(u64),
    /// Carries the dictation id and the moment the hotkey was released, for the release-to-text timing.
    Stop { id: u64, released: Instant, target: isize },
    Configure(Box<Config>, Option<Sender<PreviewCmd>>),
    /// Like Stop, but the words are an instruction for the selected text, which they rewrite.
    Edit { id: u64, released: Instant, target: isize },
    Abort(u64),
    Audio(Vec<f32>),
    Shutdown,
}

pub enum PipelineMsg {
    Processing(u64),
    Done(u64, Entry),
    /// "Scratch that": nothing was pasted. `undo` when it was said on its own, so the
    /// dictation before it should come back out.
    Scratch { id: u64, undo: bool, target: isize },
    /// "Scratch that. <new text>": cleaned but not pasted. The app takes the last dictation back
    /// out, if it can, and pastes this in its place.
    Replace(u64, Entry, isize),
    /// Said above the pill: the dictation couldn't go ahead.
    Error(u64, String),
    /// A settings file changed and is broken; the previous version stays in use.
    FileProblem(FileProblem),
}

/// A one-word answer ("yes", "done") can have under 300 ms of voiced speech.
const MIN_SPEECH_SAMPLES: usize = 16_000 * 120 / 1000;
/// How many samples at the end of the recording came after the key was released: the mic stays
/// open for `RELEASE_TAIL`, however long the stop then waited behind a decode.
fn audio_after_release(queued: Duration) -> usize {
    queued.min(crate::app::RELEASE_TAIL).as_millis() as usize * 16
}

/// What the field dictated into has on it: people's and product names, and file names.
#[derive(Default)]
struct Screen {
    names: Vec<String>,
    code: Vec<String>,
}

fn read_screen() -> Screen {
    crate::caret::field_text().map(|t| Screen { names: context::screen_words(&t), code: code_names::find(&t) }).unwrap_or_default()
}

struct State {
    cfg: Config,
    dict: Arc<Mutex<Dictionary>>,
    snippets: SnippetFile,
    dict_file: DictionaryFile,
    tx: Sender<PipelineMsg>,
    vad: Option<Vad>,
    rec: Option<Recognizer>,
    /// This recording's speech and the text of the chunks already decoded.
    speech: Dictation,
    recording: bool,
    dictation_id: u64,
    last_used: Instant,
    /// The live preview's thread, when it's on: it hears the same audio and each chunk's text.
    preview: Option<Sender<PreviewCmd>>,
    /// Names being read from the field dictated into, started as the key goes down.
    screen: Option<JoinHandle<Screen>>,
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
            let samples = self.speech.buffered();
            let (text, split_ms) = if self.recording {
                self.speech.decode(rec)
            } else {
                (String::new(), self.speech.decode_final(rec))
            };
            let ms = t0.elapsed().as_millis().saturating_sub(split_ms);
            // "slow" marks the stalls: what the process used across one says what it waited on
            let slow = if ms > 3 * crate::stt::expected_ms(samples) { " slow" } else { "" };
            log::info!("chunk: {:.1}s audio decoded in {ms}ms{slow}{}", samples as f32 / 16_000.0, before.spent());
            // mid-recording, at a pause: this text replaces the preview's words for the stretch
            if self.recording {
                self.tell_preview(PreviewCmd::Commit(text));
            }
        }
    }

    fn start(&mut self, id: u64) {
        self.dictation_id = id;
        // first, so the preview model loads while the speech model does, not after it
        self.tell_preview(PreviewCmd::Start);
        if let Err(e) = self.ensure_loaded() {
            log::error!("load model: {e:#}");
            self.tell_preview(PreviewCmd::Stop);
            let _ = self.tx.send(PipelineMsg::Error(id, notice::MODEL_LOAD.into()));
            return;
        }
        self.vad.as_mut().unwrap().reset();
        crate::rewrite::warm(&self.cfg);
        // read while you speak: an Accessibility round trip to the app can take tens of ms
        self.screen = self.cfg.screen_words.then(|| {
            thread::spawn(read_screen)
        });
        self.speech.clear();
        self.recording = true;
    }

    fn audio(&mut self, chunk: Vec<f32>) {
        if !self.recording {
            return;
        }
        let Some(vad) = self.vad.as_mut() else { return };
        let segs = vad.push(&chunk);
        let quiet = vad.quiet_samples();
        self.tell_preview(PreviewCmd::Audio(chunk));
        let last = self.speech.add(segs);
        if self.speech.ready(quiet, last) {
            self.decode_chunk();
        }
    }

    fn stop(&mut self, id: u64, released: Instant, edit: bool, target: isize) {
        if !self.recording || self.dictation_id != id {
            return;
        }
        let picked_up = Instant::now();
        self.recording = false;
        self.tell_preview(PreviewCmd::Stop);
        let _ = self.tx.send(PipelineMsg::Processing(id));
        // How long the words had all been in when the key came up. Decides whether a decode
        // started in that quiet could be done by then.
        let tail = audio_after_release(picked_up.duration_since(released));
        let quiet_ms = self.vad.as_ref().map_or(0, |v| v.voice_ended(tail) / 16);
        let segs = self.vad.as_mut().map(|v| v.flush()).unwrap_or_default();
        self.speech.add(segs);
        // Both are Accessibility round trips to the app in front, so they run while the speech
        // decodes. Read at release: the profile belongs to the window that receives the text.
        // An edit pastes over the selection and needs neither.
        let screen = self.screen.take();
        let enough_speech = self.speech.speech_samples() >= MIN_SPEECH_SAMPLES;
        let lookup = (!edit && enough_speech).then(|| {
            let cfg = self.cfg.clone();
            thread::spawn(move || {
                let profile = if cfg.format_by_context { context::detect(&cfg) } else { Profile::Plain };
                let before = crate::caret::char_before();
                // An app's first Accessibility query can come back empty while it builds its tree
                // (Outlook, 2026-11-20: 0 names at key-down, 24 once asked again), so ask again. A code
                // app is always asked again: an agent may have written the name while you spoke.
                let screen = screen.map(|h| h.join().unwrap_or_default()).map(|w| {
                    if w.names.is_empty() || profile == Profile::Code {
                        let now = read_screen();
                        Screen { names: if now.names.is_empty() { w.names } else { now.names }, code: if now.code.is_empty() { w.code } else { now.code } }
                    } else {
                        w
                    }
                });
                (profile, before, screen.unwrap_or_default())
            })
        });
        self.last_used = Instant::now();
        let tail_secs = self.speech.buffered() as f32 / 16_000.0;
        if enough_speech && self.speech.buffered() > 0 {
            self.decode_chunk();
        }
        let decoded = Instant::now();
        let raw = self.speech.take_text();
        if raw.is_empty() {
            let _ = self.tx.send(PipelineMsg::Done(id, Entry { raw: String::new(), cleaned: String::new(), inject: None, at: SystemTime::now() }));
            return;
        }
        log::debug!("raw: {raw}");
        if edit {
            self.edit(id, raw, target);
            return;
        }
        if cleanup::scratches_itself(&raw, &self.cfg) {
            let undo = cleanup::is_scratch(&raw, &self.cfg);
            log::info!("scratch that (undo {undo})");
            let _ = self.tx.send(PipelineMsg::Scratch { id, undo, target });
            return;
        }
        if let Some(p) = self.snippets.refresh() {
            let _ = self.tx.send(PipelineMsg::FileProblem(p));
        }
        if let Some(p) = self.dict_file.refresh(&self.dict) {
            let _ = self.tx.send(PipelineMsg::FileProblem(p));
        }
        let (profile, before, screen) = lookup.and_then(|h| h.join().ok()).unwrap_or((Profile::Plain, None, Screen::default()));
        log::info!("profile: {}, {} names on screen", profile.name(), screen.names.len());
        let cleaned = {
            let d = self.dict.lock().unwrap_or_else(|e| e.into_inner());
            cleanup::clean_with_screen(&raw, &d, &self.snippets.current, &self.cfg, profile, &screen.names, &screen.code)
        };
        // A filler-only dictation must not overwrite the clipboard or a selection.
        // An explicit newline is meaningful, so don't trim here.
        if cleaned.is_empty() {
            let _ = self.tx.send(PipelineMsg::Done(id, Entry { raw, cleaned, inject: None, at: SystemTime::now() }));
            return;
        }
        let cleaned = crate::rewrite::rewrite(&self.cfg, &cleaned).map(|t| shape::after_rewrite(&cleaned, &t, profile)).unwrap_or(cleaned);
        let cleaned_at = Instant::now();
        if cleanup::opens_with_scratch(&raw, &self.cfg) {
            if self.cfg.keep_corpus {
                murmur_lib::corpus::dictated(&raw, &cleaned, profile);
            }
            log::info!("scratch that, then {} chars", cleaned.chars().count());
            let _ = self.tx.send(PipelineMsg::Replace(id, Entry { raw, cleaned, inject: None, at: SystemTime::now() }, target));
            return;
        }
        // paste falls back to typing the text in, so an error here is only logged
        let pasted = cleanup::spaced_after(before, &cleaned);
        let inject = inject::paste(&pasted, target).map_err(|e| log::error!("paste: {e:#}")).ok();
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
        // Write corpus after paste so disk I/O stays off the release-to-text critical path.
        if self.cfg.keep_corpus {
            murmur_lib::corpus::dictated(&raw, &cleaned, profile);
        }
        let _ = self.tx.send(PipelineMsg::Done(id, Entry { raw, cleaned, inject, at: SystemTime::now() }));
    }

    /// Rewrites the selected text by the spoken instruction and pastes the result over it.
    fn edit(&mut self, id: u64, instruction: String, target: isize) {
        if inject::check_target(target).is_err() {
            let _ = self.tx.send(PipelineMsg::Error(id, "Focus changed. Selection left alone.".into()));
            return;
        }
        let Some(selected) = crate::caret::selected_text().filter(|s| !s.trim().is_empty()) else {
            let _ = self.tx.send(PipelineMsg::Error(id, notice::EDIT_NO_SELECTION.into()));
            return;
        };
        let t0 = Instant::now();
        let keep = self.dict.lock().unwrap_or_else(|e| e.into_inner()).terms_in(&selected);
        let result = crate::rewrite::edit(&self.cfg, &instruction, &selected, &keep);
        log::info!("edit: {} chars selected, {} in {} ms", selected.chars().count(), if result.is_ok() { "rewritten" } else { "failed" }, t0.elapsed().as_millis());
        match result {
            Ok(text) => {
                let inject = if crate::caret::selected_text().as_deref() == Some(selected.as_str()) {
                    inject::paste(&text, target).map_err(|e| log::error!("paste: {e:#}")).ok()
                } else { None };
                let _ = self.tx.send(PipelineMsg::Done(id, Entry { raw: instruction, cleaned: text, inject, at: SystemTime::now() }));
            }
            Err(e) => {
                log::warn!("edit: {e:#}");
                let _ = self.tx.send(PipelineMsg::Error(id, notice::EDIT_FAILED.into()));
            }
        }
    }

    fn abort(&mut self, id: u64) {
        if self.dictation_id == id {
            self.recording = false;
            self.screen = None;
            self.tell_preview(PreviewCmd::Stop);
            self.speech.clear();
            if let Some(v) = self.vad.as_mut() {
                v.reset();
            }
        }
        let _ = self.tx.send(PipelineMsg::Done(id, Entry { raw: String::new(), cleaned: String::new(), inject: None, at: SystemTime::now() }));
    }

    fn maybe_unload(&mut self) {
        let idle = self.cfg.idle_unload();
        if !idle.is_zero() && !self.recording && self.vad.is_some() && self.last_used.elapsed() > idle {
            log::info!("unloading recognition and VAD models after idle");
            self.rec = None;
            self.vad = None;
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
            let mut st = State { cfg, dict, snippets, dict_file: DictionaryFile::new(dictionary::path()), tx, vad: None, rec: None, speech: Dictation::default(), recording: false, dictation_id: 0, last_used: Instant::now(), preview, screen: None };
            // Spec § Error handling: a panic is logged and the loop restarts; the tray survives.
            loop {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut st, &rx)));
                match result {
                    Ok(()) => break,
                    Err(_) => {
                        log::error!("pipeline panicked; restarting");
                        let _ = st.tx.send(PipelineMsg::Error(st.dictation_id, notice::RESTARTED.into()));
                        st.recording = false;
                        st.tell_preview(PreviewCmd::Stop);
                        st.speech.clear();
                        st.screen = None;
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
        let msg = rx.recv_timeout(Duration::from_secs(30));
        let keep_going = {
            let step = || match msg {
                Ok(PipelineCmd::Start(id)) => {
                    st.start(id);
                    true
                }
                Ok(PipelineCmd::Audio(c)) => {
                    st.audio(c);
                    true
                }
                Ok(PipelineCmd::Stop { id, released, target }) => {
                    st.stop(id, released, false, target);
                    true
                }
                Ok(PipelineCmd::Edit { id, released, target }) => {
                    st.stop(id, released, true, target);
                    true
                }
                Ok(PipelineCmd::Configure(cfg, preview)) => {
                    if st.cfg.min_silence_ms != cfg.min_silence_ms || st.cfg.vad_model_path() != cfg.vad_model_path() {
                        st.vad = None;
                    }
                    if st.cfg.model_dir_path() != cfg.model_dir_path() || st.cfg.recognition_threads() != cfg.recognition_threads() {
                        st.rec = None;
                    }
                    st.cfg = *cfg;
                    st.preview = preview;
                    true
                }
                Ok(PipelineCmd::Abort(id)) => {
                    st.abort(id);
                    true
                }
                Ok(PipelineCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => false,
                Err(RecvTimeoutError::Timeout) => {
                    st.maybe_unload();
                    true
                }
            };
            #[cfg(target_os = "macos")]
            {
                objc2::rc::autoreleasepool(|_| step())
            }
            #[cfg(not(target_os = "macos"))]
            {
                step()
            }
        };
        if !keep_going {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_that_waited_behind_a_decode_still_has_only_the_tail_after_release() {
        assert_eq!(audio_after_release(Duration::from_millis(4_184)), 1_600);
        assert_eq!(audio_after_release(Duration::from_millis(40)), 640);
    }
}
