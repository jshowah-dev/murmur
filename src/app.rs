//! The tray app: hotkey, pill, mote and tray around the dictation pipeline.

use crate::{
    about_ui, audio, audio_out, autostart, caption, caret, cleanup, context, config, correction, correction_ui, dictionary, editor, history, history_ui, hotkey, hotkey_ui,
    inject, mcp, model_fetch, motion, mote, notice, overlay, pipeline, platform, setup_ui, snippets, tray, update,
};
use anyhow::Result;
use config::Config;
use crossbeam_channel::unbounded;
use dictionary::Dictionary;
use history::History;
use hotkey::HotkeyEvent;
use mote::{landing_point, on_done, Landing, Message, Mote, Target};
use overlay::{Overlay, OverlayState};
use pipeline::{PipelineCmd, PipelineMsg};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tray::{Tray, TrayEvent};
use platform::Rect as RECT;

const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// A log past MAX_LOG_BYTES starts over, the old one kept as murmur.log.1: emptying it lost the
/// run before an update, the one that said why its progress note didn't show (2026-12-03).
/// `may_truncate` is false for the editor process: the running app may be writing to this log.
fn open_log(path: &std::path::Path, may_truncate: bool) -> std::io::Result<std::fs::File> {
    if may_truncate && std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        // replaces the older .1; if the rename fails, the log just keeps growing
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)
}

fn init_logging(may_truncate: bool) {
    let dir = config::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(f) = open_log(&dir.join("murmur.log"), may_truncate) {
        // the logger accepts DEBUG; the global max level decides, raised once config says debug_log
        let _ = simplelog::WriteLogger::init(log::LevelFilter::Debug, simplelog::Config::default(), f);
    }
    log::set_max_level(log::LevelFilter::Info);
    // a panic's message goes to stderr, which a tray app doesn't have
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic on thread '{}': {info}", std::thread::current().name().unwrap_or("unnamed"));
        default(info);
    }));
}

/// What the tray's Help opens: the README, which covers usage, settings and troubleshooting.
const HELP_PAGE: &str = "https://github.com/jshowah-dev/murmur/blob/main/README.md";

fn open_path(p: &std::path::Path) {
    platform::open_path(p);
}

/// The editor tab asked for on the command line, or `None` for the app itself.
fn wants_editor(mut args: impl Iterator<Item = String>) -> Option<editor::Tab> {
    args.nth(1).as_deref().and_then(editor::Tab::from_flag)
}

/// Opens the editor on `tab` as a separate process, so dictation keeps working while it's open.
fn open_editor(tray: &Tray, tab: editor::Tab, children: &mut Vec<std::process::Child>) {
    match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(tab.flag()).spawn()) {
        Ok(child) => children.push(child),
        Err(e) => {
            log::error!("editor: {e}");
            tray.notify("Murmur", &format!("Couldn't open the editor: {e}"));
        }
    }
}

/// Closes an open mic cleanly: puts the callback in idle mode, drops the stream, and drains any
/// leftover chunks already queued so old audio can never prepend to a later dictation.
fn close_mic(capture: &mut Option<audio::Capture>, audio_mode: &AtomicU8, audio_rx: &crossbeam_channel::Receiver<Vec<f32>>) {
    audio_mode.store(audio::MODE_IDLE, Ordering::Release);
    capture.take();
    while audio_rx.try_recv().is_ok() {}
}

struct PendingRelease {
    id: u64,
    released: Instant,
    until: Instant,
    target: isize,
    edit: bool,
}

/// Results from the update checker and download threads.
enum UpdateMsg {
    Available(update::Release),
    /// the update's download, percent
    UpdateProgress(u8),
    Reconnecting(u8),
    Downloaded(PathBuf),
    Failed(String),
    ModelProgress(u8),
    ModelUnpacking,
    ModelReady,
    ModelFailed(String),
}

/// Hands the hotkey thread the keys to listen for; none stops it listening.
fn set_ptt(shared: &Mutex<Vec<u16>>, vks: Vec<u16>) {
    if let Ok(mut keys) = shared.lock() {
        *keys = vks;
    }
}

fn update_label(tag: &str, installed: bool) -> String {
    if installed { format!("Update to v{tag}…") } else { format!("Get v{tag}…") }
}

/// What the "update available" balloon tells you to do; clicking it does the first part.
fn update_balloon_body(installed: bool) -> &'static str {
    if installed {
        "Click here to update, or right-click the Murmur icon and choose Update."
    } else {
        "Click here to get it, or right-click the Murmur icon and choose Get."
    }
}

fn model_offer_label() -> String {
    format!("Download new speech model ({} MB)…", model_fetch::parakeet().size / 1_000_000)
}

fn percent(done: u64, total: u64) -> u8 {
    (done.min(total) * 100).checked_div(total).map_or(100, |p| p as u8)
}

/// Downloads and unpacks the current default model next to the old one, reporting on `tx`.
/// A cancelled run (Murmur quit) keeps the `.part`, and the next attempt resumes it.
fn download_model(models: PathBuf, tx: crossbeam_channel::Sender<UpdateMsg>) {
    let asset = model_fetch::parakeet();
    let mut last = u8::MAX;
    let result = model_fetch::Fetcher::standard()
        .download(&asset, &models, &mut |n| {
            let p = percent(n, asset.size);
            if p != last {
                last = p;
                let _ = tx.send(UpdateMsg::ModelProgress(p));
            }
        }, &std::sync::atomic::AtomicBool::new(false))
        .and_then(|archive| {
            let _ = tx.send(UpdateMsg::ModelUnpacking);
            model_fetch::extract(&archive, &models, &mut |_| {})
        });
    let _ = tx.send(match result {
        Ok(dir) => {
            log::info!("model upgrade: installed {}", dir.display());
            UpdateMsg::ModelReady
        }
        Err(e) => {
            log::error!("model upgrade: {e}");
            UpdateMsg::ModelFailed(e.advice())
        }
    });
}

/// Starts the live preview's thread, and fetches its model in the background if it's missing:
/// the preview starts working with the first dictation after the download.
fn start_preview(cfg: &Config, dict: &Arc<Mutex<Dictionary>>, captions: crossbeam_channel::Sender<String>) -> crossbeam_channel::Sender<murmur_lib::preview::PreviewCmd> {
    let dir = cfg.preview_model_dir();
    if let Some(folder) = dir.parent() {
        for old in model_fetch::OLD_PREVIEW_DIRS.iter().map(|d| folder.join(d)).filter(|d| d.exists()) {
            match std::fs::remove_dir_all(&old) {
                Ok(()) => log::info!("removed old preview model {}", old.display()),
                Err(e) => log::warn!("remove old preview model: {e}"),
            }
        }
    }
    if !murmur_lib::preview::is_installed(&dir) {
        if let Some(into) = dir.parent().map(PathBuf::from) {
            // Toggling captions or saving settings during the first download
            // must never start two writers on the same archive.
            static DOWNLOADING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !DOWNLOADING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                std::thread::spawn(move || {
                    download_preview(into);
                    DOWNLOADING.store(false, std::sync::atomic::Ordering::Release);
                });
            }
        }
    }
    // shaped as the paste will be, minus snippets: a trigger stays as words until you let go
    // and lists: the caption is one run of words
    let (dict, clean_cfg) = (dict.clone(), Config { spoken_lists: false, ..cfg.clone() });
    let clean = move |raw: &str| {
        let d = dict.lock().unwrap_or_else(|e| e.into_inner());
        cleanup::clean(raw, &d, &snippets::Snippets::default(), &clean_cfg, context::Profile::Plain)
    };
    let (tx, rx) = unbounded();
    murmur_lib::preview::spawn(dir, cfg.idle_unload(), clean, rx, move |t| {
        let _ = captions.send(t);
    });
    tx
}

/// Downloads and unpacks the preview model into `into`. A failure is only logged: dictation
/// works without it, and the next launch tries again (resuming the `.part`).
fn download_preview(into: PathBuf) {
    let asset = model_fetch::preview();
    let t0 = Instant::now();
    let result = std::fs::create_dir_all(&into)
        .map_err(model_fetch::FetchError::from)
        .and_then(|()| model_fetch::Fetcher::standard().download(&asset, &into, &mut |_| {}, &std::sync::atomic::AtomicBool::new(false)))
        .and_then(|archive| model_fetch::extract(&archive, &into, &mut |_| {}));
    match result {
        Ok(dir) => log::info!("preview model installed at {} in {}s", dir.display(), t0.elapsed().as_secs()),
        Err(e) => log::warn!("preview model download: {e}"),
    }
}

/// Verifies the packaged binary boots, loads `sherpa-onnx` dynamic libraries, and can construct
/// default configuration without opening GUI windows or taking the single-instance lock.
fn run_smoke_check() -> Result<()> {
    let resampler = sherpa_onnx::LinearResampler::create(48_000, audio::TARGET_RATE as i32)
        .ok_or_else(|| anyhow::anyhow!("sherpa-onnx LinearResampler failed to initialize"))?;
    let probe = vec![0.0_f32; 480];
    let _ = resampler.resample(&probe, true);
    let _ = Config::default();
    println!("murmur {} smoke-check ok", env!("CARGO_PKG_VERSION"));
    Ok(())
}

pub fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--version") | Some("-V") => {
            println!("murmur {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--smoke-check") => {
            return run_smoke_check();
        }
        _ => {}
    }
    #[cfg(target_os = "macos")]
    {
        // each of Murmur's windows in a process of its own (`child`)
        let child: Option<fn() -> Result<()>> = match std::env::args().nth(1).as_deref() {
            Some(correction_ui::card_process::FLAG) => Some(correction_ui::card_process::run),
            Some(crate::settings::FLAG) => Some(crate::settings::run_child),
            Some(history_ui::FLAG) => Some(history_ui::run_child),
            Some(hotkey_ui::FLAG) => Some(hotkey_ui::run_child),
            Some(about_ui::FLAG) => Some(about_ui::run_child),
            Some(setup_ui::FLAG) => Some(setup_ui::run_child),
            _ => None,
        };
        if let Some(run) = child {
            init_logging(false);
            return run();
        }
    }
    if std::env::args().nth(1).as_deref() == Some(mcp::FLAG) {
        init_logging(false);
        return mcp::run();
    }
    let editor_tab = wants_editor(std::env::args());
    init_logging(editor_tab.is_none());
    // the editor is its own process, so it must not take the app's single-instance mutex
    if let Some(tab) = editor_tab {
        return editor::run(tab);
    }
    log::info!("murmur {} starting, cwd {:?}", env!("CARGO_PKG_VERSION"), std::env::current_dir().ok());
    // second instance would capture the same hotkey and paste every dictation twice
    let Some(_instance) = platform::single_instance("Local\\Murmur.SingleInstance")? else {
        log::warn!("another instance is running; exiting");
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    platform::init_app();
    // pasting is a synthetic Cmd+V, which macOS only lets through once Murmur is allowed: the
    // setup card asks first
    #[cfg(target_os = "macos")]
    let ask_access = !platform::accessibility_trusted(false);
    #[cfg(windows)]
    let ask_access = false;
    if ask_access {
        log::warn!("not allowed to paste yet; asking for Accessibility");
    }
    let mut problems: Vec<notice::FileProblem> = Vec::new();
    let mut cfg = match Config::load_or_create() {
        Ok(c) => c,
        Err(e) => {
            log::error!("{e:#}");
            problems.push(notice::file_problem(&config::config_dir().join("config.toml"), &e, notice::Effect::Defaults));
            Config::default()
        }
    };
    if cfg.debug_log {
        log::set_max_level(log::LevelFilter::Debug);
    }
    match config::upgrade_email_apps(&mut cfg) {
        Ok(true) => log::info!("email_apps: added the Mac mail apps to the default list"),
        Ok(false) => {}
        Err(e) => log::warn!("email_apps: {e:#}"),
    }
    let dict = Arc::new(Mutex::new(match Dictionary::load_or_seed() {
        Ok(d) => d,
        Err(e) => {
            log::error!("{e:#}");
            problems.push(notice::file_problem(&dictionary::path(), &e, notice::Effect::CorrectionsOff));
            Dictionary::empty_unloaded()
        }
    }));
    if let Err(e) = snippets::ensure_file() {
        log::error!("{e:#}");
        problems.push(notice::file_problem(&snippets::path(), &e, notice::Effect::SnippetsOff));
    }
    // read now, so a broken file is reported with the others and not after the first dictation
    let mut snippet_file = snippets::SnippetFile::new(snippets::path());
    problems.extend(snippet_file.refresh());
    // Before anything else starts: the pipeline loads the model as soon as it's spawned.
    let model_state = config::resolve_model(&mut cfg, model_fetch::is_installed);
    if let config::ModelState::Switched { old } = &model_state {
        // not loaded yet, so nothing holds its files open
        log::info!("model upgrade: now on {}; removing {}", cfg.model_dir, old.display());
        if let Err(e) = std::fs::remove_dir_all(old) {
            log::warn!("remove old model: {e}");
        }
    }
    let model_dir = cfg.model_dir_path();
    let models_ready = || model_fetch::is_installed(&model_dir) && model_fetch::nonempty_file(&cfg.vad_model_path());
    let mut model_missing = !models_ready();
    let default_dir = cfg.model_dir == Config::default().model_dir;
    let welcomed = setup_ui::welcome_marker().exists();
    let plan = setup_ui::plan(model_missing, default_dir, welcomed);
    // where the setup card faded to a dot, for the mote that carries it to the pill
    let mut card_at = None;
    if plan != setup_ui::Plan::Skip || ask_access {
        let models = model_dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| model_dir.clone());
        match setup_ui::run(models, plan, ask_access) {
            // re-checked: the unpacked folder must be the one model_dir names
            setup_ui::SetupOutcome::Installed { from } => {
                model_missing = !models_ready();
                card_at = from;
            }
            setup_ui::SetupOutcome::Quit => {
                log::info!("model setup not finished; exiting");
                return Ok(());
            }
        }
    }
    // until the first dictation with words: quitting before trying brings it back next launch
    let mut invite_open = setup_ui::invites(welcomed, model_missing);
    let mut history = History::recent();
    if cfg.keep_history {
        if let Err(e) = history.keep(history::path()) {
            log::error!("history: {e}");
        }
    }

    let (hk_tx, hk_rx) = unbounded::<HotkeyEvent>();
    let (cmd_tx, cmd_rx) = unbounded::<PipelineCmd>();
    let (msg_tx, msg_rx) = unbounded::<PipelineMsg>();
    // Bounded so a blocked modal or native menu never accumulates audio chunks unboundedly.
    let (audio_tx, audio_rx) = crossbeam_channel::bounded::<Vec<f32>>(64);
    let audio_mode = Arc::new(AtomicU8::new(audio::MODE_IDLE));
    // signalled by the capture when its stream dies; one pending signal is enough
    let (lost_tx, lost_rx) = crossbeam_channel::bounded::<()>(1);

    // shared with the hotkey thread, so the picker can change the key while Murmur runs
    let ptt_vks = Arc::new(Mutex::new(cfg.ptt_vks()));
    let limit = Arc::new(std::sync::atomic::AtomicU64::new(cfg.hands_free_max().as_secs()));
    hotkey::spawn(ptt_vks.clone(), limit.clone(), hk_tx);
    // the live preview's captions, from its own thread
    let (caption_tx, caption_rx) = unbounded::<String>();
    let mut preview_tx = cfg.live_preview.then(|| start_preview(&cfg, &dict, caption_tx.clone()));
    let pipeline = pipeline::spawn(cfg.clone(), dict.clone(), snippet_file, cmd_rx, msg_tx, preview_tx.clone());

    let mut overlay = Overlay::create()?;
    let mut mote = Mote::create(cfg.message_bubbles)?;
    let mut caption = caption::Caption::create()?;
    // a dictation is under way, so its captions are wanted
    let mut captioning = false;
    // (dictation_id, window, caret) from the lookup that runs when you press the key, for the caption
    let (live_caret_tx, live_caret_rx) = unbounded::<(u64, isize, Option<RECT>)>();
    // (dictation_id, window, caret) from the lookup that runs when you let go of the key
    let (caret_tx, caret_rx) = unbounded::<(u64, isize, Option<RECT>)>();
    // the window a finished dictation's words will land in, until they do
    let mut awaiting: Option<isize> = None;
    // a Release sent Stop, so the dictation's Done should carry words
    let mut expect_words = false;
    // the caret lookup for the last Release hasn't come back yet
    let mut caret_pending = false;
    // "Didn't catch that" waiting on that lookup
    let mut unheard_pending = false;
    // the window a caret message is about; leaving it closes the message
    let mut said_in: Option<isize> = None;
    // a downloaded update and when to install it
    let mut pending_install: Option<(PathBuf, Restart)> = None;
    // Independent of the caret animation and dictation messages, even with bubbles off.
    let mut update_note: Option<Mote> = None;
    let tray = Tray::create(&cfg.ptt_key_label())?;
    tray.set_preferences(&cfg);
    let (up_tx, up_rx) = unbounded::<UpdateMsg>();
    let checker_tx = up_tx.clone();
    update::spawn_checker(move |r| {
        let _ = checker_tx.send(UpdateMsg::Available(r));
    });
    let installed_copy = update::installed_copy();
    // opening the menu checks too, so a release is found within minutes, not the hour
    let menu_check = {
        let tx = up_tx.clone();
        move || {
            let tx = tx.clone();
            update::check_from_menu(move |r| {
                let _ = tx.send(UpdateMsg::Available(r));
            });
        }
    };
    tray.on_open(menu_check.clone());
    let mut offer = update::Offer::default();
    // The mic stays open while not paused: a native-rate ring inside the capture callback keeps
    // the last 500 ms with zero idle resampling until key-down activates it.
    let mic_start = mic_at_start(cfg.mic_always_on, invite_open && card_at.is_some());
    let mut capture = if mic_start == MicStart::Now { open_mic(&audio_tx, &lost_tx, &cfg.microphone, &audio_mode) } else { None };
    let mic_failed = mic_start == MicStart::Now && capture.is_none();
    // when the deferred mic opens: once the dot has flown to the pill and opened
    let mut mic_due = (mic_start == MicStart::AfterCarry).then(|| Instant::now() + motion::scaled(mote::FLIGHT + motion::duration::ENTER));
    let mut mic_used = Instant::now();
    let mut forwarding = false;
    let mut dictation_id: u64 = 0;
    let mut pending_release: Option<PendingRelease> = None;
    let mut children: Vec<std::process::Child> = Vec::new();
    // a Release or Cancel that came in while a window had the loop's attention
    let mut ended: Option<HotkeyEvent> = None;
    let mut paused = false;
    let mut listening = false;
    // hands-free: recording continues after the key is let go
    let mut locked = false;
    let mut timer: Option<Mote> = None;
    let mut timer_start = Instant::now();
    let mut timer_second = 0;
    // the loudest chunk of the dictation, logged on release to tune the pill's meter
    let mut loudest: f32 = 0.0;
    // the last dictation's mic sent nothing but zeros: blocked, muted or the wrong device
    let mut silent_mic = false;
    let mut last_resting = Instant::now();
    let mut output_mute = audio_out::OutputMute::new();
    overlay.set(OverlayState::Idle);
    // the pill starts Idle, so set() doesn't paint it: paint now, or a message said before the
    // first frame flies to where it isn't yet (the top-left corner on macOS)
    overlay.refresh_resting();
    // where the invitation was said, to follow the pill when it moves
    let mut invite_at = overlay.above_physical();
    if invite_open {
        let from = card_at.unwrap_or_else(|| overlay.centre_physical());
        mote.say_until_dismissed(invite(&cfg.ptt_key_label()), from, Target::Pill(invite_at));
    }

    // the installed copy only: a dev build of another version isn't an update
    if installed_copy {
        let version = env!("CARGO_PKG_VERSION");
        if !invite_open && update::just_updated(version, update::read_last_run().as_deref(), update::read_alerted().as_deref()) {
            log::info!("updated to v{version}");
            mote.say(Message::plain(&format!("Updated to Murmur v{version}")), overlay.centre_physical(), Target::Pill(overlay.above_physical()));
        }
        update::write_last_run(version);
    }

    // only reachable with a custom model_dir: the default one is set up above
    let model_gone = model_missing.then(|| {
        log::error!("model missing at {} (LOCALAPPDATA={:?})", model_dir.display(), std::env::var("LOCALAPPDATA"));
        notice::model_missing_balloon(&model_dir, &config::config_dir().join("config.toml"))
    });
    let upgrade = (model_state == config::ModelState::UpgradeAvailable).then(|| {
        tray.set_model(Some(&model_offer_label()), true);
        notice::upgrade_balloon(model_fetch::parakeet().size / 1_000_000)
    });
    let mic = mic_failed.then(|| notice::mic_balloon(&cfg.ptt_key_label()));
    for b in notice::startup(&problems, mic, model_gone, upgrade) {
        tray.show(&b);
    }

    let mut woken = crossbeam_channel::Select::new();
    woken.recv(&hk_rx);
    woken.recv(&msg_rx);
    woken.recv(&caret_rx);
    woken.recv(&live_caret_rx);
    woken.recv(&caption_rx);
    woken.recv(&lost_rx);
    woken.recv(&up_rx);
    platform::run_event_loop(|| {
        if !overlay.pump_once() {
            return false;
        }
        overlay.animate();
        // you switched windows mid-flight: the words won't land where the mote is
        if mote.is_active() && awaiting.is_some_and(|t| t != inject::foreground_hwnd()) {
            mote.fade();
            overlay.set_quiet(false);
            awaiting = None;
        }
        mote.animate();
        if let Some(note) = &mut timer {
            if locked {
                let elapsed = timer_start.elapsed().as_secs();
                if elapsed != timer_second {
                    timer_second = elapsed;
                    let max = cfg.hands_free_max().as_secs();
                    note.progress(Message::plain(&timer_label(elapsed, max)), elapsed as f32 / max as f32);
                }
                note.move_progress(overlay.above_physical(), captioning);
            } else if note.is_speaking() {
                note.dismiss();
            }
            note.animate();
        }
        if let Some(note) = &mut update_note {
            if note.is_active() {
                note.move_progress_rows(overlay.above_physical(), u8::from(locked) + u8::from(captioning || mote.is_speaking()));
            }
            // Reduced motion can go straight to Hidden. Still hide the native window.
            note.animate();
        }
        for note in mote.take_notes() {
            tray.notify("Murmur", &note);
        }
        if said_in.is_some_and(|w| w != inject::foreground_hwnd()) {
            mote.dismiss();
            said_in = None;
        }
        if mic_due.is_some_and(|t| Instant::now() >= t) {
            mic_due = None;
            // a key-down may have opened it already; a pause opens it again on resume
            if capture.is_none() && !paused && cfg.mic_always_on {
                capture = open_mic_or_balloon(&audio_tx, &lost_tx, &tray, &cfg, &audio_mode);
                mic_used = Instant::now();
            }
        }
        // the stream died (device unplugged, or the default input changed): open the current default
        if lost_rx.try_recv().is_ok() {
            capture.take();
            // the dead stream may have signalled again before it was dropped
            while lost_rx.try_recv().is_ok() {}
            if !forwarding {
                // what the old device left behind would be prepended to the next dictation
                while audio_rx.try_recv().is_ok() {}
            }
            if reopen_after_loss(paused, cfg.mic_always_on, forwarding) {
                log::info!("mic lost; reopening configured input");
                capture = open_mic_or_balloon(&audio_tx, &lost_tx, &tray, &cfg, &audio_mode);
            }
        }
        while let Ok(chunk) = audio_rx.try_recv() {
            if forwarding {
                // level is metered here, not in the pipeline, so it keeps moving while a chunk decodes
                let rms = audio::rms(&chunk);
                loudest = loudest.max(rms);
                if listening {
                    let l = (rms * METER_GAIN).min(1.0);
                    overlay.set(if locked { OverlayState::Locked(l) } else { OverlayState::Listening(l) });
                }
                let _ = cmd_tx.send(PipelineCmd::Audio(chunk));
            }
        }
        if let Some(rel) = pending_release.take() {
            if Instant::now() >= rel.until {
                finish_release(
                    rel,
                    &mut ReleaseCtx {
                        loudest: &mut loudest,
                        silent_mic: &mut silent_mic,
                        output_mute: &mut output_mute,
                        forwarding: &mut forwarding,
                        listening: &mut listening,
                        locked: &mut locked,
                        audio_mode: &audio_mode,
                        audio_rx: &audio_rx,
                        cmd_tx: &cmd_tx,
                        capture: &mut capture,
                        mic_always_on: cfg.mic_always_on,
                    },
                );
            } else {
                pending_release = Some(rel);
            }
        }
        if overlay.take_right_click() {
            menu_check();
            tray.show_menu(overlay.hwnd());
        }
        if let Some(ev) = tray.poll() {
            let mut request_update = false;
            match ev {
                TrayEvent::Settings | TrayEvent::TogglePreview | TrayEvent::ToggleMute | TrayEvent::PasteLast |
                TrayEvent::History | TrayEvent::FixLast | TrayEvent::PttKey | TrayEvent::TogglePause | TrayEvent::About if forwarding || expect_words => {
                    tray.set_preferences(&cfg);
                    tray.notify("Murmur", "Finish or cancel dictation first.");
                }
                TrayEvent::PasteLast => {
                    let target = inject::foreground_hwnd();
                    if let Some(last) = history.last() {
                        let text = cleanup::spaced_after(caret::char_before(), &last.cleaned);
                        match inject::paste(&text, target) {
                            Ok(record) => history.set_last_injection(Some(record)),
                            Err(_) => tray.notify("Murmur", "Couldn’t paste. Click a text field and try again."),
                        }
                    } else {
                        tray.notify("Murmur", "No dictations in History yet.");
                    }
                }
                TrayEvent::Settings | TrayEvent::TogglePreview | TrayEvent::ToggleMute => {
                    let dialog = ev == TrayEvent::Settings;
                    if dialog {
                        set_ptt(&ptt_vks, Vec::new());
                        close_mic(&mut capture, &audio_mode, &audio_rx);
                        mic_due = None;
                    }
                    let next = if dialog {
                        crate::settings::show(&cfg)
                    } else {
                        let mut next = cfg.clone();
                        if ev == TrayEvent::ToggleMute { next.mute_output = !cfg.mute_output; }
                        else { next.live_preview = !cfg.live_preview; }
                        Some(next)
                    };
                    if let Some(next) = next {
                        match crate::settings::save(&cfg, &next) {
                            Ok(()) => {
                                if cfg.live_preview != next.live_preview || cfg.idle_unload_minutes != next.idle_unload_minutes ||
                                    cfg.spoken_commands != next.spoken_commands || cfg.drop_stutters != next.drop_stutters ||
                                    cfg.self_corrections != next.self_corrections || cfg.small_numbers_as_digits != next.small_numbers_as_digits {
                                    preview_tx = next.live_preview.then(|| start_preview(&next, &dict, caption_tx.clone()));
                                }
                                if cfg.keep_history != next.keep_history {
                                    let done = if next.keep_history { history.keep(history::path()) } else { history.forget(&history::path()) };
                                    if let Err(e) = done {
                                        log::error!("history: {e}");
                                        tray.notify("Murmur", if next.keep_history { "Couldn’t save History." } else { "Couldn’t delete the saved History. Remove history.jsonl from the config folder." });
                                    }
                                }
                                if cfg.debug_log != next.debug_log {
                                    log::set_max_level(if next.debug_log { log::LevelFilter::Debug } else { log::LevelFilter::Info });
                                }
                                cfg = next;
                                limit.store(cfg.hands_free_max().as_secs(), std::sync::atomic::Ordering::Relaxed);
                                mote.set_bubbles(cfg.message_bubbles);
                                let _ = cmd_tx.send(PipelineCmd::Configure(Box::new(cfg.clone()), preview_tx.clone()));
                            }
                            Err(e) => tray.notify("Couldn’t save settings", &e.to_string()),
                        }
                    }
                    tray.set_preferences(&cfg);
                    if dialog {
                        if !paused && cfg.mic_always_on {
                            capture = open_mic_or_balloon(&audio_tx, &lost_tx, &tray, &cfg, &audio_mode);
                            mic_used = Instant::now();
                        }
                        set_ptt(&ptt_vks, cfg.ptt_vks());
                        ended = ended.or(drop_presses(&hk_rx, forwarding));
                    }
                }
                TrayEvent::TogglePause => {
                    paused = !paused;
                    tray.set_paused(paused);
                    overlay.set(resting(paused));
                    if paused {
                        // a paused key does nothing, so nothing should invite it
                        if mote.is_speaking() {
                            mote.dismiss();
                        }
                        close_mic(&mut capture, &audio_mode, &audio_rx);
                    } else if cfg.mic_always_on {
                        capture = open_mic_or_balloon(&audio_tx, &lost_tx, &tray, &cfg, &audio_mode);
                        mic_used = Instant::now();
                    }
                }
                TrayEvent::FixLast => {
                    set_ptt(&ptt_vks, Vec::new());
                    let out = correction::fix_last(&mut history, &dict, cfg.keep_corpus);
                    said_in = after_fix(out, true, &mut mote, &overlay);
                    set_ptt(&ptt_vks, cfg.ptt_vks());
                    ended = ended.or(drop_presses(&hk_rx, forwarding));
                }
                TrayEvent::History => {
                    set_ptt(&ptt_vks, Vec::new());
                    let removed = history_ui::show(history.newest_first().map(|e| (e.cleaned.clone(), e.raw.clone(), e.at)).collect(), cfg.ptt_key_label());
                    history.remove_rows(&removed);
                    set_ptt(&ptt_vks, cfg.ptt_vks());
                    ended = ended.or(drop_presses(&hk_rx, forwarding));
                }
                TrayEvent::EditDictionary => open_editor(&tray, editor::Tab::Dictionary, &mut children),
                TrayEvent::EditSnippets => open_editor(&tray, editor::Tab::Snippets, &mut children),
                TrayEvent::PttKey => {
                    // not listening while the window is open: pressing the current key there mustn't dictate
                    set_ptt(&ptt_vks, Vec::new());
                    let picked = hotkey_ui::show(cfg.ptt_vks());
                    if let Some(name) = picked.and_then(|vks| config::ptt_name_of(&vks)) {
                        log::info!("ptt key: {} -> {name}", cfg.ptt_key);
                        if let Err(e) = config::save_ptt_key(&name) {
                            log::error!("save ptt key: {e:#}");
                            tray.notify("Murmur", &format!("Couldn't save the push-to-talk key, so it lasts until Murmur restarts: {e}"));
                        }
                        let inviting = mote.is_saying(&invite(&cfg.ptt_key_label()));
                        cfg.ptt_key = name;
                        tray.set_ptt_label(&cfg.ptt_key_label());
                        // the invitation names the key, so it names the new one
                        if inviting {
                            mote.say_until_dismissed(invite(&cfg.ptt_key_label()), invite_at, Target::Pill(invite_at));
                        }
                    }
                    set_ptt(&ptt_vks, cfg.ptt_vks());
                    ended = ended.or(drop_presses(&hk_rx, forwarding));
                }
                TrayEvent::OpenConfigDir => open_path(&config::config_dir()),
                TrayEvent::Help => open_path(std::path::Path::new(HELP_PAGE)),
                TrayEvent::ToggleAutostart => {
                    // the registry, not the menu's own check state, says what's on
                    if let Err(e) = autostart::set(!autostart::is_enabled()) {
                        log::error!("autostart: {e:#}");
                        tray.notify("Murmur", &format!("Couldn't change {}: {e}", tray::AUTOSTART_PHRASE));
                    }
                    tray.set_autostart_checked(autostart::is_enabled());
                }
                TrayEvent::Update | TrayEvent::BalloonUpdate if !installed_copy => {
                    if offer.release().is_some() {
                        open_path(std::path::Path::new(update::RELEASES_PAGE));
                    }
                }
                TrayEvent::Update | TrayEvent::BalloonUpdate => request_update = true,
                TrayEvent::DownloadModel => {
                    tray.set_model(Some("Downloading speech model… 0%"), false);
                    let models = Config::default().model_dir_path().parent().map(PathBuf::from).unwrap_or_default();
                    let tx = up_tx.clone();
                    std::thread::spawn(move || download_model(models, tx));
                }
                TrayEvent::About => {
                    set_ptt(&ptt_vks, Vec::new());
                    let terms = dict.lock().map(|d| d.terms.len()).unwrap_or(0);
                    let updating = offer.in_progress().map(str::to_owned);
                    if let Some((r, clicked)) = about_ui::show(about_ui::model_label(&model_dir), terms, installed_copy, updating) {
                        let tag = r.tag.clone();
                        // the hourly check may not have seen it yet: offer it in the tray too, without a balloon
                        if offer.available(r) {
                            log::info!("update available: v{tag} (from About)");
                            tray.set_update(Some(&update_label(&tag, installed_copy)), true);
                        }
                        request_update = clicked;
                    }
                    set_ptt(&ptt_vks, cfg.ptt_vks());
                    ended = ended.or(drop_presses(&hk_rx, forwarding));
                }
                TrayEvent::Quit => return false,
            }
            if request_update {
                if let Some(r) = offer.start() {
                    if mote.is_saying(&Message::plain(&available(&r.tag, true))) {
                        mote.dismiss();
                    }
                    start_update(r, &tray, &up_tx, &overlay, &mut update_note);
                }
            }
        }
        while let Some(ev) = ended.take().or_else(|| hk_rx.try_recv().ok()) {
            match ev {
                HotkeyEvent::Down if !paused => {
                    // Finish an active 100 ms release tail from the previous dictation before starting a new one.
                    if let Some(rel) = pending_release.take() {
                        finish_release(
                            rel,
                            &mut ReleaseCtx {
                                loudest: &mut loudest,
                                silent_mic: &mut silent_mic,
                                output_mute: &mut output_mute,
                                forwarding: &mut forwarding,
                                listening: &mut listening,
                                locked: &mut locked,
                                audio_mode: &audio_mode,
                                audio_rx: &audio_rx,
                                cmd_tx: &cmd_tx,
                                capture: &mut capture,
                                mic_always_on: cfg.mic_always_on,
                            },
                        );
                    }
                    dictation_id = dictation_id.wrapping_add(1);
                    let cur_id = dictation_id;
                    loudest = 0.0;
                    silent_mic = false;
                    // a new dictation closes the last message
                    if mote.is_speaking() {
                        mote.dismiss();
                    }
                    said_in = None;
                    // a lookup still out from the last release must not answer for this dictation
                    unheard_pending = false;
                    let freshly_opened = capture.is_none();
                    if freshly_opened {
                        capture = open_mic(&audio_tx, &lost_tx, &cfg.microphone, &audio_mode);
                        if capture.is_none() {
                            said_in = say(&mut mote, &overlay, Message::plain(if cfg.microphone.is_empty() { notice::MIC } else { "Check your microphone in Settings → Audio" }), overlay.centre_physical(), None);
                            continue;
                        }
                    }
                    mic_used = Instant::now();
                    let playing = cfg.mute_output && output_mute.mute();
                    let _ = cmd_tx.send(PipelineCmd::Start(cur_id));
                    // the pre-roll is what was playing, not you: it brought a video's words along
                    let mode = if playing || freshly_opened { audio::MODE_ACTIVE_FRESH } else { audio::MODE_ACTIVE_PRE_ROLL };
                    audio_mode.store(mode, Ordering::Release);
                    forwarding = true;
                    if cfg.live_preview {
                        caption.begin(overlay.caption_place());
                        captioning = true;
                        let target = inject::foreground_hwnd();
                        let tx = live_caret_tx.clone();
                        // UIA can take tens of ms; the loop mustn't wait for it
                        std::thread::spawn(move || {
                            let caret = match caret::find(target) {
                                Some(caret::Anchor::Caret(r)) => Some(r),
                                _ => None,
                            };
                            let _ = tx.send((cur_id, target, caret));
                        });
                    }
                }
                HotkeyEvent::Press if listens_on_press(paused, forwarding) => {
                    listening = true;
                    overlay.set(OverlayState::Listening(0.0));
                }
                HotkeyEvent::Latch if forwarding => {
                    listening = true;
                    locked = true;
                    timer_start = Instant::now();
                    timer_second = 0;
                    if timer.is_none() { timer = Mote::create(true).ok(); }
                    if let Some(note) = &mut timer {
                        note.say_progress(Message::plain(&timer_label(0, cfg.hands_free_max().as_secs())),
                            overlay.centre_physical(), Target::Pill(overlay.above_physical()));
                    }
                    overlay.set(OverlayState::Locked(0.0));
                }
                HotkeyEvent::Cancel => {
                    pending_release = None;
                    captioning = false;
                    caption.hide();
                    awaiting = None;
                    expect_words = false;
                    unheard_pending = false;
                    mote.fade();
                    output_mute.restore();
                    audio_mode.store(audio::MODE_IDLE, Ordering::Release);
                    forwarding = false;
                    listening = false;
                    locked = false;
                    let _ = cmd_tx.send(PipelineCmd::Abort(dictation_id));
                    if should_close_mic_after_dictation(cfg.mic_always_on) {
                        close_mic(&mut capture, &audio_mode, &audio_rx);
                    } else {
                        while audio_rx.try_recv().is_ok() {}
                    }
                }
                ev @ (HotkeyEvent::Release | HotkeyEvent::Edit) => {
                    if !forwarding {
                        continue;
                    }
                    let released = Instant::now();
                    let target = inject::foreground_hwnd();
                    let cur_id = dictation_id;
                    // Switch UI and launch the Accessibility caret lookup immediately while the
                    // 100 ms release tail collects non-blockingly in the main loop.
                    listening = false;
                    locked = false;
                    overlay.set(OverlayState::Processing);
                    awaiting = Some(target);
                    expect_words = true;
                    caret_pending = true;
                    let tx = caret_tx.clone();
                    std::thread::spawn(move || {
                        let t0 = Instant::now();
                        let found = caret::find(target);
                        log::info!("caret lookup: {found:?} in {} ms", t0.elapsed().as_millis());
                        let caret = match found {
                            Some(caret::Anchor::Caret(r)) => Some(r),
                            _ => None,
                        };
                        let _ = tx.send((cur_id, target, caret));
                    });
                    pending_release = Some(PendingRelease {
                        id: cur_id,
                        released,
                        until: released + RELEASE_TAIL,
                        target,
                        edit: ev == HotkeyEvent::Edit,
                    });
                }
                HotkeyEvent::FixLast if !forwarding && !expect_words => {
                    log::info!("fix-last hotkey");
                    set_ptt(&ptt_vks, Vec::new());
                    let out = correction::fix_last(&mut history, &dict, cfg.keep_corpus);
                    said_in = after_fix(out, false, &mut mote, &overlay);
                    set_ptt(&ptt_vks, cfg.ptt_vks());
                    ended = ended.or(drop_presses(&hk_rx, forwarding));
                }
                _ => {}
            }
        }
        while let Ok((id, target, caret)) = live_caret_rx.try_recv() {
            // a lookup from an earlier press, or you've moved on: keep the caption where it is
            if id == dictation_id && captioning && target == inject::foreground_hwnd() {
                caption.set_caret(caret);
            }
        }
        while let Ok(text) = caption_rx.try_recv() {
            if captioning {
                caption.show(text);
            }
        }
        while let Ok((id, target, caret)) = caret_rx.try_recv() {
            if id != dictation_id {
                continue;
            }
            caret_pending = false;
            let to = landing_point(awaiting, target, inject::foreground_hwnd(), caret);
            if std::mem::take(&mut unheard_pending) {
                awaiting = None;
                said_in = say(&mut mote, &overlay, Message::plain(unheard_text(silent_mic)), overlay.centre_physical(), to);
            } else if let Some(to) = to {
                mote.launch(overlay.centre_physical(), to);
                overlay.set_quiet(true);
            }
        }
        while let Ok(m) = msg_rx.try_recv() {
            let m = match m {
                PipelineMsg::Replace(id, e, target) => PipelineMsg::Done(id, correction::replace_last(&mut history, e, target)),
                m => m,
            };
            match m {
                PipelineMsg::Processing(id) => {
                    if id == dictation_id && !forwarding {
                        overlay.set(OverlayState::Processing);
                    }
                }
                PipelineMsg::Done(id, e) => {
                    let current = id == dictation_id;
                    let heard = !e.cleaned.is_empty();
                    let unpasted = heard && e.inject.is_none();
                    if current {
                        captioning = false;
                        caption.hide();
                        overlay.set(resting(paused));
                        overlay.set_quiet(false);
                        let finished = std::mem::take(&mut expect_words);
                        match unheard(finished && !heard, mote.is_active(), caret_pending) {
                            Some(Unheard::WaitForCaret) => unheard_pending = true,
                            Some(Unheard::Here) => {
                                // the mote is at (or flying to) the caret: it says it there; if it's already fading, say starts a fresh flight to the pill target
                                awaiting = None;
                                mote.say(Message::plain(unheard_text(silent_mic)), overlay.centre_physical(), Target::Pill(overlay.above_physical()));
                                said_in = Some(inject::foreground_hwnd());
                            }
                            Some(Unheard::AbovePill) => {
                                awaiting = None;
                                said_in = say(&mut mote, &overlay, Message::plain(unheard_text(silent_mic)), overlay.centre_physical(), None);
                            }
                            None => {
                                let same = awaiting.take().is_some_and(|t| t == inject::foreground_hwnd());
                                match on_done(mote.is_active(), heard, same) {
                                    Landing::Dissolve => mote.dissolve(),
                                    Landing::Fade => mote.fade(),
                                    Landing::Pulse => overlay.pulse(),
                                    Landing::Nothing => {}
                                }
                            }
                        }
                    }
                    if unpasted {
                        said_in = say(&mut mote, &overlay, Message::plain(not_pasted()), overlay.centre_physical(), None);
                    }
                    if heard {
                        history.push(e);
                    }
                    if heard && std::mem::take(&mut invite_open) {
                        setup_ui::mark_welcomed();
                    }
                }
                PipelineMsg::Scratch { id, undo, target } => {
                    if id == dictation_id {
                        captioning = false;
                        caption.hide();
                        overlay.set(resting(paused));
                        overlay.set_quiet(false);
                        awaiting = None;
                        expect_words = false;
                        unheard_pending = false;
                    }
                    let said = match undo {
                        true if correction::scratch_last(&mut history, target) => SCRATCHED,
                        true => NOTHING_TO_SCRATCH,
                        false => SCRATCHED,
                    };
                    said_in = say(&mut mote, &overlay, Message::plain(said), overlay.centre_physical(), None);
                }
                PipelineMsg::Error(id, s) => {
                    if id == dictation_id {
                        // an error mid-dictation must not leave the speakers muted or the mic stuck open
                        pending_release = None;
                        output_mute.restore();
                        audio_mode.store(audio::MODE_IDLE, Ordering::Release);
                        captioning = false;
                        caption.hide();
                        overlay.set(resting(paused));
                        awaiting = None;
                        expect_words = false;
                        unheard_pending = false;
                        overlay.set_quiet(false);
                        forwarding = false;
                        listening = false;
                        locked = false;
                        if should_close_mic_after_dictation(cfg.mic_always_on) {
                            close_mic(&mut capture, &audio_mode, &audio_rx);
                        } else {
                            while audio_rx.try_recv().is_ok() {}
                        }
                    }
                    said_in = say(&mut mote, &overlay, Message::plain(&s), overlay.centre_physical(), None);
                }
                // the dictation goes on with the previous version, so its landing is left alone
                PipelineMsg::FileProblem(p) => tray.show(&notice::reload_balloon(&p)),
                PipelineMsg::Replace(..) => {} // turned into Done above
            }
        }
        while let Ok(m) = up_rx.try_recv() {
            match m {
                UpdateMsg::Available(r) => {
                    let tag = r.tag.clone();
                    if offer.available(r) {
                        log::info!("update available: v{tag}");
                        tray.set_update(Some(&update_label(&tag, installed_copy)), true);
                    }
                    // About may have put it in the tray already, without a balloon
                    if offer.offers(&tag) && update::should_alert(&tag, update::read_alerted().as_deref()) {
                        tray.notify_update(&format!("Murmur v{tag} is available"), update_balloon_body(installed_copy));
                        update::write_alerted(&tag);
                        // above the pill too, as macOS may hide the notification; not over a dictation
                        // or another message
                        if cfg.message_bubbles && !mote.is_active() {
                            mote.say(Message::plain(&available(&tag, installed_copy)), overlay.centre_physical(), Target::Pill(overlay.above_physical()));
                        }
                    }
                }
                UpdateMsg::Reconnecting(p) => show_progress(&tray, &mut update_note, &format!("Reconnecting… · {p}%"), p),
                UpdateMsg::UpdateProgress(p) => {
                    if let Some(tag) = offer.in_progress() {
                        show_progress(&tray, &mut update_note, &updating(tag, p), p);
                    }
                }
                UpdateMsg::Downloaded(path) => {
                    pending_install = Some((path, Restart::Ready));
                }
                UpdateMsg::Failed(why) => {
                    log::error!("update download: {why}");
                    update_failed(&tray, &mut offer, &mut update_note);
                    tray.notify("Update failed", &why);
                }
                UpdateMsg::ModelProgress(p) => tray.set_model(Some(&format!("Downloading speech model… {p}%")), false),
                UpdateMsg::ModelUnpacking => tray.set_model(Some("Unpacking speech model…"), false),
                UpdateMsg::ModelReady => {
                    tray.set_model(None, false);
                    tray.notify("New speech model ready", "It's used from the next start.");
                }
                UpdateMsg::ModelFailed(why) => {
                    tray.set_model(Some(&model_offer_label()), true);
                    tray.notify("Speech model download failed", &why);
                }
            }
        }
        if let Some((path, restart)) = &mut pending_install {
            let label = restart.advance(forwarding || expect_words, Instant::now());
            // The installer would force-close the editor. Check before announcing
            // the restart and again at installation in case the editor opened meanwhile.
            if (label.is_some() || *restart == Restart::Install) && editor::is_open() {
                pending_install = None;
                update_failed(&tray, &mut offer, &mut update_note);
                tray.notify("Close the Dictionary & Snippets window to update", "Then choose Update again.");
            } else if let Some(label) = label {
                show_progress(&tray, &mut update_note, label, 100);
            } else if *restart == Restart::Install {
                match update::install(path) {
                    Ok(()) => {
                        log::info!("installing {}; quitting", path.display());
                        return false;
                    }
                    Err(e) => {
                        log::error!("start installer: {e}");
                        pending_install = None;
                        update_failed(&tray, &mut offer, &mut update_note);
                        tray.notify("Update failed", &format!("Couldn't start the installer: {e}"));
                    }
                }
            }
        }
        if last_resting.elapsed() >= Duration::from_secs(1) {
            last_resting = Instant::now();
            // Reap finished child editor processes so they don't linger as zombies on macOS.
            children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
            overlay.refresh_resting();
            let m = invite(&cfg.ptt_key_label());
            if let Some((from, to)) = follow_pill(invite_at, overlay.above_physical()).filter(|_| mote.is_saying(&m)) {
                // closed here, then carried over: a fresh flight from where it was
                mote.dismiss();
                mote.say_until_dismissed(m, from, Target::Pill(to));
                invite_at = to;
            }
            let mins = cfg.idle_unload_minutes;
            if mins > 0 && capture.is_some() && !forwarding && mic_used.elapsed() > cfg.idle_unload() {
                log::info!("closing mic after idle");
                close_mic(&mut capture, &audio_mode, &audio_rx);
            }
        }
        // Any channel event wakes the loop immediately; when completely idle back off to 100 ms.
        let busy = forwarding
            || pending_release.is_some()
            || expect_words
            || captioning
            || mote.is_active()
            || timer.as_ref().is_some_and(Mote::is_active)
            || update_note.as_ref().is_some_and(Mote::is_active)
            || pending_install.is_some()
            || mic_due.is_some()
            || overlay.is_animating();
        let wait = if let Some(rel) = &pending_release {
            rel.until.saturating_duration_since(Instant::now()).min(Duration::from_millis(15))
        } else if busy {
            Duration::from_millis(15)
        } else {
            Duration::from_millis(100)
        };
        let _ = woken.ready_timeout(wait);
        true
    });
    // Release the mic handle and speaker mute immediately instead of holding them during QUIT_WAIT.
    close_mic(&mut capture, &audio_mode, &audio_rx);
    output_mute.restore();
    // a dictation already let go of is still decoded and pasted: Shutdown queues behind it
    let _ = cmd_tx.send(PipelineCmd::Shutdown);
    let quit_at = Instant::now();
    while !pipeline.is_finished() && quit_at.elapsed() < QUIT_WAIT {
        std::thread::sleep(Duration::from_millis(20));
    }
    inject::finish();
    Ok(())
}

/// How long quitting waits for a dictation in progress.
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// Voice level to pill meter, mapping each system's typical loudest speech rms to about 0.8:
/// a laptop's Intel Smart Sound array reads 0.075 on Windows, a MacBook's built-in mic 0.02.
#[cfg(windows)]
const METER_GAIN: f32 = 11.0;
#[cfg(target_os = "macos")]
const METER_GAIN: f32 = 40.0;

/// How long a dictation keeps hearing after the key comes up, so its last word isn't clipped.
pub(crate) const RELEASE_TAIL: Duration = Duration::from_millis(100);

struct ReleaseCtx<'a> {
    loudest: &'a mut f32,
    silent_mic: &'a mut bool,
    output_mute: &'a mut audio_out::OutputMute,
    forwarding: &'a mut bool,
    listening: &'a mut bool,
    locked: &'a mut bool,
    audio_mode: &'a AtomicU8,
    audio_rx: &'a crossbeam_channel::Receiver<Vec<f32>>,
    cmd_tx: &'a crossbeam_channel::Sender<PipelineCmd>,
    capture: &'a mut Option<audio::Capture>,
    mic_always_on: bool,
}

fn finish_release(rel: PendingRelease, ctx: &mut ReleaseCtx<'_>) {
    while let Ok(chunk) = ctx.audio_rx.try_recv() {
        *ctx.loudest = ctx.loudest.max(audio::rms(&chunk));
        let _ = ctx.cmd_tx.send(PipelineCmd::Audio(chunk));
    }
    log::info!("loudest voice rms {:.3}", *ctx.loudest);
    *ctx.silent_mic = *ctx.forwarding && is_silent(*ctx.loudest);
    if *ctx.silent_mic {
        log::warn!("the mic sent only silence; it may be blocked in privacy settings, muted, or the wrong input");
    }
    *ctx.loudest = 0.0;
    ctx.output_mute.restore();
    ctx.audio_mode.store(audio::MODE_IDLE, Ordering::Release);
    *ctx.forwarding = false;
    *ctx.listening = false;
    *ctx.locked = false;
    let _ = ctx.cmd_tx.send(if rel.edit {
        PipelineCmd::Edit { id: rel.id, released: rel.released, target: rel.target }
    } else {
        PipelineCmd::Stop { id: rel.id, released: rel.released, target: rel.target }
    });
    if should_close_mic_after_dictation(ctx.mic_always_on) {
        close_mic(ctx.capture, ctx.audio_mode, ctx.audio_rx);
    }
}

/// Drops the hotkey events that came in while a window was open, so a key pressed there doesn't
/// dictate. A recording that was already going keeps its end: dropping that Release or Cancel
/// would leave the mic open and the pill stuck on Locked.
fn drop_presses(rx: &crossbeam_channel::Receiver<HotkeyEvent>, recording: bool) -> Option<HotkeyEvent> {
    let mut end = None;
    while let Ok(ev) = rx.try_recv() {
        if recording && end.is_none() && matches!(ev, HotkeyEvent::Release | HotkeyEvent::Edit | HotkeyEvent::Cancel) {
            end = Some(ev);
        }
    }
    end
}

const UNHEARD: &str = "Didn't catch that";

/// Said instead of UNHEARD when the mic sent only zeros. Windows and macOS both hand a blocked
/// app digital silence rather than an error, so "Didn't catch that" sent you to speak up.
#[cfg(windows)]
const SILENT_MIC: &str = "Your mic is silent. Check Windows mic privacy and input.";
#[cfg(not(windows))]
const SILENT_MIC: &str = "Your mic is silent. Allow Murmur in Privacy & Security.";

/// Below any real microphone's noise floor: a room reads about 1e-4 even when you say nothing.
const SILENT_RMS: f32 = 1e-5;

fn is_silent(loudest_rms: f32) -> bool {
    loudest_rms < SILENT_RMS
}

fn unheard_text(silent_mic: bool) -> &'static str {
    if silent_mic {
        SILENT_MIC
    } else {
        UNHEARD
    }
}

/// Said when a dictation was heard but the paste failed, so it isn't lost silently.
fn not_pasted() -> &'static str {
    #[cfg(target_os = "macos")]
    if !platform::accessibility_trusted(false) {
        return "Allow Murmur in Accessibility to paste. Text saved in History.";
    }
    "Saved in History. Choose Paste last dictation to retry."
}
const SCRATCHED: &str = "Scratched";
/// The last dictation is over a minute old, typed in, or in another window: one undo can't take it out.
const NOTHING_TO_SCRATCH: &str = "Nothing to scratch";

/// What the pill says on first run until you first press the key.
fn invite(key: &str) -> Message {
    use correction_ui::{rgb, GREEN, TEXT};
    Message(vec![("Hold ".into(), rgb(TEXT)), (key.to_string(), rgb(GREEN)), (" and talk".into(), rgb(TEXT))])
}

/// The pill moved (it follows the foreground window's monitor): carry the invitation from
/// where it was said to above the pill's new place.
fn follow_pill(said_at: (f32, f32), above: (f32, f32)) -> Option<((f32, f32), (f32, f32))> {
    ((said_at.0 - above.0).abs() > 1.0 || (said_at.1 - above.1).abs() > 1.0).then_some((said_at, above))
}

#[derive(Debug, PartialEq)]
enum MicStart {
    Now,
    /// once the card's dot has reached the pill: a Bluetooth mic can take a second to open,
    /// and the loop that draws the mote waits on it
    AfterCarry,
    Never,
}

fn mic_at_start(always_on: bool, carried: bool) -> MicStart {
    match (always_on, carried) {
        (false, _) => MicStart::Never,
        (true, false) => MicStart::Now,
        (true, true) => MicStart::AfterCarry,
    }
}

/// Where "Didn't catch that" goes when a dictation ends with no words.
#[derive(Debug, PartialEq)]
enum Unheard {
    /// the mote is already out: it says it where it is
    Here,
    /// the caret is still being looked up: say it once it's known
    WaitForCaret,
    AbovePill,
}

/// Only a finished dictation (`expect_words`: a Release sent Stop) is unheard; a cancelled
/// hold ends with no words too, and says nothing.
fn unheard(expect_words: bool, mote_active: bool, caret_pending: bool) -> Option<Unheard> {
    if !expect_words {
        return None;
    }
    Some(if mote_active {
        Unheard::Here
    } else if caret_pending {
        Unheard::WaitForCaret
    } else {
        Unheard::AbovePill
    })
}

/// Said above the pill, since a notification can be switched off or hidden by Focus.
/// The note above the pill when an update is found; right-clicking the pill opens the menu.
fn available(tag: &str, installed: bool) -> String {
    if installed {
        format!("Murmur v{tag} is available. Right-click the pill to update.")
    } else {
        format!("Murmur v{tag} is available. Right-click the pill to get it.")
    }
}

/// The note above the pill while an update downloads; it fills as the percent rises.
fn updating(tag: &str, percent: u8) -> String {
    format!("Updating to Murmur v{tag} · {percent}%")
}

const RESTARTING: &str = "Restarting…";
const WAITING: &str = "Update ready · Waiting for dictation";

#[derive(Debug, PartialEq)]
enum Restart {
    Ready,
    Waiting,
    ConfirmUntil(Instant),
    Install,
}

impl Restart {
    /// Installing quits Murmur. Keep the ready note up until the paste finishes,
    /// then show the restart notice for a full beat, even after another key press.
    fn advance(&mut self, dictating: bool, now: Instant) -> Option<&'static str> {
        if dictating {
            if *self != Self::Waiting {
                *self = Self::Waiting;
                return Some(WAITING);
            }
        } else {
            match self {
                Self::Ready | Self::Waiting => {
                    *self = Self::ConfirmUntil(now + motion::scaled(motion::duration::CONFIRM));
                    return Some(RESTARTING);
                }
                Self::ConfirmUntil(at) if now >= *at => *self = Self::Install,
                _ => {}
            }
        }
        None
    }
}

/// The mote says `m`, flying from `from` to `to`, or to just above the pill with no caret.
/// Returns the window a caret message is about, for `said_in`.
fn say(mote: &mut Mote, overlay: &Overlay, m: Message, from: (f32, f32), to: Option<(f32, f32)>) -> Option<isize> {
    match to {
        Some(p) => {
            mote.say(m, from, Target::Caret(p));
            Some(inject::foreground_hwnd())
        }
        None => {
            mote.say(m, from, Target::Pill(overlay.above_physical()));
            None
        }
    }
}

/// The caret in the window in front, if it has one.
fn foreground_caret() -> Option<(f32, f32)> {
    match caret::find(inject::foreground_hwnd()) {
        Some(caret::Anchor::Caret(r)) => Some(mote::caret_point(r)),
        _ => None,
    }
}

/// Answers fix-last at the caret. From the tray with nothing to fix, above the pill instead.
fn after_fix(out: correction::FixOutcome, from_tray: bool, mote: &mut Mote, overlay: &Overlay) -> Option<isize> {
    let to = if out.nothing_to_fix && from_tray { None } else { foreground_caret() };
    let from = out.card.unwrap_or_else(|| overlay.centre_physical());
    correction::fix_message(&out).and_then(|m| say(mote, overlay, m, from, to))
}

/// Whether a held key shows Listening: only once its key-down started a dictation. A mic that
/// failed to open, or a pause, leaves nothing to listen to.
fn listens_on_press(paused: bool, forwarding: bool) -> bool {
    !paused && forwarding
}

/// Whether the mic handle must be dropped when a dictation ends (release, cancel, or error).
fn should_close_mic_after_dictation(mic_always_on: bool) -> bool {
    !mic_always_on
}

/// Whether a mic whose stream died is opened again now, or left for the next key-down.
fn reopen_after_loss(paused: bool, always_on: bool, forwarding: bool) -> bool {
    !paused && (always_on || forwarding)
}

fn open_mic(
    audio_tx: &crossbeam_channel::Sender<Vec<f32>>,
    lost_tx: &crossbeam_channel::Sender<()>,
    microphone: &str,
    audio_mode: &Arc<AtomicU8>,
) -> Option<audio::Capture> {
    match audio::Capture::start_on_gated(audio_tx.clone(), lost_tx.clone(), microphone, Some(audio_mode.clone())) {
        Ok(c) => Some(c),
        Err(e) => {
            log::error!("open mic: {e:#}");
            None
        }
    }
}

/// Opens the mic where nobody just pressed the key (a resume, a lost device, the deferred
/// first-run open), so a failure goes to the corner.
fn open_mic_or_balloon(
    audio_tx: &crossbeam_channel::Sender<Vec<f32>>,
    lost_tx: &crossbeam_channel::Sender<()>,
    tray: &Tray,
    cfg: &Config,
    audio_mode: &Arc<AtomicU8>,
) -> Option<audio::Capture> {
    let c = open_mic(audio_tx, lost_tx, &cfg.microphone, audio_mode);
    if c.is_none() {
        tray.show(&notice::mic_balloon(&cfg.ptt_key_label()));
    }
    c
}

fn timer_label(elapsed: u64, max: u64) -> String {
    let left = max.saturating_sub(elapsed);
    let time = format!("{}:{:02}", elapsed / 60, elapsed % 60);
    if left <= 15 { format!("{time} · Stops in {left}s") } else { format!("Hands-free · {time}") }
}

#[test]
fn timer_warns_only_near_the_limit() {
    assert_eq!(timer_label(61, 300), "Hands-free · 1:01");
    assert_eq!(timer_label(285, 300), "4:45 · Stops in 15s");
    assert_eq!(timer_label(301, 300), "5:01 · Stops in 0s");
}

fn resting(paused: bool) -> OverlayState {
    if paused { OverlayState::Paused } else { OverlayState::Idle }
}

/// Start once, whether requested from About, the menu or a notification.
fn start_update(r: update::Release, tray: &Tray, tx: &crossbeam_channel::Sender<UpdateMsg>, overlay: &Overlay, note: &mut Option<Mote>) {
    tray.notify(&format!("Updating to Murmur v{}", r.tag), "Murmur restarts when it's installed.");
    let label = updating(&r.tag, 0);
    tray.set_update(Some(&label), false);
    // Allocate a separate click-through window only when the first download starts.
    if note.is_none() {
        *note = Mote::create(true).map_err(|e| log::warn!("update progress window: {e:#}")).ok();
    }
    if let Some(note) = note {
        note.say_progress(Message::plain(&label), overlay.centre_physical(), Target::Pill(overlay.above_physical()));
    }
    let tx = tx.clone();
    std::thread::spawn(move || {
        let last = std::cell::Cell::new(0);
        let msg = match update::download_with_retry_notice(&r, &update::download_dir(), &mut |n| {
            let p = percent(n, r.setup_size);
            if last.replace(p) != p {
                let _ = tx.send(UpdateMsg::UpdateProgress(p));
            }
        }, &mut || { let _ = tx.send(UpdateMsg::Reconnecting(last.get())); }) {
            Ok(path) => UpdateMsg::Downloaded(path),
            Err(e) => UpdateMsg::Failed(update::failure_text(&e)),
        };
        let _ = tx.send(msg);
    });
}

fn show_progress(tray: &Tray, note: &mut Option<Mote>, label: &str, percent: u8) {
    tray.set_update(Some(label), false);
    if let Some(note) = note {
        note.progress(Message::plain(label), percent as f32 / 100.0);
    }
}

fn update_failed(tray: &Tray, offer: &mut update::Offer, note: &mut Option<Mote>) {
    if let Some(note) = note {
        note.dismiss();
    }
    offer.failed();
    if let Some(r) = offer.release() {
        tray.set_update(Some(&update_label(&r.tag, true)), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_mic_says_so_instead_of_didnt_catch_that() {
        assert!(is_silent(0.0), "a blocked mic sends zeros");
        assert!(!is_silent(1e-4), "a quiet room is not a blocked mic");
        assert_eq!(unheard_text(true), SILENT_MIC);
        assert_eq!(unheard_text(false), UNHEARD);
    }

    #[test]
    fn a_window_keeps_the_end_of_a_recording_and_drops_new_presses() {
        let (tx, rx) = crossbeam_channel::unbounded();
        for ev in [HotkeyEvent::Down, HotkeyEvent::Cancel, HotkeyEvent::Release] {
            tx.send(ev).unwrap();
        }
        assert_eq!(drop_presses(&rx, true), Some(HotkeyEvent::Cancel));
        assert!(rx.try_recv().is_err());
        for ev in [HotkeyEvent::Down, HotkeyEvent::Cancel] {
            tx.send(ev).unwrap();
        }
        assert_eq!(drop_presses(&rx, false), None, "a tap made in the window starts nothing");
    }

    fn args(a: &[&str]) -> impl Iterator<Item = String> {
        a.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn model_offer_names_the_download_size() {
        assert_eq!(model_offer_label(), "Download new speech model (482 MB)…");
    }

    #[test]
    fn percent_is_whole_and_capped() {
        assert_eq!(percent(0, 482_468_385), 0);
        assert_eq!(percent(241_234_192, 482_468_385), 49);
        assert_eq!(percent(482_468_385, 482_468_385), 100);
        assert_eq!(percent(10, 0), 100);
    }

    #[test]
    fn on_demand_mic_closes_after_dictation_end_or_error() {
        assert!(should_close_mic_after_dictation(false));
        assert!(!should_close_mic_after_dictation(true));
    }

    #[test]
    fn smoke_check_initializes_resampler_and_defaults() {
        run_smoke_check().expect("smoke check succeeds");
    }

    #[test]
    fn a_lost_mic_is_reopened_when_it_would_be_open() {
        // (paused, always_on, forwarding)
        assert!(reopen_after_loss(false, true, false));
        assert!(reopen_after_loss(false, false, true));
        assert!(reopen_after_loss(false, true, true));
    }

    #[test]
    fn a_lost_mic_stays_closed_when_paused_or_opened_on_demand() {
        assert!(!reopen_after_loss(false, false, false));
        assert!(!reopen_after_loss(true, true, false));
        assert!(!reopen_after_loss(true, false, true));
    }

    #[test]
    fn a_held_key_shows_listening_only_when_the_dictation_started() {
        assert!(listens_on_press(false, true));
        // the mic failed on key-down, so nothing is being heard
        assert!(!listens_on_press(false, false));
        assert!(!listens_on_press(true, true));
    }

    #[test]
    fn only_a_finished_dictation_with_no_words_is_unheard() {
        assert_eq!(unheard(false, true, false), None, "a cancelled hold (tap, Esc, Shift) says nothing");
        assert_eq!(unheard(true, true, false), Some(Unheard::Here), "the mote is out: it says it where it is");
        assert_eq!(unheard(true, false, true), Some(Unheard::WaitForCaret), "the caret lookup is still running");
        assert_eq!(unheard(true, false, false), Some(Unheard::AbovePill), "no caret found");
    }

    #[test]
    fn restart_waits_for_dictation_and_gives_a_new_press_another_beat() {
        let mut state = Restart::Ready;
        let start = Instant::now();
        let beat = motion::scaled(motion::duration::CONFIRM);
        assert_eq!(state.advance(true, start), Some(WAITING));
        assert_eq!(state.advance(true, start + beat), None);
        assert_eq!(state.advance(false, start + beat), Some(RESTARTING));
        assert_eq!(state.advance(true, start + beat * 2), Some(WAITING));
        assert_eq!(state.advance(false, start + beat * 3), Some(RESTARTING));
        assert_eq!(state, Restart::ConfirmUntil(start + beat * 4));
        assert_eq!(state.advance(false, start + beat * 4), None);
        assert_eq!(state, Restart::Install);
    }

    #[test]
    fn update_label_depends_on_the_copy() {
        assert_eq!(update_label("0.4.5", true), "Update to v0.4.5…");
        assert_eq!(update_label("0.4.5", false), "Get v0.4.5…");
    }

    #[test]
    fn available_note_says_what_to_do() {
        assert_eq!(available("0.5.11", true), "Murmur v0.5.11 is available. Right-click the pill to update.");
        assert!(available("0.5.11", false).ends_with("to get it."));
    }

    #[test]
    fn update_balloon_says_what_to_do() {
        assert!(update_balloon_body(true).starts_with("Click here to update"));
        assert!(update_balloon_body(false).starts_with("Click here to get it"));
        // Windows cuts a balloon's text at 255 UTF-16 units
        assert!(update_balloon_body(true).len() < 256 && update_balloon_body(false).len() < 256);
    }

    #[test]
    fn editor_flags_select_the_tab() {
        assert_eq!(wants_editor(args(&["murmur.exe", "--dictionary"])), Some(editor::Tab::Dictionary));
        assert_eq!(wants_editor(args(&["murmur.exe", "--snippets"])), Some(editor::Tab::Snippets));
        assert_eq!(wants_editor(args(&["murmur.exe"])), None);
        assert_eq!(wants_editor(args(&["murmur.exe", "--other"])), None);
    }

    fn big_log(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("murmur.log");
        std::fs::write(&p, vec![b'x'; MAX_LOG_BYTES as usize + 1]).unwrap();
        p
    }

    #[test]
    fn oversized_log_starts_over_and_keeps_the_old_one_when_allowed() {
        let p = big_log("truncate");
        let old = p.with_extension("log.1");
        std::fs::write(&old, b"older").unwrap();
        drop(open_log(&p, true).unwrap());
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
        assert_eq!(std::fs::metadata(&old).unwrap().len(), MAX_LOG_BYTES + 1, "the previous run's log replaces the older one");
    }

    #[test]
    fn oversized_log_is_kept_when_truncation_is_not_allowed() {
        let p = big_log("keep");
        drop(open_log(&p, false).unwrap());
        assert_eq!(std::fs::metadata(&p).unwrap().len(), MAX_LOG_BYTES + 1);
    }

    #[test]
    fn the_invitation_follows_the_pill_to_another_monitor() {
        assert_eq!(follow_pill((960.0, 1000.0), (960.4, 1000.0)), None, "same place");
        assert_eq!(follow_pill((960.0, 1000.0), (2880.0, 1000.0)), Some(((960.0, 1000.0), (2880.0, 1000.0))));
    }

    #[test]
    fn the_mic_waits_for_the_carry_on_first_run() {
        assert_eq!(mic_at_start(true, false), MicStart::Now);
        assert_eq!(mic_at_start(true, true), MicStart::AfterCarry, "opening it would stall the card's dot mid-handover");
        assert_eq!(mic_at_start(false, true), MicStart::Never);
        assert_eq!(mic_at_start(false, false), MicStart::Never);
    }

    #[test]
    fn the_invitation_names_the_key_in_green() {
        let m = invite("Right Ctrl");
        let text: String = m.0.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(text, "Hold Right Ctrl and talk");
        let key = m.0.iter().find(|(s, _)| s == "Right Ctrl").expect("the key is its own run");
        assert_eq!(key.1, correction_ui::rgb(correction_ui::GREEN));
        assert!(m.0.iter().filter(|(s, _)| s != "Right Ctrl").all(|(_, c)| *c == correction_ui::rgb(correction_ui::TEXT)));
    }
}
