//! Recent dictations. In memory only, unless `keep_history` is on: then they're also in
//! history.jsonl, one JSON object per line, so they survive a restart and `mcp` can read them.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Dictations kept in memory, and in the file.
const RECENT: usize = 25;
const SAVED: usize = 5_000;
/// How many lines over that the file may grow before it's cut back.
const SLACK: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectMethod {
    Paste,
    Typed,
}

#[derive(Debug, Clone)]
pub struct InjectRecord {
    pub hwnd: isize,
    pub at: Instant,
    pub method: InjectMethod,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub raw: String,
    pub cleaned: String,
    pub inject: Option<InjectRecord>,
    /// When the dictation finished, whether or not the paste worked.
    pub at: SystemTime,
}

/// One line of history.jsonl.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Seconds since 1970.
    pub t: u64,
    pub text: String,
    /// What the recognizer wrote, before cleanup.
    pub heard: String,
}

impl From<&Entry> for Saved {
    fn from(e: &Entry) -> Saved {
        Saved { t: e.at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()), text: e.cleaned.clone(), heard: e.raw.clone() }
    }
}

impl From<Saved> for Entry {
    fn from(s: Saved) -> Entry {
        Entry { raw: s.heard, cleaned: s.text, inject: None, at: UNIX_EPOCH.checked_add(Duration::from_secs(s.t)).unwrap_or(UNIX_EPOCH) }
    }
}

pub fn path() -> PathBuf {
    crate::config::config_dir().join("history.jsonl")
}

/// The saved dictations, oldest first; none when there's no file. A line that won't parse is
/// skipped: Murmur may be halfway through writing the last one.
pub fn load(p: &Path) -> std::io::Result<Vec<Saved>> {
    match std::fs::read(p) {
        Ok(b) => Ok(String::from_utf8_lossy(&b).lines().filter_map(|l| serde_json::from_str(l).ok()).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Opens `p` for writing, readable by its owner only.
fn private(options: &mut std::fs::OpenOptions, p: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    let f = options.create(true).open(p)?;
    // the mode above is only for a new file
    #[cfg(unix)]
    f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(f)
}

/// The file a rewrite goes through.
fn tmp(p: &Path) -> PathBuf {
    p.with_extension("jsonl.tmp")
}

fn delete(p: &Path) -> std::io::Result<()> {
    std::fs::remove_file(p).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

fn write_lines<'a>(f: std::fs::File, entries: impl Iterator<Item = &'a Entry>) -> std::io::Result<std::fs::File> {
    let mut text = String::new();
    for e in entries {
        text.push_str(&serde_json::to_string(&Saved::from(e))?);
        text.push('\n');
    }
    let mut f = f;
    f.write_all(text.as_bytes())?;
    Ok(f)
}

pub struct History {
    cap: usize,
    items: VecDeque<Entry>,
    /// history.jsonl, while it's kept.
    file: Option<PathBuf>,
    /// Lines added to it since it was last written whole.
    added: usize,
}

impl History {
    pub fn new(cap: usize) -> Self {
        History { cap, items: VecDeque::new(), file: None, added: 0 }
    }

    /// In memory only until `keep` says otherwise.
    pub fn recent() -> Self {
        Self::new(RECENT)
    }

    /// Starts keeping History in `file`, with whatever it already holds.
    pub fn keep(&mut self, file: PathBuf) -> std::io::Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        let had_in_memory = !self.items.is_empty();
        let (saved, clean_on_disk) = match std::fs::read(&file) {
            Ok(b) => {
                let text = String::from_utf8_lossy(&b);
                let mut rows = Vec::new();
                let mut bad = false;
                for line in text.lines() {
                    match serde_json::from_str::<Saved>(line) {
                        Ok(s) => rows.push(s),
                        Err(_) => bad = true,
                    }
                }
                let clean = !bad && rows.len() <= SAVED;
                (rows, clean)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), false),
            Err(e) => return Err(e),
        };
        for s in saved.into_iter().rev() {
            self.items.push_front(s.into());
        }
        self.cap = SAVED;
        self.trim();
        self.file = Some(file);
        if !had_in_memory && clean_on_disk {
            #[cfg(unix)]
            if let Some(p) = &self.file {
                std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
            }
            return Ok(());
        }
        if let Err(e) = self.rewrite() {
            self.added = SLACK;
            return Err(e);
        }
        Ok(())
    }

    /// Stops keeping it, and deletes `file`: turned off, nothing dictated stays on disk. Nothing
    /// more is written even when the delete fails. What was saved goes from memory too, or turning
    /// it on again would save it again.
    pub fn forget(&mut self, file: &Path) -> std::io::Result<()> {
        if self.file.take().is_some() {
            self.items.clear();
        }
        self.cap = RECENT;
        let both = [delete(&tmp(file)), delete(file)];
        both.into_iter().collect()
    }

    fn trim(&mut self) {
        let over = self.items.len().saturating_sub(self.cap);
        self.items.drain(..over);
    }

    /// Writes the whole file again, through a temporary one.
    fn rewrite(&mut self) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let tmp = tmp(file);
        let f = private(std::fs::OpenOptions::new().write(true).truncate(true), &tmp)?;
        // on the disk before it replaces the good one
        write_lines(f, self.items.iter())?.sync_all()?;
        std::fs::rename(&tmp, file)?;
        self.added = 0;
        Ok(())
    }

    /// After a change to what's already saved.
    fn save(&mut self) {
        // never the text: the log is shared in bug reports
        if let Err(e) = self.rewrite() {
            log::warn!("history: {e}");
            // the file isn't right until a whole write works, so the next dictation tries again
            self.added = SLACK;
        }
    }

    pub fn push(&mut self, e: Entry) {
        if self.cap == 0 {
            return;
        }
        self.items.push_back(e);
        self.trim();
        if let Some(file) = &self.file {
            let mut opts = std::fs::OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            let added = opts.open(file).and_then(|f| write_lines(f, self.items.back().into_iter()));
            self.added += 1;
            // a failed write can leave half a line for the next one to run into, and the file is
            // only cut back to the cap when it's written whole
            if let Err(e) = &added {
                log::warn!("history: {e}");
            }
            if added.is_err() || self.added > SLACK {
                self.save();
            }
        }
    }
    pub fn newest_first(&self) -> impl Iterator<Item = &Entry> {
        self.items.iter().rev()
    }
    pub fn last(&self) -> Option<&Entry> {
        self.items.back()
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }
    /// The modal history window lists entries newest first. Never let deletion
    /// expose an older paste as the next automatic undo target.
    pub fn remove_rows(&mut self, rows: &[usize]) {
        if rows.is_empty() {
            return;
        }
        let rows: std::collections::HashSet<usize> = rows.iter().copied().collect();
        let mut index = self.items.len();
        self.items.retain(|_| { index -= 1; !rows.contains(&index) });
        if rows.contains(&0) {
            if let Some(last) = self.items.back_mut() { last.inject = None; }
        }
        self.save();
    }

    pub fn pop_last(&mut self) -> Option<Entry> {
        let last = self.items.pop_back();
        self.save();
        last
    }
    pub fn set_last_injection(&mut self, record: Option<InjectRecord>) {
        if let Some(last) = self.items.back_mut() { last.inject = record; }
    }
    pub fn replace_last_cleaned(&mut self, text: String) {
        if let Some(e) = self.items.back_mut() {
            e.cleaned = text;
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> Entry {
        Entry { raw: s.into(), cleaned: s.into(), inject: None, at: SystemTime::now() }
    }

    #[test]
    fn zero_capacity_keeps_nothing() {
        let mut history = History::new(0);
        history.push(e("one"));
        history.push(e("two"));
        assert!(history.last().is_none());
    }

    #[test]
    fn delete_by_display_order() {
        let mut h = History::new(4);
        for text in ["a", "b", "c"] {
            h.push(e(text));
            h.set_last_injection(Some(InjectRecord { hwnd: 1, at: Instant::now(), method: InjectMethod::Paste }));
        }
        h.remove_rows(&[0, 2]);
        assert!(h.last().unwrap().inject.is_none());
        assert_eq!(h.last().unwrap().cleaned, "b");
        h.remove_rows(&[0]);
        assert!(h.last().is_none());
    }

    #[test]
    fn keeps_last_n() {
        let mut h = History::new(2);
        h.push(e("a"));
        h.push(e("b"));
        h.push(e("c"));
        assert_eq!(h.len(), 2);
        assert_eq!(h.last().unwrap().cleaned, "c");
    }

    #[test]
    fn newest_first_order() {
        let mut h = History::new(3);
        for s in ["a", "b", "c", "d"] {
            h.push(e(s));
        }
        assert_eq!(h.newest_first().map(|e| e.cleaned.as_str()).collect::<Vec<_>>(), ["d", "c", "b"]);
    }

    #[test]
    fn empty_last_is_none() {
        assert!(History::new(3).last().is_none());
    }

    #[test]
    fn replace_last() {
        let mut h = History::new(3);
        h.push(e("a"));
        h.replace_last_cleaned("A".into());
        assert_eq!(h.last().unwrap().cleaned, "A");
    }

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("history.jsonl")
    }

    fn texts(p: &Path) -> Vec<String> {
        load(p).unwrap().into_iter().map(|s| s.text).collect()
    }

    #[test]
    fn kept_history_is_there_after_a_restart() {
        let p = file("restart");
        let mut h = History::recent();
        h.push(e("before it was turned on"));
        h.keep(p.clone()).unwrap();
        h.push(e("two\nlines"));
        h.push(e("wrong"));
        h.replace_last_cleaned("right".into());
        h.push(e("scratched"));
        h.pop_last();
        assert_eq!(texts(&p), ["before it was turned on", "two\nlines", "right"]);
        let mut again = History::recent();
        again.keep(p.clone()).unwrap();
        assert_eq!(again.last().unwrap().cleaned, "right");
        assert_eq!(again.last().unwrap().raw, "wrong");
        assert!(again.last().unwrap().inject.is_none(), "nothing from an earlier run can be undone");
        again.remove_rows(&[1]);
        assert_eq!(texts(&p), ["before it was turned on", "right"]);
        std::fs::write(tmp(&p), "left by a crash").unwrap();
        again.forget(&p).unwrap();
        assert!(!tmp(&p).exists());
        assert!(!p.exists());
        again.push(e("after"));
        assert!(!p.exists(), "off means nothing is written");
    }

    #[test]
    fn a_line_cut_short_is_skipped_and_the_file_is_capped() {
        let p = file("cap");
        let line = |i: usize| format!("{{\"t\":{i},\"text\":\"{i}\",\"heard\":\"\"}}\n");
        std::fs::write(&p, (0..SAVED + 3).map(line).collect::<String>() + "{\"t\":9,\"te").unwrap();
        let mut h = History::recent();
        h.keep(p.clone()).unwrap();
        assert_eq!(h.len(), SAVED);
        assert_eq!(texts(&p).first().unwrap(), "3");
    }

    #[test]
    fn the_file_is_cut_back_while_running() {
        let p = file("slack");
        let mut h = History::new(3);
        h.file = Some(p.clone());
        for i in 0..=SLACK {
            h.push(e(&i.to_string()));
        }
        assert_eq!(texts(&p).len(), 3);
    }

    #[test]
    fn what_was_deleted_stays_deleted_when_it_is_turned_on_again() {
        let p = file("again");
        let mut h = History::recent();
        h.keep(p.clone()).unwrap();
        h.push(e("private"));
        h.forget(&p).unwrap();
        h.push(e("while off"));
        // off already: what's only in memory was never saved, so there's nothing to delete
        h.forget(&p).unwrap();
        h.keep(p.clone()).unwrap();
        assert_eq!(texts(&p), ["while off"]);
    }

    #[test]
    fn a_failed_write_is_made_good_by_the_next_one() {
        let p = file("dirty");
        let mut h = History::recent();
        h.keep(p.clone()).unwrap();
        h.push(e("one"));
        // the append and the rewrite both fail
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        h.push(e("two"));
        std::fs::remove_dir(&p).unwrap();
        std::fs::write(&p, "{\"t\":1,\"text\":\"ha").unwrap();
        h.push(e("three"));
        assert_eq!(texts(&p), ["one", "two", "three"]);
    }

    #[test]
    fn off_stops_writing_even_when_the_file_cannot_be_deleted() {
        let p = file("stuck");
        let mut h = History::recent();
        h.keep(p.clone()).unwrap();
        // a folder in its place: remove_file fails
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(h.forget(&p).is_err());
        std::fs::remove_dir(&p).unwrap();
        h.push(e("after"));
        assert!(!p.exists());
        // and a file that was never opened this run is still deleted
        std::fs::write(&p, "{}").unwrap();
        History::recent().forget(&p).unwrap();
        assert!(!p.exists());
    }

    #[cfg(unix)]
    #[test]
    fn only_its_owner_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let p = file("mode");
        std::fs::write(&p, "").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut h = History::recent();
        h.keep(p.clone()).unwrap();
        h.push(e("a"));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn memory_only_writes_nothing() {
        let mut h = History::recent();
        for i in 0..30 {
            h.push(e(&i.to_string()));
        }
        assert_eq!(h.len(), RECENT);
        assert!(h.file.is_none());
    }
}
