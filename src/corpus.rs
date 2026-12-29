//! A record of real dictations, kept only when `keep_corpus` is on: what the speech model heard,
//! what was pasted, and what you corrected it to with fix-last. Replaying it through the cleanup
//! rules (tests/corpus_replay.rs) measures how often the pasted text was wrong and whether a change
//! fixes your actual mistakes. One JSON object per line in corpus.jsonl; nothing leaves the machine.

use crate::config::config_dir;
use crate::context::Profile;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Seconds since 1970.
    pub t: u64,
    pub raw: String,
    pub cleaned: String,
    /// `Profile::name`; absent on a fix, which takes the dictation's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// What fix-last corrected `cleaned` to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
}

pub fn path() -> PathBuf {
    config_dir().join("corpus.jsonl")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn append(p: &Path, item: &Item) {
    let write = || -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut f = opts.open(p)?;
        #[cfg(unix)]
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        writeln!(f, "{}", serde_json::to_string(item)?)
    };
    // never the text: the log is shared in bug reports
    if let Err(e) = write() {
        log::warn!("corpus: {e}");
    }
}

/// One dictation, as heard and as pasted.
pub fn dictated(raw: &str, cleaned: &str, profile: Profile) {
    append(&path(), &Item { t: now(), raw: raw.into(), cleaned: cleaned.into(), profile: Some(profile.name().into()), fixed: None });
}

/// A fix-last correction of the dictation heard as `raw`.
pub fn fixed(raw: &str, cleaned: &str, edited: &str) {
    append(&path(), &Item { t: now(), raw: raw.into(), cleaned: cleaned.into(), profile: None, fixed: Some(edited.into()) });
}

/// Every dictation in the file, each with its last fix and its profile. A line that won't parse is
/// skipped.
pub fn load(p: &Path) -> std::io::Result<Vec<Item>> {
    let mut items: Vec<Item> = Vec::new();
    for line in std::fs::read_to_string(p)?.lines() {
        let Ok(item) = serde_json::from_str::<Item>(line) else { continue };
        match item.fixed {
            // a fix belongs to the latest dictation heard the same way
            Some(f) => {
                if let Some(d) = items.iter_mut().rev().find(|d| d.raw == item.raw) {
                    d.fixed = Some(f);
                }
            }
            None => items.push(item),
        }
    }
    Ok(items)
}

pub fn profile(item: &Item) -> Profile {
    item.profile.as_deref().map_or(Profile::Plain, Profile::from_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fix_joins_the_latest_dictation_heard_the_same_way() {
        let dir = std::env::temp_dir().join(format!("murmur-corpus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("corpus.jsonl");
        let _ = std::fs::remove_file(&p);
        let d = |raw: &str, profile: Profile| Item { t: 1, raw: raw.into(), cleaned: raw.into(), profile: Some(profile.name().into()), fixed: None };
        append(&p, &d("every 1", Profile::Plain));
        append(&p, &d("hello", Profile::Plain));
        append(&p, &d("every 1", Profile::Email));
        std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"not json\n").unwrap();
        append(&p, &Item { t: 2, raw: "every 1".into(), cleaned: "every 1".into(), profile: None, fixed: Some("everyone".into()) });
        let items = load(&p).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].fixed, None);
        assert_eq!(items[2].fixed.as_deref(), Some("everyone"));
        assert_eq!(profile(&items[2]), Profile::Email);
        assert_eq!(profile(&items[1]), Profile::Plain);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
