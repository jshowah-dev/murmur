//! Deterministic seeded fuzz tests on transcription, cleanup, audio ring-buffer, and paste/clipboard
//! boundaries. Runs in under a second with zero external dependencies and fixed seeds so any failure
//! reproduces identically in CI and locally.

use anyhow::{anyhow, Result};
use murmur_lib::audio;
use murmur_lib::cleanup;
use murmur_lib::clipboard::{target_matches, Board, Restorer};
use murmur_lib::config::Config;
use murmur_lib::context::Profile;
use murmur_lib::dictation::join_seam;
use murmur_lib::dictionary::Dictionary;
use murmur_lib::preview::tail_of;
use murmur_lib::snippets::Snippets;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn pick<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        &slice[self.range(slice.len())]
    }
}

const FUZZ_TOKENS: &[&str] = &[
    "",
    " ",
    "\n",
    "\r\n",
    "\t",
    "\0",
    "um",
    "uh,",
    "er.",
    "a",
    "I",
    "the",
    "scratch",
    "that",
    "Scratch that.",
    "new line",
    "new paragraph",
    "period",
    "comma",
    "question mark",
    "bullet",
    "number",
    "one",
    "two",
    "three",
    "3.5",
    "10:30",
    "p.m.",
    "hob",
    "mob",
    "b",
    "o",
    "l",
    "reduct",
    "reduced",
    "descrip",
    "describe",
    "...",
    "?!",
    "---",
    "\"quoted\"",
    "(paren)",
    "café",
    "naïve",
    "résumé",
    "日本語",
    "مرحبا",
    "🎉🚀",
    "e\u{0301}",
    "\u{200b}",
    "foo_bar.rs",
    "src/inject/mac.rs",
    "https://example.com/a?b=1&c=2",
];

fn random_transcript(rng: &mut Rng, max_tokens: usize) -> String {
    let n = rng.range(max_tokens + 1);
    let mut out = String::new();
    for i in 0..n {
        if i > 0 && rng.range(4) != 0 {
            out.push(*rng.pick(&[' ', ' ', ' ', '\n', '\t']));
        }
        out.push_str(rng.pick(FUZZ_TOKENS));
    }
    out
}

#[test]
fn fuzz_transcription_cleanup_and_preview_boundaries() {
    let dict = Dictionary::seed();
    let cfg = Config::default();
    let snips = Snippets::default();
    let profiles = [Profile::Plain, Profile::Email, Profile::Chat, Profile::Code];
    let screen_names = vec!["Jeff".to_string(), "Showah".to_string(), "CaféBot".to_string()];
    let code_names = vec!["src/clipboard.rs".to_string(), "Restorer".to_string(), "GP1".to_string()];

    // Deterministic edge-case corpus first.
    let edges = [
        "",
        "   \t\r\n  ",
        "\0\0\0",
        ".",
        "...",
        "?!?!",
        "um um uh er.",
        "Scratch that.",
        "Scratch that. Scratch that.",
        "café résumé naïve 日本語 🎉🚀",
        "e\u{0301}\u{200b}\u{feff}test",
        &"word ".repeat(2_000),
        &"é".repeat(512),
    ];

    for raw in edges {
        for profile in profiles {
            let cleaned = cleanup::clean_with_screen(raw, &dict, &snips, &cfg, profile, &screen_names, &code_names);
            let _ = cleanup::scratches_itself(raw, &cfg);
            let _ = cleanup::is_scratch(raw, &cfg);
            let _ = cleanup::opens_with_scratch(raw, &cfg);
            for before in [None, Some(' '), Some('a'), Some('.'), Some('\n'), Some('é'), Some('\0')] {
                let spaced = cleanup::spaced_after(before, &cleaned);
                assert!(spaced.ends_with(&cleaned), "spaced_after dropped cleaned text");
                assert!(spaced.len() <= cleaned.len() + 1, "spaced_after added more than one ASCII space");
            }
            for max in [0, 1, 2, 5, 16, 40] {
                let t = tail_of(&cleaned, max);
                assert!(
                    t.chars().count() <= max,
                    "tail_of exceeded max={max}: got {} chars for {t:?}",
                    t.chars().count()
                );
            }
        }
    }

    // 1,200 seeded random transcripts across all profiles + seam joins.
    let mut rng = Rng::new(0x5EED_CAFE_BEEF_0001);
    for case in 0..1_200 {
        let raw = random_transcript(&mut rng, 28);
        let profile = profiles[case % profiles.len()];
        let cleaned = cleanup::clean_with_screen(&raw, &dict, &snips, &cfg, profile, &screen_names, &code_names);
        assert!(
            cleaned.len() <= raw.len().saturating_mul(8).saturating_add(256),
            "cleanup expanded unexpectedly on case {case}: raw={} cleaned={}",
            raw.len(),
            cleaned.len()
        );

        let before = *rng.pick(&[None, Some(' '), Some('x'), Some('.'), Some('\n'), Some('—')]);
        let spaced = cleanup::spaced_after(before, &cleaned);
        assert!(spaced.ends_with(&cleaned));

        let max = rng.range(48);
        let preview = tail_of(&cleaned, max);
        assert!(preview.chars().count() <= max);

        // Seam join fuzz on two random halves + synthetic seam.
        let prev = random_transcript(&mut rng, 10);
        let next = random_transcript(&mut rng, 10);
        let heard = format!("{prev} {next}");
        let _ = join_seam(&prev, &next, &heard);
    }
}

#[test]
fn fuzz_audio_ring_buffer_and_rms_boundaries() {
    let mut rng = Rng::new(0xA0D1_0000_1234_5678);

    // RMS edge cases
    assert_eq!(audio::rms(&[]), 0.0);
    assert_eq!(audio::rms(&[0.0; 128]), 0.0);
    assert!(audio::rms(&[f32::MIN_POSITIVE; 64]).is_finite());
    assert!(audio::rms(&[1.0, -1.0, 0.5, -0.5]).is_finite());

    for _ in 0..300 {
        let limit = *rng.pick(&[0, 1, 2, 7, 64, 512, 8_000]);
        let mut ring = VecDeque::with_capacity(limit);
        let mut model: Vec<f32> = Vec::new();
        let steps = rng.range(12) + 1;
        for _ in 0..steps {
            let chunk_len = rng.range(limit.saturating_mul(2).max(16));
            let chunk: Vec<f32> = (0..chunk_len)
                .map(|_| {
                    let bits = (rng.next_u64() % 2001) as f32;
                    (bits - 1000.0) / 1000.0
                })
                .collect();
            audio::push_recent(&mut ring, &chunk, limit);
            model.extend_from_slice(&chunk);
            let keep = model.len().saturating_sub(limit);
            let expected = &model[keep..];
            assert_eq!(ring.len(), expected.len());
            assert!(ring.len() <= limit);
            assert_eq!(ring.iter().copied().collect::<Vec<_>>(), expected);
            let level = audio::rms(&chunk);
            assert!(level.is_finite() && level >= 0.0);
        }
    }
}

#[derive(Default)]
struct FuzzBoard {
    inner: Mutex<(Option<String>, i64)>,
    fail_next_write: AtomicBool,
}

impl FuzzBoard {
    fn get(&self) -> Option<String> {
        self.inner.lock().unwrap().0.clone()
    }

    fn user_copy(&self, text: Option<String>) {
        let mut g = self.inner.lock().unwrap();
        g.0 = text;
        g.1 += 1;
    }
}

impl Board for FuzzBoard {
    type Saved = String;

    fn save(&self) -> Result<Option<Self::Saved>> {
        Ok(self.inner.lock().unwrap().0.clone())
    }

    fn put_back(&self, saved: &Self::Saved) -> Result<()> {
        self.user_copy(Some(saved.clone()));
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        self.user_copy(None);
        Ok(())
    }

    fn write(&self, text: &str) -> Result<()> {
        if self.fail_next_write.swap(false, Ordering::SeqCst) {
            return Err(anyhow!("injected clipboard write failure"));
        }
        self.user_copy(Some(text.to_string()));
        Ok(())
    }

    fn count(&self) -> i64 {
        self.inner.lock().unwrap().1
    }
}

#[test]
fn fuzz_paste_and_clipboard_restore_never_clobbers_user_content() {
    let mut rng = Rng::new(0xC11B_B0AD_9999_4242);

    // Target handle boundary invariants
    for _ in 0..200 {
        let a = rng.next_u64() as isize;
        let b = rng.next_u64() as isize;
        assert!(!target_matches(0, a));
        assert!(!target_matches(0, 0));
        assert_eq!(target_matches(a, b), a != 0 && a == b);
    }

    // 400 randomized state-machine sequences verified against an exact shadow model.
    for seq in 0..400 {
        let restorer = Box::leak(Box::new(Restorer::new(FuzzBoard::default(), Duration::from_millis(0))));
        let initial_user: Option<String> = match seq % 3 {
            0 => None,
            1 => Some(format!("user-orig-{seq}")),
            _ => Some(format!("user-unicode-🎉-{seq}-\0-end")),
        };
        if let Some(u) = &initial_user {
            restorer.board().user_copy(Some(u.clone()));
        }

        // What the clipboard MUST equal once all pending/in-flight restores finish.
        let mut expected_user = initial_user;
        let mut in_flight = Vec::new();
        let ops = rng.range(10) + 2;

        for op_idx in 0..ops {
            match rng.range(6) {
                0 | 1 => {
                    // Paste put (possibly overlapping earlier in-flight swaps or injecting write failure)
                    let fail = rng.range(7) == 0;
                    restorer.board().fail_next_write.store(fail, Ordering::SeqCst);
                    let dictated = format!("DICTATED_{seq}_{op_idx}_{}", random_transcript(&mut rng, 4));
                    match restorer.put(&dictated) {
                        Ok(swapped) => in_flight.push(swapped),
                        Err(_) => {
                            assert!(fail, "unexpected put error without injection");
                        }
                    }
                }
                2 => {
                    // Arm delayed restore on an in-flight swap
                    if !in_flight.is_empty() {
                        let idx = rng.range(in_flight.len());
                        let s = in_flight.remove(idx);
                        restorer.restore_later(s);
                    }
                }
                3 => {
                    // Abort / focus change: drop an in-flight swap immediately
                    if !in_flight.is_empty() {
                        let idx = rng.range(in_flight.len());
                        drop(in_flight.remove(idx));
                    }
                }
                4 => {
                    // External user copy during wait or while in-flight
                    let new_user = if rng.range(4) == 0 {
                        None
                    } else {
                        Some(format!("USER_COPY_{seq}_{op_idx}"))
                    };
                    restorer.board().user_copy(new_user.clone());
                    expected_user = new_user;
                }
                _ => {
                    // Mid-sequence finish()
                    restorer.finish();
                }
            }
        }

        // Complete all remaining swaps and run shutdown finish().
        for s in in_flight {
            restorer.restore_later(s);
        }
        restorer.finish();
        // Give any 0 ms spawned timer threads a brief moment to settle.
        std::thread::sleep(Duration::from_millis(2));
        restorer.finish();

        let final_board = restorer.board().get();
        assert_eq!(
            final_board, expected_user,
            "sequence {seq} clobbered clipboard: got {final_board:?}, expected {expected_user:?}"
        );
        if let Some(ref val) = final_board {
            assert!(
                !val.starts_with("DICTATED_"),
                "sequence {seq} leaked dictated text on clipboard: {val:?}"
            );
        }
    }
}

#[test]
fn fuzz_multithreaded_clipboard_race_stress() {
    let restorer: &'static Restorer<FuzzBoard> =
        Box::leak(Box::new(Restorer::new(FuzzBoard::default(), Duration::from_millis(5))));
    restorer.board().user_copy(Some("ORIGINAL_USER_CLIPBOARD".to_string()));
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let mut handles = Vec::new();

    for tid in 0..4 {
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            for step in 0..25 {
                let text = format!("DICTATED_T{tid}_S{step}");
                if let Ok(swapped) = restorer.put(&text) {
                    if (tid + step) % 3 == 0 {
                        drop(swapped);
                    } else {
                        restorer.restore_later(swapped);
                    }
                }
            }
        }));
    }

    for h in handles {
        h.join().expect("worker thread must not panic");
    }
    std::thread::sleep(Duration::from_millis(40));
    restorer.finish();
    assert_eq!(
        restorer.board().get().as_deref(),
        Some("ORIGINAL_USER_CLIPBOARD"),
        "concurrent paste storm must never clobber original clipboard"
    );
}
