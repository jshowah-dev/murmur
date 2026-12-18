use std::collections::VecDeque;
use std::time::Instant;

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
    pub at: Instant,
}

pub struct History {
    cap: usize,
    items: VecDeque<Entry>,
}

impl History {
    pub fn new(cap: usize) -> Self {
        History { cap, items: VecDeque::with_capacity(cap) }
    }
    pub fn push(&mut self, e: Entry) {
        if self.cap == 0 {
            return;
        }
        if self.items.len() == self.cap {
            self.items.pop_front();
        }
        self.items.push_back(e);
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
    pub fn pop_last(&mut self) -> Option<Entry> {
        self.items.pop_back()
    }
    pub fn replace_last_cleaned(&mut self, text: String) {
        if let Some(e) = self.items.back_mut() {
            e.cleaned = text;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> Entry {
        Entry { raw: s.into(), cleaned: s.into(), inject: None, at: Instant::now() }
    }

    #[test]
    fn zero_capacity_keeps_nothing() {
        let mut history = History::new(0);
        history.push(e("one"));
        history.push(e("two"));
        assert!(history.last().is_none());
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
}
