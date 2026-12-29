use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ptt_key: String,
    pub model_dir: String,
    pub idle_unload_minutes: u64,
    /// CPU threads for recognition. None = one per core, up to 8: see `recognition_threads`.
    /// Left out of a new config.toml so the default follows the machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<i32>,
    pub min_silence_ms: u32,
    pub fillers: Vec<String>,
    pub spoken_commands: bool,
    /// Drop stutters: a word said twice ("the the"), a word cut off and restarted ("rel relevant",
    /// "need to d do") and a phrase started again ("will you will you").
    pub drop_stutters: bool,
    /// Keep the second of two like items with a marker between them: "Tuesday, no, Wednesday",
    /// "at 3, I mean 4".
    pub self_corrections: bool,
    /// Keep the mic open between dictations so the first consonant is not lost to device
    /// start-up. It closes after `idle_unload_minutes` without a dictation. false = open on press.
    pub mic_always_on: bool,
    /// Empty follows the system input. Otherwise a persistent CPAL device ID.
    pub microphone: String,
    /// Mute the default speaker while the PTT key is held (Spotify, YouTube ...).
    pub mute_output: bool,
    /// Hands-free (double-tap) recordings stop and paste after this many minutes.
    pub hands_free_max_minutes: u64,
    /// Also log dictated text (DEBUG level). Off by default for privacy.
    pub debug_log: bool,
    /// Shape the text for the app it lands in. Email: a dictated greeting and sign-off get their
    /// own lines. Chat: a one-sentence message loses its full stop. Code: file names
    /// take the spelling on screen. false = the same output everywhere.
    pub format_by_context: bool,
    /// Apps treated as email, compared without regard to case: exe names on Windows, bundle ids
    /// on macOS. Each system ignores the other's, so one list serves both.
    pub email_apps: Vec<String>,
    /// Window-title fragments treated as email. They count in browsers only.
    pub email_titles: Vec<String>,
    /// Apps treated as chat, named as in `email_apps`.
    pub chat_apps: Vec<String>,
    /// Sites treated as chat when a browser tab's title names them on their own: "general - Acme - Slack".
    pub chat_titles: Vec<String>,
    /// Editors and terminals, named as in `email_apps`.
    pub code_apps: Vec<String>,
    /// Turn a spoken list ("number one, … number two, …") into one item per line.
    pub spoken_lists: bool,
    /// Spoken words that become symbols ("dot" → "."). A `[symbols]` table in config.toml
    /// replaces the whole list. Empty = symbols stay as words.
    pub symbols: BTreeMap<String, String>,
    /// Show the words at the caret while you speak, from a small model downloaded on first use. What is pasted is unchanged. false = no preview and no download.
    pub live_preview: bool,
    /// Say Murmur's messages ("Didn't catch that", an update) in a bubble at the caret or under
    /// the pill. false = as notifications; the dot still flies to the caret as you let go.
    pub message_bubbles: bool,
    /// Spell names the way the field you're typing in already spells them: as you press the key,
    /// the field's text is read for names, used for that dictation, and dropped. false = never read.
    pub screen_words: bool,
    /// Let a local AI model untangle self-corrections the rules can't ("ship it today, sorry,
    /// Friday after QA signs off"). Runs only when a correction word opens a clause, gives up after
    /// 2.5 s, and is never allowed to add a word. Needs Ollama (or another OpenAI-style server).
    pub rewrite: bool,
    /// The OpenAI-style endpoint the rewrite talks to.
    pub rewrite_url: String,
    /// The model the rewrite asks for.
    pub rewrite_model: String,
    /// Keep every dictation's heard and pasted text, and your fix-last corrections, in
    /// corpus.jsonl beside this file, to measure accuracy on your own speech. Stays on this machine.
    pub keep_corpus: bool,
    /// Keep History in history.jsonl beside this file, so it's there after a restart and
    /// `murmur --mcp` can read it. false = History is only in memory.
    pub keep_history: bool,
    /// Write small numbers (1–9) as digits in counts and labels ("step 1", "2 branches", "1 year"),
    /// while keeping "one" spelled out when it's a pronoun or prose determiner ("this one",
    /// "one continuous sentence", "one of the"). false = keep single-word numbers under 10 as words.
    pub small_numbers_as_digits: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ptt_key: DEFAULT_PTT_KEY.into(),
            model_dir: DEFAULT_MODEL_DIR.into(),
            idle_unload_minutes: 15,
            threads: None,
            min_silence_ms: 500,
            fillers: ["um", "uh", "er", "hmm", "mm"].iter().map(|s| s.to_string()).collect(),
            spoken_commands: true,
            drop_stutters: true,
            self_corrections: true,
            mic_always_on: true,
            microphone: String::new(),
            mute_output: true,
            hands_free_max_minutes: 5,
            debug_log: false,
            format_by_context: true,
            email_apps: EMAIL_APPS.iter().map(|s| s.to_string()).collect(),
            email_titles: ["Gmail", "Outlook", "Proton Mail", "Yahoo Mail"].iter().map(|s| s.to_string()).collect(),
            chat_apps: CHAT_APPS.iter().map(|s| s.to_string()).collect(),
            chat_titles: ["Slack", "Microsoft Teams", "WhatsApp", "Messenger", "Discord", "Telegram"].iter().map(|s| s.to_string()).collect(),
            code_apps: CODE_APPS.iter().map(|s| s.to_string()).collect(),
            spoken_lists: true,
            symbols: SYMBOLS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            live_preview: false,
            message_bubbles: false,
            screen_words: true,
            rewrite: false,
            rewrite_url: "http://localhost:11434/v1".into(),
            rewrite_model: "gemma3:4b".into(),
            keep_corpus: false,
            keep_history: false,
            small_numbers_as_digits: false,
        }
    }
}

const SYMBOLS: &[(&str, &str)] = &[
    ("slash", "/"),
    ("backslash", "\\"),
    ("dot", "."),
    ("dash", "-"),
    ("hyphen", "-"),
    ("underscore", "_"),
    ("colon", ":"),
    ("at sign", "@"),
    ("open paren", "("),
    ("close paren", ")"),
    ("percent", "%"),
];

const EMAIL_APPS: &[&str] =&["OUTLOOK.EXE", "olk.exe", "thunderbird.exe", "com.apple.mail", "com.microsoft.Outlook", "org.mozilla.thunderbird"];
const CHAT_APPS: &[&str] = &[
    "slack.exe",
    "ms-teams.exe",
    "Teams.exe",
    "WhatsApp.exe",
    "WhatsApp.Root.exe",
    "Discord.exe",
    "Telegram.exe",
    "Signal.exe",
    "com.apple.MobileSMS",
    "com.tinyspeck.slackmacgap",
    "com.microsoft.teams2",
    "com.microsoft.teams",
    "net.whatsapp.WhatsApp",
    "com.hnc.Discord",
    "ru.keepcoder.Telegram",
    "com.tdesktop.Telegram",
    "org.whispersystems.signal-desktop",
];
const T3_CODE: &str = "com.t3tools.t3code";
const CODE_APPS: &[&str] = &[
    "Code.exe",
    "Cursor.exe",
    "Windsurf.exe",
    "zed.exe",
    "devenv.exe",
    "idea64.exe",
    "eclipse.exe",
    "WindowsTerminal.exe",
    "com.microsoft.VSCode",
    "com.todesktop.230313mzl4w4u92", // Cursor
    "com.exafunction.windsurf",
    "dev.zed.Zed",
    "com.apple.dt.Xcode",
    "com.jetbrains.intellij",
    "com.jetbrains.intellij.ce",
    "com.jetbrains.WebStorm",
    "com.jetbrains.pycharm",
    "com.jetbrains.rustrover",
    "com.sublimetext.4",
    T3_CODE,
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "dev.warp.Warp-Stable",
    "org.alacritty",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
];
/// `email_apps` as releases before the Mac port wrote it.
const WINDOWS_ONLY_EMAIL_APPS: &[&str] = &["OUTLOOK.EXE", "olk.exe", "thunderbird.exe"];

/// Brings an `email_apps` still at the Windows-only default up to the current one, in `cfg` and
/// in config.toml, where it can be seen and edited. A list someone changed is left alone.
pub fn upgrade_email_apps(cfg: &mut Config) -> Result<bool> {
    if cfg.email_apps != WINDOWS_ONLY_EMAIL_APPS {
        return Ok(false);
    }
    cfg.email_apps = Config::default().email_apps;
    let path = config_dir().join("config.toml");
    let text = std::fs::read_to_string(&path).context("read config.toml")?;
    write_with_backup(&path, &set_email_apps_lines(&text, &cfg.email_apps))?;
    Ok(true)
}

// Use the TOML parser's byte ranges so comments, strings and nested tables cannot
// change which lines a settings edit replaces.
fn setting_span(text: &str, key: &str) -> Option<std::ops::Range<usize>> {
    let fields: std::collections::HashMap<String, toml::Spanned<toml::Value>> = toml::from_str(text).ok()?;
    Some(fields.get(key)?.span())
}

fn set_email_apps_lines(text: &str, apps: &[String]) -> String {
    let Some(span) = setting_span(text, "email_apps") else { return text.to_string() };
    let items = apps.iter().map(|a| format!("    {},\n", toml::Value::String(a.clone()))).collect::<String>();
    let mut out = text.to_string();
    out.replace_range(span, &format!("[\n{items}]"));
    out
}

/// The push-to-talk key out of the box: Right Ctrl, or Right Option on a Mac, which has no Right Ctrl.
#[cfg(windows)]
const DEFAULT_PTT_KEY: &str = "RControl";
#[cfg(not(windows))]
const DEFAULT_PTT_KEY: &str = "RAlt";
#[cfg(windows)]
const DEFAULT_PTT_VK: u16 = VK_RCONTROL;
#[cfg(not(windows))]
const DEFAULT_PTT_VK: u16 = 0xA5;

/// Kept as a `%VAR%` path so config.toml holds no user name and still matches the default.
#[cfg(windows)]
const DEFAULT_MODEL_DIR: &str = "%LOCALAPPDATA%\\Murmur\\models\\sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8";
#[cfg(not(windows))]
const DEFAULT_MODEL_DIR: &str = "%HOME%/Library/Application Support/Murmur/models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8";

/// `model_dir` defaults of earlier releases, newest first. When a release pins a new model, the
/// default it replaces goes here, so installs still on it are offered the new one.
pub const PREVIOUS_DEFAULTS: &[&str] = &[];

#[derive(Debug, PartialEq)]
pub enum ModelState {
    Current,
    /// The new default model is installed; `old` is the previous default's folder, now unused.
    Switched { old: PathBuf },
    /// Still on a previous default; the current default can be downloaded.
    UpgradeAvailable,
}

/// Moves a config on a previous default model to the current default once that's installed.
/// Only `cfg` in memory changes: config.toml keeps its comments and hand edits.
pub fn resolve_model(cfg: &mut Config, installed: impl Fn(&Path) -> bool) -> ModelState {
    resolve_with(cfg, PREVIOUS_DEFAULTS, installed)
}

fn resolve_with(cfg: &mut Config, previous: &[&str], installed: impl Fn(&Path) -> bool) -> ModelState {
    if !previous.contains(&cfg.model_dir.as_str()) {
        return ModelState::Current;
    }
    let old = cfg.model_dir_path();
    let current = Config::default();
    if installed(&current.model_dir_path()) {
        cfg.model_dir = current.model_dir;
        ModelState::Switched { old }
    } else if installed(&old) {
        ModelState::UpgradeAvailable
    } else {
        cfg.model_dir = current.model_dir;
        ModelState::Current
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().expect("APPDATA").join("Murmur")
}

/// A file's modified time, `None` when it doesn't exist. Used to notice writes by another process.
pub type Stamp = Option<SystemTime>;

#[derive(Debug, PartialEq)]
pub enum SaveOutcome {
    Saved(Stamp),
    /// The file changed since it was loaded; nothing was written.
    Conflict,
}

pub fn file_stamp(p: &Path) -> Stamp {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Writes `contents` through a unique `.tmp` (fsynced) and a rename, keeping the previous version as `.bak`.
pub fn write_with_backup(p: &Path, contents: &str) -> Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if p.exists() {
        if let Err(e) = std::fs::copy(p, p.with_extension("toml.bak")) {
            log::warn!("failed to back up {name}: {e}");
        }
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = p.with_extension(format!("toml.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(contents.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("write {name}.tmp"));
    }
    if let Err(e) = std::fs::rename(&tmp, p) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("rename {name}.tmp"));
    }
    Ok(())
}

/// Writes only if the file is still the version stamped at load (or at the last save).
pub fn write_if_unchanged(p: &Path, stamp: Stamp, contents: &str) -> Result<SaveOutcome> {
    if file_stamp(p) != stamp {
        return Ok(SaveOutcome::Conflict);
    }
    write_with_backup(p, contents)?;
    Ok(SaveOutcome::Saved(file_stamp(p)))
}

/// Expand `%VAR%` segments using the process environment. Unknown vars are left as-is.
pub fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

const VK_RCONTROL: u16 = 0xA3;
const VK_RSHIFT: u16 = 0xA1;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
const VK_F1: u16 = 0x70;

/// (config name, virtual-key code, label) of the PTT keys that aren't function keys. None of them
/// types anything: the key is watched, not swallowed, so it still reaches the app in front.
/// A chord is named and labelled in this order. The names are the same on both systems; the
/// labels are what the keys say: Alt is Option and Win is Command on a Mac.
#[cfg(windows)]
const PTT_KEYS: [(&str, u16, &str); 10] = [
    ("RControl", VK_RCONTROL, "Right Ctrl"),
    ("LControl", 0xA2, "Left Ctrl"),
    ("RAlt", 0xA5, "Right Alt"),
    ("LAlt", 0xA4, "Left Alt"),
    ("RShift", VK_RSHIFT, "Right Shift"),
    ("CapsLock", 0x14, "Caps Lock"),
    ("ScrollLock", 0x91, "Scroll Lock"),
    ("Pause", 0x13, "Pause"),
    ("LWin", VK_LWIN, "Left Win"),
    ("RWin", VK_RWIN, "Right Win"),
];
#[cfg(not(windows))]
const PTT_KEYS: [(&str, u16, &str); 10] = [
    ("RControl", VK_RCONTROL, "Right Control"),
    ("LControl", 0xA2, "Left Control"),
    ("RAlt", 0xA5, "Right Option"),
    ("LAlt", 0xA4, "Left Option"),
    ("RShift", VK_RSHIFT, "Right Shift"),
    ("CapsLock", 0x14, "Caps Lock"),
    ("ScrollLock", 0x91, "Scroll Lock"),
    ("Pause", 0x13, "Pause"),
    ("LWin", VK_LWIN, "Left Command"),
    ("RWin", VK_RWIN, "Right Command"),
];

/// Other spellings config.toml accepts, Mac key names among them.
const PTT_ALIASES: [(&str, &str); 10] = [
    ("RCtrl", "RControl"),
    ("LCtrl", "LControl"),
    ("RMenu", "RAlt"),
    ("LMenu", "LAlt"),
    ("ROption", "RAlt"),
    ("LOption", "LAlt"),
    ("RCommand", "RWin"),
    ("LCommand", "LWin"),
    ("RCmd", "RWin"),
    ("LCmd", "LWin"),
];

/// Virtual-key code for one key name from config.toml, any case; F1 to F24 included.
pub fn ptt_vk_of(name: &str) -> Option<u16> {
    let name = PTT_ALIASES.iter().find(|(a, _)| a.eq_ignore_ascii_case(name)).map_or(name, |(_, n)| n);
    if let Some((_, vk, _)) = PTT_KEYS.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name)) {
        return Some(*vk);
    }
    let n: u16 = name.strip_prefix(['f', 'F'])?.parse().ok()?;
    (1..=24).contains(&n).then(|| VK_F1 + n - 1)
}

/// The keys of a `ptt_key` setting: one key, or a chord like "LControl+LAlt" that is held together.
pub fn ptt_vks_of(name: &str) -> Option<Vec<u16>> {
    let vks = name.split('+').map(|part| ptt_vk_of(part.trim())).collect::<Option<Vec<u16>>>()?;
    usable(&vks)
}

/// The name config.toml stores for a PTT key or chord.
pub fn ptt_name_of(vks: &[u16]) -> Option<String> {
    Some(usable(vks)?.iter().filter_map(|vk| ptt_key_of(*vk)).map(|(name, _)| name).collect::<Vec<_>>().join("+"))
}

/// A PTT key or chord as a person would name it ("Right Ctrl", "Left Ctrl + Left Alt").
pub fn ptt_label_of(vks: &[u16]) -> Option<String> {
    Some(usable(vks)?.iter().filter_map(|vk| ptt_key_of(*vk)).map(|(_, label)| label).collect::<Vec<_>>().join(" + "))
}

/// `vks` without repeats and in the order they're named, if they can be a PTT key: a known key
/// other than Win on its own, or several of Ctrl, Alt and Win.
fn usable(vks: &[u16]) -> Option<Vec<u16>> {
    let mut vks = vks.to_vec();
    if vks.iter().any(|vk| ptt_key_of(*vk).is_none()) {
        return None;
    }
    vks.sort_by_key(|vk| PTT_KEYS.iter().position(|(_, v, _)| v == vk));
    vks.dedup();
    let chord = chord_vks();
    match vks.as_slice() {
        [] => None,
        // Win on its own opens Start when it's let go
        [vk] => (!matches!(*vk, VK_LWIN | VK_RWIN)).then_some(vks),
        many => many.iter().all(|vk| chord.contains(vk)).then_some(vks),
    }
}

fn ptt_key_of(vk: u16) -> Option<(String, String)> {
    if let Some((name, _, label)) = PTT_KEYS.iter().find(|(_, v, _)| *v == vk) {
        return Some((name.to_string(), label.to_string()));
    }
    (VK_F1..VK_F1 + 24).contains(&vk).then(|| {
        let f = format!("F{}", vk - VK_F1 + 1);
        (f.clone(), f)
    })
}

/// The keys the picker offers on their own. Right Shift isn't one: Shift with the PTT key means
/// fix-last, so it could never start a dictation.
pub fn pickable_vks() -> Vec<u16> {
    let alone = |vk: &u16| !matches!(*vk, VK_RSHIFT | VK_LWIN | VK_RWIN);
    PTT_KEYS.iter().map(|(_, vk, _)| *vk).filter(alone).chain(VK_F1..VK_F1 + 24).collect()
}

/// The keys that can be held together as a chord: Ctrl, Alt and Win, either side.
pub fn chord_vks() -> Vec<u16> {
    vec![VK_RCONTROL, 0xA2, 0xA5, 0xA4, VK_LWIN, VK_RWIN]
}

/// `text` (a config.toml) with its `ptt_key` set to `name`. Only that line changes, and it keeps
/// its trailing comment; a file without the line gets it at the top.
pub fn set_ptt_key_line(text: &str, name: &str) -> String {
    let set = format!("ptt_key = {}", toml::Value::String(name.into()));
    let Some(span) = setting_span(text, "ptt_key") else { return format!("{set}\n{text}") };
    let start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
    format!("{}{set}{}", &text[..start], &text[span.end..])
}

/// Stores `name` as the PTT key in config.toml, leaving the rest of the file as it was written.
pub fn save_ptt_key(name: &str) -> Result<()> {
    let path = config_dir().join("config.toml");
    let text = if path.exists() { std::fs::read_to_string(&path).context("read config.toml")? } else { String::new() };
    let edited = set_ptt_key_line(&text, name);
    toml::from_str::<Config>(&edited).context("validate edited config.toml")?;
    write_with_backup(&path, &edited)
}

impl Config {
    pub fn load_or_create() -> Result<Config> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir).context("create config dir")?;
        let path = dir.join("config.toml");
        if path.exists() {
            let text = std::fs::read_to_string(&path).context("read config.toml")?;
            let mut c: Config = toml::from_str(&text).context("parse config.toml")?;
            c.upgrade_code_apps();
            Ok(c)
        } else {
            let c = Config::default();
            std::fs::write(&path, toml::to_string_pretty(&c)?).context("write config.toml")?;
            Ok(c)
        }
    }

    /// A first run of v0.5.48 wrote its `code_apps` into config.toml, before T3 Code was one.
    fn upgrade_code_apps(&mut self) {
        if self.code_apps.iter().eq(CODE_APPS.iter().filter(|a| **a != T3_CODE)) {
            self.code_apps = Config::default().code_apps;
        }
    }

    pub fn model_dir_path(&self) -> PathBuf {
        PathBuf::from(expand_env(&self.model_dir))
    }

    /// The live preview's streaming model, in a folder of its own beside the speech model so its
    /// download never shares an unpacking folder with a speech model's.
    pub fn preview_model_dir(&self) -> PathBuf {
        let models = self.model_dir_path().parent().map(Path::to_path_buf).unwrap_or_default();
        models.join("preview").join(crate::model_fetch::PREVIEW_DIR)
    }

    pub fn vad_model_path(&self) -> PathBuf {
        self.model_dir_path()
            .parent()
            .map(|p| p.join("silero_vad.onnx"))
            .unwrap_or_else(|| PathBuf::from("silero_vad.onnx"))
    }

    /// Virtual-key codes for the configured PTT key or chord; an unusable setting means the default key.
    pub fn ptt_vks(&self) -> Vec<u16> {
        ptt_vks_of(&self.ptt_key).unwrap_or_else(|| vec![DEFAULT_PTT_VK])
    }

    /// The PTT key as a person would name it ("Right Ctrl"), for on-screen instructions.
    pub fn ptt_key_label(&self) -> String {
        ptt_label_of(&self.ptt_vks()).unwrap_or_default()
    }

    /// How long the models may sit idle before they're unloaded; zero = never.
    pub fn idle_unload(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.idle_unload_minutes.saturating_mul(60))
    }

    /// Hands-free recordings run for at least one minute before the automatic stop.
    pub fn hands_free_max(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.hands_free_max_minutes.max(1).saturating_mul(60))
    }

    /// `threads` if set, else one per core up to 8. `threads = 8` counts as unset: releases
    /// up to 0.5.0 wrote it into every config.toml, and on fewer cores it's slower.
    pub fn recognition_threads(&self) -> i32 {
        match self.threads {
            Some(n) if n > 0 && n != OLD_DEFAULT_THREADS => n,
            _ => threads_for(std::thread::available_parallelism().ok().map(|n| n.get())),
        }
    }
}

/// The `threads` default every config.toml got before it followed the core count.
const OLD_DEFAULT_THREADS: i32 = 8;

/// One thread per core, up to 8; 4 if the count is unknown. The count includes a Mac's
/// efficiency cores: on an M5 (4 + 6) 4, 6 and 8 threads tie, and all 10 are about 20% slower.
fn threads_for(cores: Option<usize>) -> i32 {
    cores.map_or(4, |n| n.min(8) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The label each system shows for a key.
    fn label(windows: &'static str, mac: &'static str) -> &'static str {
        if cfg!(windows) { windows } else { mac }
    }

    fn backup_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn format_by_context_defaults() {
        let c = Config::default();
        assert!(c.format_by_context);
        assert_eq!(c.email_apps, vec!["OUTLOOK.EXE", "olk.exe", "thunderbird.exe", "com.apple.mail", "com.microsoft.Outlook", "org.mozilla.thunderbird"]);
        assert_eq!(c.email_titles, vec!["Gmail", "Outlook", "Proton Mail", "Yahoo Mail"]);
        assert!(c.spoken_lists);
        assert!(!c.keep_history, "nothing dictated is saved unless asked for");
    }

    #[test]
    fn settings_edits_respect_quoted_keys_and_brackets_in_comments() {
        let text = "email_apps = [\"old\"] # [legacy\nthreads = 4\n\"ptt_key\" = 'RAlt' # keep\n";
        let edited = set_email_apps_lines(text, &["new".into()]);
        assert!(edited.ends_with(" # [legacy\nthreads = 4\n\"ptt_key\" = 'RAlt' # keep\n"));
        let edited = set_ptt_key_line(&edited, "F13");
        let cfg: Config = toml::from_str(&edited).unwrap();
        assert_eq!(cfg.ptt_key, "F13");
        assert_eq!(cfg.threads, Some(4));
        assert_eq!(cfg.email_apps, ["new"]);
    }

    #[test]
    fn email_apps_is_replaced_over_its_lines_and_nothing_else_changes() {
        let apps = vec!["a.exe".to_string(), "com.b".to_string()];
        let text = "# mine\nptt_key = \"RAlt\"\nemail_apps = [\n    \"OUTLOOK.EXE\",\n    \"olk.exe\",\n]\nemail_titles = [\n    \"Gmail\",\n]\n";
        assert_eq!(
            set_email_apps_lines(text, &apps),
            "# mine\nptt_key = \"RAlt\"\nemail_apps = [\n    \"a.exe\",\n    \"com.b\",\n]\nemail_titles = [\n    \"Gmail\",\n]\n"
        );
        let one_line = "email_apps = [\"x\"]\nthreads = 8\n";
        assert_eq!(set_email_apps_lines(one_line, &apps), "email_apps = [\n    \"a.exe\",\n    \"com.b\",\n]\nthreads = 8\n");
        let written = set_email_apps_lines(&toml::to_string_pretty(&Config::default()).unwrap(), &apps);
        assert_eq!(toml::from_str::<Config>(&written).unwrap().email_apps, apps, "still parses");
    }

    #[test]
    fn t3_code_is_added_only_to_an_unchanged_list() {
        let mut c = Config::default();
        c.code_apps.retain(|a| a != T3_CODE);
        c.upgrade_code_apps();
        assert_eq!(c.code_apps, Config::default().code_apps);
        c.code_apps = vec!["mine".into()];
        c.upgrade_code_apps();
        assert_eq!(c.code_apps, ["mine"]);
    }

    #[test]
    fn only_the_windows_only_default_counts_as_old() {
        assert_eq!(WINDOWS_ONLY_EMAIL_APPS, &EMAIL_APPS[..3], "the old default is where the new one starts");
    }

    #[test]
    fn a_config_written_before_format_by_context_loads_with_its_defaults() {
        let c: Config = toml::from_str("ptt_key = \"F13\"\ndebug_log = true\n").unwrap();
        assert_eq!(c.ptt_key, "F13");
        assert!(c.format_by_context);
        assert_eq!(c.email_apps, Config::default().email_apps);
        assert_eq!(c.email_titles, Config::default().email_titles);
    }

    #[test]
    fn live_preview_and_bubbles_are_off_unless_asked_for() {
        let c: Config = toml::from_str("ptt_key = \"F13\"\n").unwrap();
        assert!(!c.live_preview);
        assert!(!c.message_bubbles);
        let on: Config = toml::from_str("live_preview = true\nmessage_bubbles = true\n").unwrap();
        assert!(on.live_preview);
        assert!(on.message_bubbles);
    }

    #[test]
    fn preview_model_sits_in_its_own_folder_beside_the_speech_model() {
        let c = Config { model_dir: "/m/models/parakeet".into(), ..Config::default() };
        assert_eq!(c.preview_model_dir(), Path::new("/m/models/preview").join(crate::model_fetch::PREVIEW_DIR));
    }

    #[test]
    fn write_with_backup_keeps_the_previous_version_and_no_tmp() {
        let p = backup_dir("backup").join("x.toml");
        write_with_backup(&p, "one").unwrap();
        assert!(!p.with_extension("toml.bak").exists(), "nothing to back up on the first write");
        write_with_backup(&p, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        assert_eq!(std::fs::read_to_string(p.with_extension("toml.bak")).unwrap(), "one");
        assert!(!p.with_extension("toml.tmp").exists());
    }

    #[test]
    fn write_if_unchanged_saves_on_a_matching_stamp_and_conflicts_after_an_outside_write() {
        let p = backup_dir("stamp").join("x.toml");
        assert!(matches!(write_if_unchanged(&p, None, "new").unwrap(), SaveOutcome::Saved(Some(_))), "a missing file saves");
        let stamp = file_stamp(&p);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "outside").unwrap();
        assert_eq!(write_if_unchanged(&p, stamp, "mine").unwrap(), SaveOutcome::Conflict);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "outside");
    }

    #[test]
    fn defaults_match_spec() {
        let c = Config::default();
        assert_eq!(c.ptt_key, if cfg!(windows) { "RControl" } else { "RAlt" });
        assert_eq!(c.idle_unload_minutes, 15);
        assert_eq!(c.threads, None);
        assert!((1..=8).contains(&c.recognition_threads()));
        assert_eq!(c.min_silence_ms, 500);
        assert!(c.spoken_commands);
        assert!(c.drop_stutters);
        assert!(c.self_corrections);
        assert_eq!(c.symbols.get("dot").map(String::as_str), Some("."));
        assert_eq!(c.symbols.get("at sign").map(String::as_str), Some("@"));
        assert_eq!(c.fillers, vec!["um", "uh", "er", "hmm", "mm"]);
        assert_eq!(c.hands_free_max_minutes, 5);
        assert!(!c.debug_log);
    }

    #[test]
    fn expands_env_vars() {
        std::env::set_var("MURMUR_TEST_X", "abc");
        assert_eq!(expand_env("%MURMUR_TEST_X%\\y"), "abc\\y");
        assert_eq!(expand_env("plain"), "plain");
    }

    #[test]
    fn ptt_key_names_map_to_vk() {
        let mut c = Config::default();
        assert_eq!(c.ptt_vks(), [DEFAULT_PTT_VK]);
        c.ptt_key = "RControl".into();
        assert_eq!(c.ptt_vks(), [0xA3]);
        c.ptt_key = "F13".into();
        assert_eq!(c.ptt_vks(), [0x7C]);
        c.ptt_key = "CapsLock".into();
        assert_eq!(c.ptt_vks(), [0x14]);
    }

    #[test]
    fn ptt_key_labels_read_like_the_keyboard() {
        let mut c = Config::default();
        assert_eq!(c.ptt_key_label(), label("Right Ctrl", "Right Option"));
        c.ptt_key = "lalt".into();
        assert_eq!(c.ptt_key_label(), label("Left Alt", "Left Option"));
        c.ptt_key = "F13".into();
        assert_eq!(c.ptt_key_label(), "F13");
        c.ptt_key = "CapsLock".into();
        assert_eq!(c.ptt_key_label(), "Caps Lock");
        // an unknown name falls back to the default key, the same key ptt_vk falls back to
        c.ptt_key = "nonsense".into();
        assert_eq!(c.ptt_key_label(), label("Right Ctrl", "Right Option"));
    }

    #[test]
    fn key_names_vks_and_labels_agree() {
        for (name, vk, label) in [
            ("RControl", 0xA3, label("Right Ctrl", "Right Control")),
            ("LAlt", 0xA4, label("Left Alt", "Left Option")),
            ("Pause", 0x13, "Pause"),
            ("F1", 0x70, "F1"),
            ("F13", 0x7C, "F13"),
            ("F24", 0x87, "F24"),
        ] {
            assert_eq!(ptt_vk_of(name), Some(vk), "{name}");
            assert_eq!(ptt_name_of(&[vk]).as_deref(), Some(name));
            assert_eq!(ptt_label_of(&[vk]).as_deref(), Some(label));
        }
        assert_eq!(ptt_vk_of("rctrl"), Some(0xA3));
        assert_eq!(ptt_vk_of("LMENU"), Some(0xA4));
        assert_eq!(ptt_vk_of("ROption"), Some(0xA5));
        assert_eq!(ptt_vk_of("rcmd"), Some(0x5C));
        for unknown in ["nonsense", "f", "F0", "F25", ""] {
            assert_eq!(ptt_vk_of(unknown), None, "{unknown}");
        }
        assert_eq!(ptt_name_of(&[0x41]), None);
        assert_eq!(ptt_name_of(&[]), None);
    }

    #[test]
    fn right_shift_parses_but_cannot_be_picked() {
        assert_eq!(ptt_vk_of("RShift"), Some(0xA1));
        let vks = pickable_vks();
        assert!(!vks.contains(&0xA1));
        assert_eq!(vks.len(), 7 + 24);
        for vk in vks {
            let name = ptt_name_of(&[vk]).expect("a pickable key has a config name");
            assert_eq!(ptt_vk_of(&name), Some(vk));
        }
    }

    #[test]
    fn modifiers_combine_into_a_chord() {
        assert_eq!(ptt_vks_of("LControl+LAlt"), Some(vec![0xA2, 0xA4]));
        assert_eq!(ptt_vks_of("lwin + lctrl"), Some(vec![0xA2, 0x5B]), "any case, spaces, in the stored order");
        assert_eq!(ptt_vks_of("LControl+LControl"), Some(vec![0xA2]));
        assert_eq!(ptt_name_of(&[0x5B, 0xA2]).as_deref(), Some("LControl+LWin"));
        assert_eq!(ptt_label_of(&[0x5B, 0xA2]).as_deref(), Some(label("Left Ctrl + Left Win", "Left Control + Left Command")));
        assert_eq!(
            ptt_label_of(&[0xA5, 0xA3, 0x5C]).as_deref(),
            Some(label("Right Ctrl + Right Alt + Right Win", "Right Control + Right Option + Right Command"))
        );
    }

    #[test]
    fn only_ctrl_alt_and_win_combine_and_win_is_never_alone() {
        for bad in ["LWin", "RWin", "F13+LControl", "CapsLock+LAlt", "RShift+LControl", "LControl+", "+", "LControl+nonsense"] {
            assert_eq!(ptt_vks_of(bad), None, "{bad}");
        }
        assert_eq!(ptt_name_of(&[0x5B]), None);
        assert_eq!(ptt_name_of(&[0x7C, 0xA2]), None);
        assert!(!pickable_vks().contains(&0x5B));
        assert_eq!(chord_vks(), [0xA3, 0xA2, 0xA5, 0xA4, 0x5B, 0x5C]);
    }

    #[test]
    fn a_chord_in_config_is_used_and_a_bad_one_falls_back_to_the_default() {
        let mut c = Config { ptt_key: "LControl+LAlt".into(), ..Default::default() };
        assert_eq!(c.ptt_vks(), [0xA2, 0xA4]);
        assert_eq!(c.ptt_key_label(), label("Left Ctrl + Left Alt", "Left Control + Left Option"));
        c.ptt_key = "LWin".into();
        assert_eq!(c.ptt_vks(), [DEFAULT_PTT_VK]);
        assert_eq!(c.ptt_key_label(), label("Right Ctrl", "Right Option"));
        let text = set_ptt_key_line("ptt_key = \"RControl\"
", "LControl+LWin");
        assert_eq!(toml::from_str::<Config>(&text).unwrap().ptt_vks(), [0xA2, 0x5B]);
    }

    #[test]
    fn setting_the_key_changes_only_its_line() {
        let before = "# my notes\r\nptt_key = \"RControl\"  # the talk key\r\nthreads = 4\r\n# ptt_key = \"F13\"\r\n";
        let after = "# my notes\r\nptt_key = \"F13\"  # the talk key\r\nthreads = 4\r\n# ptt_key = \"F13\"\r\n";
        assert_eq!(set_ptt_key_line(before, "F13"), after);
        assert_eq!(set_ptt_key_line("ptt_key='CapsLock'", "LAlt"), "ptt_key = \"LAlt\"");
    }

    #[test]
    fn setting_the_key_adds_a_missing_line_at_the_top() {
        assert_eq!(set_ptt_key_line("threads = 4\n", "F13"), "ptt_key = \"F13\"\nthreads = 4\n");
        assert_eq!(set_ptt_key_line("", "F13"), "ptt_key = \"F13\"\n");
        // another key that merely starts the same is not the setting
        assert_eq!(set_ptt_key_line("ptt_key_old = 1\n", "F13"), "ptt_key = \"F13\"\nptt_key_old = 1\n");
    }

    #[test]
    fn the_rewritten_file_still_parses_to_the_new_key() {
        let text = set_ptt_key_line(&toml::to_string_pretty(&Config::default()).unwrap(), "CapsLock");
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.ptt_key, "CapsLock");
        assert_eq!(back.threads, None);
    }

    #[test]
    fn threads_follow_the_core_count_up_to_8() {
        assert_eq!(threads_for(Some(1)), 1);
        assert_eq!(threads_for(Some(4)), 4);
        assert_eq!(threads_for(Some(8)), 8);
        assert_eq!(threads_for(Some(16)), 8);
        assert_eq!(threads_for(None), 4);
    }

    #[test]
    fn a_new_config_toml_leaves_threads_out() {
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        assert!(!text.contains("threads"), "{text}");
        assert_eq!(toml::from_str::<Config>(&text).unwrap().threads, None);
    }

    #[test]
    fn a_set_thread_count_wins_except_the_old_default() {
        let auto = Config::default().recognition_threads();
        for (text, want) in [("threads = 2\n", 2), ("threads = 12\n", 12), ("threads = 8\n", auto), ("threads = 0\n", auto), ("", auto)] {
            assert_eq!(toml::from_str::<Config>(text).unwrap().recognition_threads(), want, "{text:?}");
        }
    }

    const OLD: &str = "%LOCALAPPDATA%\\Murmur\\models\\old-model";

    fn cfg_with(dir: &str) -> Config {
        Config { model_dir: dir.into(), ..Config::default() }
    }

    #[test]
    fn a_custom_or_current_model_dir_is_left_alone() {
        for dir in ["D:\\models\\mine", &Config::default().model_dir] {
            let mut c = cfg_with(dir);
            assert_eq!(resolve_with(&mut c, &[OLD], |_| true), ModelState::Current);
            assert_eq!(c.model_dir, dir);
        }
    }

    #[test]
    fn an_old_default_switches_once_the_new_model_is_installed() {
        let current = Config::default().model_dir_path();
        let mut c = cfg_with(OLD);
        let state = resolve_with(&mut c, &[OLD], |p| p == current.as_path());
        assert_eq!(state, ModelState::Switched { old: PathBuf::from(expand_env(OLD)) });
        assert_eq!(c.model_dir, Config::default().model_dir);
    }

    #[test]
    fn an_old_default_is_offered_the_new_model() {
        let old = PathBuf::from(expand_env(OLD));
        let mut c = cfg_with(OLD);
        assert_eq!(resolve_with(&mut c, &[OLD], |p| p == old.as_path()), ModelState::UpgradeAvailable);
        assert_eq!(c.model_dir, OLD);
    }

    #[test]
    fn an_old_default_that_is_gone_gets_the_new_default() {
        let mut c = cfg_with(OLD);
        assert_eq!(resolve_with(&mut c, &[OLD], |_| false), ModelState::Current);
        assert_eq!(c.model_dir, Config::default().model_dir);
    }

    #[test]
    fn no_previous_defaults_ship_yet() {
        assert!(PREVIOUS_DEFAULTS.is_empty());
    }

    #[test]
    fn round_trips_through_toml() {
        let c = Config::default();
        let s = toml::to_string(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(back.ptt_key, c.ptt_key);
        assert_eq!(back.model_dir, c.model_dir);
        assert_eq!(back.symbols, c.symbols);
    }
}
