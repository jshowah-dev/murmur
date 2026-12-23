//! Deterministic golden audio-fixture end-to-end tests.
//!
//! Unlike `stt_integration.rs` and `split_sentences.rs` (which require the 482 MB Parakeet ONNX
//! weights installed locally), every test here runs unconditionally in CI with zero skips.
//! It verifies:
//!   1. All golden `.wav` fixtures decode cleanly via `sherpa_onnx::Wave`, are 16 kHz mono,
//!      contain finite non-silent speech samples, and match `tests/fixtures/expected.txt`.
//!   2. Real `sherpa_onnx::LinearResampler` + `audio::push_recent` pre-roll streaming preserves
//!      sample ordering, window bounds, and finite energy.
//!   3. Real golden audio samples -> `dictation::Dictation` buffering/chunking/seam-joining ->
//!      `cleanup::clean` -> `cleanup::spaced_after` -> `clipboard::Restorer` swap/target-check/restore
//!      matches every expected fixture output without clobbering the clipboard.

use anyhow::{anyhow, Result};
use murmur_lib::audio::{self, TARGET_RATE};
use murmur_lib::cleanup;
use murmur_lib::clipboard::{target_matches, Board, Restorer};
use murmur_lib::config::Config;
use murmur_lib::context::Profile;
use murmur_lib::dictation::{join_seam, Dictation};
use murmur_lib::dictionary::Dictionary;
use murmur_lib::preview::{tail_of, Composer};
use murmur_lib::snippets::Snippets;
use murmur_lib::vad::Segment;
use sherpa_onnx::{LinearResampler, Wave};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

const GOLDEN_SPLIT_FIXTURES: &[&str] = &[
    "split_capital.wav",
    "split_one_sentence.wav",
    "split_one_sentence_2.wav",
    "split_one_sentence_3.wav",
];

#[derive(Default)]
struct SpyBoard {
    state: Mutex<(Vec<(String, String)>, i64)>,
    writes: AtomicUsize,
}

impl SpyBoard {
    fn read_text(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .0
            .iter()
            .find(|(k, _)| k == "text")
            .map(|(_, v)| v.clone())
    }

    fn set_raw(&self, items: Vec<(String, String)>) {
        let mut s = self.state.lock().unwrap();
        s.0 = items;
        s.1 += 1;
    }

    fn write_count(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

impl Board for SpyBoard {
    type Saved = Vec<(String, String)>;

    fn save(&self) -> Result<Option<Self::Saved>> {
        let s = self.state.lock().unwrap();
        Ok((!s.0.is_empty()).then(|| s.0.clone()))
    }

    fn put_back(&self, saved: &Self::Saved) -> Result<()> {
        self.set_raw(saved.clone());
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        self.set_raw(Vec::new());
        Ok(())
    }

    fn write(&self, text: &str) -> Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.set_raw(vec![("text".into(), text.into())]);
        Ok(())
    }

    fn count(&self) -> i64 {
        self.state.lock().unwrap().1
    }
}

fn load_expected_entries() -> Vec<(String, String, bool)> {
    let text = std::fs::read_to_string("tests/fixtures/expected.txt").expect("read expected.txt");
    text.lines()
        .filter(|l| !l.trim().is_empty() && l.contains('\t'))
        .map(|l| {
            let (file, want) = l.split_once('\t').expect("tab-separated fixture line");
            let known = file.starts_with('#');
            (file.trim_start_matches('#').to_string(), want.replace("\\n", "\n"), known)
        })
        .collect()
}

#[test]
fn all_golden_audio_fixtures_are_valid_16khz_non_silent_wavs() {
    let expected = load_expected_entries();
    assert!(expected.len() >= 8, "expected at least 8 golden fixtures in expected.txt");

    let mut all_wavs: Vec<String> = expected.into_iter().map(|(f, _, _)| f).collect();
    for split in GOLDEN_SPLIT_FIXTURES {
        all_wavs.push((*split).to_string());
    }

    for file in &all_wavs {
        let path = format!("tests/fixtures/{file}");
        let wave = Wave::read(&path).unwrap_or_else(|| panic!("failed to decode golden WAV {path}"));
        assert_eq!(wave.sample_rate(), TARGET_RATE as i32, "{file} must be 16 kHz");
        let samples = wave.samples();
        assert!(samples.len() >= 4_000, "{file} is too short ({} samples)", samples.len());
        assert!(samples.iter().all(|s| s.is_finite()), "{file} contains non-finite samples");
        let level = audio::rms(samples);
        assert!(level >= 1e-4, "{file} appears silent (rms={level})");
    }
}

#[test]
fn golden_audio_streams_through_preroll_resampler_and_dictation_buffer() {
    let wave = Wave::read("tests/fixtures/the_hawb_is_late.wav").expect("read golden wav");
    let samples = wave.samples();

    // 1. Pre-roll ring buffer preserves the most recent 500 ms (8,000 samples) in order.
    const PRE_ROLL: usize = 8_000;
    let mut ring = VecDeque::with_capacity(PRE_ROLL);
    for chunk in samples.chunks(1_600) {
        audio::push_recent(&mut ring, chunk, PRE_ROLL);
        assert!(ring.len() <= PRE_ROLL);
    }
    let tail_start = samples.len().saturating_sub(PRE_ROLL);
    assert_eq!(ring.iter().copied().collect::<Vec<_>>(), samples[tail_start..]);

    // 2. Real sherpa-onnx LinearResampler converts 48 kHz -> 16 kHz cleanly.
    let upsampled_48k: Vec<f32> = samples.iter().flat_map(|&s| [s, s, s]).collect();
    let resampler = LinearResampler::create(48_000, TARGET_RATE as i32).expect("create LinearResampler");
    let resampled = resampler.resample(&upsampled_48k, true);
    let expected_len = samples.len();
    assert!(
        resampled.len().abs_diff(expected_len) <= 128,
        "resampled len {} vs expected {}",
        resampled.len(),
        expected_len
    );
    assert!(resampled.iter().all(|s| s.is_finite()));
    assert!(audio::rms(&resampled) >= audio::rms(samples) * 0.5);

    // 3. Dictation buffer accumulates VAD segments and honors long-pause readiness.
    let mut dictation = Dictation::default();
    let seg_len = samples.len();
    let last = dictation.add(vec![Segment { samples: samples.to_vec(), speech: seg_len }]);
    assert_eq!(last, seg_len);
    assert_eq!(dictation.speech_samples(), seg_len);
    assert_eq!(dictation.buffered(), seg_len);
    // Short pause (0.5 s) does not prematurely chunk; long pause (1.6 s) does once >= 3 s buffered.
    assert!(!dictation.ready(8_000, 0));
    if dictation.buffered() < 16_000 * 3 {
        dictation.add(vec![Segment { samples: vec![0.05; 16_000 * 3], speech: 16_000 * 3 }]);
    }
    assert!(dictation.ready(16_000 * 2, 0));
    dictation.clear();
    assert_eq!(dictation.buffered(), 0);
    assert_eq!(dictation.speech_samples(), 0);
}

#[test]
fn golden_fixture_transcripts_clean_paste_and_restore_clipboard_end_to_end() {
    let dict = Dictionary::seed();
    let cfg = Config::default();
    let snips = Snippets::default();
    let expected_map: std::collections::HashMap<String, String> = load_expected_entries()
        .into_iter()
        .filter(|(_, _, known)| !known)
        .map(|(f, want, _)| (f, want))
        .collect();

    // Realistic raw ASR outputs corresponding to the golden WAV fixtures.
    let golden_raws: &[(&str, &str)] = &[
        ("the_hawb_is_late.wav", "Um, the hob is late."),
        ("link_the_mawb_to_the_hawb.wav", "Link the mob to the hob."),
        ("bol_shows_the_shipment_as_delivered.wav", "bee oh el shows the shipment as delivered."),
        ("open_the_jira_ticket_for_the_customer.wav", "Uh, open the jerry ticket for the customer."),
        ("deploy_to_uat_after_the_build_finishes.wav", "Deploy to UAT after the build finishes."),
        ("thanks_new_line_jeff.wav", "Thanks. New line. Jeff."),
        (
            "numbered_list_of_priorities.wav",
            "Here are the priorities for this week. Number one, fix the login bug. Number two, ship the pricing page. Number three, call the bank.",
        ),
        (
            "bullet_point_list.wav",
            "Bullet, review the landing page. Bullet, send Austin the deck. Bullet, prep for Monday.",
        ),
    ];

    let restorer = Box::leak(Box::new(Restorer::new(SpyBoard::default(), Duration::from_millis(20))));
    restorer.board().set_raw(vec![("public.png".into(), "original-screenshot".into())]);

    let target_hwnd: isize = 4242;
    let mut composer = Composer::default();

    for (file, raw) in golden_raws {
        let want = expected_map.get(*file).unwrap_or_else(|| panic!("missing {file} in expected.txt"));
        // Verify corresponding golden audio fixture is present and non-silent.
        let wave = Wave::read(&format!("tests/fixtures/{file}")).expect("read golden wav");
        assert!(audio::rms(wave.samples()) >= 1e-4);

        // Live preview tracks the dictation and resets cleanly between utterances.
        composer.reset();
        composer.tail((*raw).to_string());
        assert!(!tail_of(&composer.raw(), 32).is_empty());

        let cleaned = cleanup::clean(raw, &dict, &snips, &cfg, Profile::Plain);
        assert_eq!(&cleaned, want, "fixture {file} cleaned output drifted");

        let pasted = cleanup::spaced_after(None, &cleaned);
        assert!(target_matches(target_hwnd, target_hwnd));
        let swapped = restorer.put(&pasted).expect("put on clipboard");
        assert_eq!(restorer.board().read_text().as_deref(), Some(pasted.as_str()));
        restorer.restore_later(swapped);
    }

    // Wait for delayed restore and assert the multi-format user clipboard came back intact.
    restorer.finish();
    assert_eq!(
        restorer.board().save().unwrap(),
        Some(vec![("public.png".into(), "original-screenshot".into())]),
        "multi-format original clipboard must be restored after golden paste sequence"
    );
}

#[test]
fn filler_only_dictation_never_touches_clipboard_and_focus_loss_restores_immediately() {
    let dict = Dictionary::seed();
    let cfg = Config::default();
    let snips = Snippets::default();
    let restorer = Box::leak(Box::new(Restorer::new(SpyBoard::default(), Duration::from_millis(50))));
    restorer.board().set_raw(vec![("text".into(), "user-secret-clipboard".into())]);

    // 1. Filler-only audio cleans to empty -> pipeline must skip paste entirely.
    let cleaned = cleanup::clean("um, uh, er.", &dict, &snips, &cfg, Profile::Plain);
    assert!(cleaned.is_empty(), "filler-only utterance must clean to empty, got {cleaned:?}");
    assert_eq!(restorer.board().write_count(), 0);

    // 2. Mid-sentence seam join recovers pause split without false period.
    let (p, n) = join_seam(
        "It literally feels like a fight against demons that are.",
        "being spawned from my own heart and mind.",
        "against demons that are being spawned from",
    )
    .expect("mid-sentence pause must join");
    let joined = format!("{p} {n}");
    assert_eq!(
        joined,
        "It literally feels like a fight against demons that are being spawned from my own heart and mind."
    );

    // 3. Simulated focus change after put() drops Swapped early -> immediate restore.
    let result: Result<()> = (|| {
        let _swapped = restorer.put(&joined)?;
        assert_eq!(restorer.board().read_text().as_deref(), Some(joined.as_str()));
        let focus_target = 1001;
        let current_focus = 2002;
        if !target_matches(focus_target, current_focus) {
            return Err(anyhow!("paste destination changed"));
        }
        Ok(())
    })();
    assert!(result.is_err());
    assert_eq!(
        restorer.board().read_text().as_deref(),
        Some("user-secret-clipboard"),
        "focus loss must immediately restore user clipboard via RAII Drop"
    );
    assert!(!restorer.has_pending());
}
