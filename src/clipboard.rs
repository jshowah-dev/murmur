//! Clipboard save/swap/restore guard for pasting dictated text without clobbering the user's
//! clipboard.
//!
//! The restore waits long enough for a slow app to read the clipboard (since macOS 27.2 some read
//! it well over 150 ms after the keystroke, and an Electron app busy building its accessibility
//! tree for the caret lookup takes longer still), and is skipped if anything else wrote to the
//! clipboard in the meantime.
//!
//! Safety invariants (also proved in `golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla`):
//! - `put()` records `original` in `pending` atomically while holding the mutex, so a concurrent
//!   paste or `finish()` during the paste keystroke window can never overwrite `original` with a
//!   previous dictation's text or skip restoring it.
//! - Dropping a `Swapped` guard without calling `restore_later` or `keep_on_clipboard` restores
//!   the original clipboard immediately (panic/error safety).
//! - An originally empty clipboard is cleared on restore rather than leaving dictated text behind.

use anyhow::Result;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How long after the paste keystroke the old clipboard goes back. 600 ms was too short for
/// the Claude app right after Murmur started.
pub const RESTORE_AFTER: Duration = Duration::from_secs(2);

/// Whether the foreground window handle still matches the target captured at release.
pub fn target_matches(expected: isize, current: isize) -> bool {
    expected != 0 && current == expected
}

/// The system clipboard, as much of it as a paste needs.
pub trait Board: Sync + 'static {
    /// Everything on the clipboard, in every format, so an image or copied files come back too.
    type Saved: Send + 'static;
    /// `Ok(None)` for an empty clipboard; an error when it couldn't be read, so a paste doesn't
    /// go on to overwrite what it couldn't save.
    fn save(&self) -> Result<Option<Self::Saved>>;
    fn put_back(&self, saved: &Self::Saved) -> Result<()>;
    /// Clears the clipboard when it was empty before the paste.
    fn clear(&self) -> Result<()>;
    fn write(&self, text: &str) -> Result<()>;
    /// Goes up on every write to the clipboard, by any app.
    fn count(&self) -> i64;
}

struct Pending<S> {
    id: u64,
    original: Option<S>,
    count: i64,
    /// `None` while the paste keystroke is still in flight; `Some(at)` once `restore_later` arms
    /// the restore timer.
    due: Option<Instant>,
}

/// RAII guard for a clipboard swap. Calling `restore_later` hands restoration to a background
/// timer; calling `keep_on_clipboard` explicitly leaves the dictated text on the clipboard (e.g.
/// when macOS Accessibility is denied); dropping it otherwise restores the original immediately.
pub struct Swapped<'a, B: Board> {
    restorer: &'a Restorer<B>,
    id: u64,
    resolved: bool,
}

impl<B: Board> Swapped<'_, B> {
    /// Intentionally leave the pasted text on the clipboard and drop the saved original.
    pub fn keep_on_clipboard(mut self) {
        self.resolved = true;
        let mut pending = self.restorer.pending.lock().unwrap_or_else(|e| e.into_inner());
        let _ = pending.take_if(|p| p.id == self.id);
    }
}

impl<B: Board> Drop for Swapped<'_, B> {
    fn drop(&mut self) {
        if !self.resolved {
            self.restorer.restore_now(self.id);
        }
    }
}

pub struct Restorer<B: Board> {
    board: B,
    delay: Duration,
    // Held across clipboard save/write/restore transitions so concurrent pastes, timer restores,
    // and shutdown `finish()` cannot interleave or clobber `original`.
    pending: Mutex<Option<Pending<B::Saved>>>,
    next_id: AtomicU64,
}

impl<B: Board> Restorer<B> {
    pub const fn new(board: B, delay: Duration) -> Self {
        Restorer { board, delay, pending: Mutex::new(None), next_id: AtomicU64::new(0) }
    }

    /// Reference to the underlying board (useful for tests and diagnostics).
    pub fn board(&self) -> &B {
        &self.board
    }

    /// Puts `text` on the clipboard. When a restore is still pending (either in flight or waiting
    /// on its timer) and nothing else has written to the clipboard since, its original is kept
    /// rather than saving the previous dictation's text.
    pub fn put(&self, text: &str) -> Result<Swapped<'_, B>> {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let prior = pending.take();
        let reuse = prior.as_ref().is_some_and(|p| self.board.count() == p.count);
        let original = if reuse {
            None // carried inside `prior` until `write` succeeds
        } else {
            self.board.save()?
        };
        let before_write = self.board.count();
        if let Err(e) = self.board.write(text) {
            if reuse {
                if let Some(p) = prior {
                    if self.board.count() == p.count {
                        // Clipboard was untouched; keep the earlier paste's restore pending.
                        *pending = Some(p);
                    } else {
                        match &p.original {
                            Some(o) => {
                                let _ = self.board.put_back(o);
                            }
                            None => {
                                let _ = self.board.clear();
                            }
                        }
                    }
                }
            } else if self.board.count() != before_write {
                match &original {
                    Some(o) => {
                        let _ = self.board.put_back(o);
                    }
                    None => {
                        let _ = self.board.clear();
                    }
                }
            }
            return Err(e);
        }
        let original = if reuse { prior.and_then(|p| p.original) } else { original };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        *pending = Some(Pending { id, original, count: self.board.count(), due: None });
        Ok(Swapped { restorer: self, id, resolved: false })
    }

    /// Arms delayed restoration of the original clipboard, unless the clipboard changed since
    /// `put` or another paste superseded this one.
    pub fn restore_later(&'static self, mut s: Swapped<'static, B>) {
        s.resolved = true;
        let id = s.id;
        let armed = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = pending.as_mut().filter(|p| p.id == id) {
                p.due = Some(Instant::now() + self.delay);
                true
            } else {
                false
            }
        };
        if armed {
            std::thread::spawn(move || {
                sleep(self.delay);
                self.restore_now(id);
            });
        }
    }

    /// Puts a waiting (or in-flight) original back once its delay is up, so quitting doesn't leave
    /// the last dictation on the clipboard in place of what you'd copied.
    pub fn finish(&self) {
        let waiting = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|p| (p.id, p.due.unwrap_or_else(|| Instant::now() + self.delay)));
        if let Some((id, due)) = waiting {
            sleep(due.saturating_duration_since(Instant::now()));
            self.restore_now(id);
        }
    }

    /// Whether a restore is currently pending (in flight or waiting on its timer).
    pub fn has_pending(&self) -> bool {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    fn restore_now(&self, id: u64) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = pending.take_if(|p| p.id == id) else { return };
        if self.board.count() != p.count {
            log::info!("clipboard changed since the paste, so it's left as it is");
            return;
        }
        let result = match p.original {
            Some(o) => self.board.put_back(&o),
            None => self.board.clear(),
        };
        if let Err(e) = result {
            log::warn!("couldn't put the clipboard back: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clipboard holding one item, in any number of formats.
    #[derive(Default)]
    struct Fake(Mutex<(Vec<(String, String)>, i64)>);

    impl Fake {
        fn read(&self) -> Option<String> {
            self.0.lock().unwrap().0.iter().find(|(f, _)| f == "text").map(|(_, v)| v.clone())
        }
        fn set(&self, item: Vec<(String, String)>) {
            let mut b = self.0.lock().unwrap();
            *b = (item, b.1 + 1);
        }
    }

    impl Board for Fake {
        type Saved = Vec<(String, String)>;
        fn save(&self) -> Result<Option<Self::Saved>> {
            let b = self.0.lock().unwrap();
            Ok((!b.0.is_empty()).then(|| b.0.clone()))
        }
        fn put_back(&self, saved: &Self::Saved) -> Result<()> {
            self.set(saved.clone());
            Ok(())
        }
        fn clear(&self) -> Result<()> {
            self.set(Vec::new());
            Ok(())
        }
        fn write(&self, text: &str) -> Result<()> {
            self.set(vec![("text".into(), text.into())]);
            Ok(())
        }
        fn count(&self) -> i64 {
            self.0.lock().unwrap().1
        }
    }

    fn restorer(on_board: &str) -> &'static Restorer<Fake> {
        let r = Box::leak(Box::new(Restorer::new(Fake::default(), Duration::from_millis(50))));
        r.board.write(on_board).unwrap();
        r
    }

    fn wait() {
        sleep(Duration::from_millis(300));
    }

    #[test]
    fn the_original_comes_back_only_after_the_delay() {
        let r = restorer("old");
        let s = r.put("dictated").unwrap();
        r.restore_later(s);
        assert_eq!(r.board.read().as_deref(), Some("dictated"));
        wait();
        assert_eq!(r.board.read().as_deref(), Some("old"));
    }

    #[test]
    fn a_copy_made_during_the_wait_is_kept() {
        let r = restorer("old");
        let s = r.put("dictated").unwrap();
        r.restore_later(s);
        r.board.write("copied").unwrap();
        wait();
        assert_eq!(r.board.read().as_deref(), Some("copied"));
    }

    #[test]
    fn back_to_back_pastes_restore_the_first_original() {
        let r = restorer("old");
        let s = r.put("one").unwrap();
        r.restore_later(s);
        let s = r.put("two").unwrap();
        r.restore_later(s);
        assert_eq!(r.board.read().as_deref(), Some("two"));
        wait();
        assert_eq!(r.board.read().as_deref(), Some("old"));
    }

    #[test]
    fn overlapping_in_flight_pastes_still_restore_the_real_original() {
        let r = restorer("old");
        let s1 = r.put("one").unwrap();
        // Second paste arrives while the first is still inside its pre-Cmd+V sleep window.
        let s2 = r.put("two").unwrap();
        r.restore_later(s1);
        r.restore_later(s2);
        assert_eq!(r.board.read().as_deref(), Some("two"));
        wait();
        assert_eq!(r.board.read().as_deref(), Some("old"));
    }

    #[test]
    fn dropping_swapped_early_restores_original_immediately() {
        let r = restorer("old");
        {
            let _s = r.put("dictated").unwrap();
            assert_eq!(r.board.read().as_deref(), Some("dictated"));
        }
        assert_eq!(r.board.read().as_deref(), Some("old"));
        assert!(!r.has_pending());
    }

    #[test]
    fn empty_clipboard_is_cleared_back_to_empty_on_restore() {
        let r = Box::leak(Box::new(Restorer::new(Fake::default(), Duration::from_millis(50))));
        assert_eq!(r.board.save().unwrap(), None);
        let s = r.put("dictated").unwrap();
        r.restore_later(s);
        assert_eq!(r.board.read().as_deref(), Some("dictated"));
        wait();
        assert_eq!(r.board.save().unwrap(), None);
    }

    #[test]
    fn keep_on_clipboard_leaves_text_and_clears_pending() {
        let r = restorer("old");
        let s = r.put("dictated").unwrap();
        s.keep_on_clipboard();
        assert_eq!(r.board.read().as_deref(), Some("dictated"));
        assert!(!r.has_pending());
    }

    #[test]
    fn an_image_comes_back_too() {
        let r = restorer("unused");
        r.board.set(vec![("png".into(), "pixels".into())]);
        let s = r.put("dictated").unwrap();
        r.restore_later(s);
        wait();
        assert_eq!(r.board.save().unwrap(), Some(vec![("png".into(), "pixels".into())]));
    }

    #[test]
    fn a_copy_between_two_pastes_is_the_one_restored() {
        let r = restorer("old");
        let s = r.put("one").unwrap();
        r.restore_later(s);
        r.board.write("copied").unwrap();
        let s = r.put("two").unwrap();
        r.restore_later(s);
        wait();
        assert_eq!(r.board.read().as_deref(), Some("copied"));
    }

    #[test]
    fn finishing_puts_the_original_back_without_the_restore_thread() {
        // No restore thread is started here, so only `finish` can put it back.
        let r = Box::leak(Box::new(Restorer::new(Fake::default(), Duration::from_millis(20))));
        r.board.write("old").unwrap();
        let s = r.put("dictated").unwrap();
        // Keep `s` alive past `finish` so only `finish()` restores it.
        r.finish();
        assert_eq!(r.board.read().as_deref(), Some("old"));
        drop(s);
    }

    #[test]
    fn finishing_waits_out_the_delay() {
        let r = restorer("old");
        let s = r.put("dictated").unwrap();
        let t0 = Instant::now();
        r.restore_later(s);
        r.finish();
        assert!(t0.elapsed() >= Duration::from_millis(50), "the app gets its time to read the paste");
        assert_eq!(r.board.read().as_deref(), Some("old"));
    }

    #[test]
    fn unknown_or_changed_targets_block_paste() {
        assert!(!target_matches(0, 0));
        assert!(!target_matches(1, 2));
        assert!(target_matches(2, 2));
    }

    #[test]
    fn write_failure_keeps_earlier_pending_restore_intact() {
        struct FailSecond {
            inner: Fake,
            fail: std::sync::atomic::AtomicBool,
        }
        impl Board for FailSecond {
            type Saved = Vec<(String, String)>;
            fn save(&self) -> Result<Option<Self::Saved>> { self.inner.save() }
            fn put_back(&self, saved: &Self::Saved) -> Result<()> { self.inner.put_back(saved) }
            fn clear(&self) -> Result<()> { self.inner.clear() }
            fn write(&self, text: &str) -> Result<()> {
                if self.fail.load(Ordering::Relaxed) {
                    anyhow::bail!("clipboard busy");
                }
                self.inner.write(text)
            }
            fn count(&self) -> i64 { self.inner.count() }
        }
        let r = Box::leak(Box::new(Restorer::new(
            FailSecond { inner: Fake::default(), fail: std::sync::atomic::AtomicBool::new(false) },
            Duration::from_millis(50),
        )));
        r.board.inner.write("user-orig").unwrap();
        let s1 = r.put("first-paste").unwrap();
        r.restore_later(s1);
        r.board.fail.store(true, Ordering::Relaxed);
        assert!(r.put("second-paste").is_err());
        assert_eq!(r.board.inner.read().as_deref(), Some("first-paste"));
        assert!(r.has_pending());
        wait();
        assert_eq!(r.board.inner.read().as_deref(), Some("user-orig"));
    }
}
