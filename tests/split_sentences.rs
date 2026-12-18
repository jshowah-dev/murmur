//! Jeff's dictations with a long pause, replayed through the same VAD, chunking and cleanup as a
//! live recording: a pause mid-sentence must not end the sentence, a pause between sentences must.
//! Record the clips with: cargo run --release --bin record -- split_one_sentence split_one_sentence_2 split_one_sentence_3 split_capital

use murmur_lib::{cleanup, config::Config, context::Profile, dictation::Dictation, dictionary::Dictionary, snippets::Snippets, stt::Recognizer, vad::Vad};
use sherpa_onnx::Wave;

const DEMONS: &str = "It literally feels like a fight against demons that are being spawned from my own heart and mind.";
/// Only the words around the split: the clip is quiet and "last spring" is heard as "lean" with or
/// without a split.
const GARAGE: &str = "because the spring is squeaking again.";
const BUILD: &str = "The build passed on the first try. Now we can ship it to the team.";

fn clip(file: &str) -> Vec<f32> {
    let wave = Wave::read(&format!("tests/fixtures/{file}")).unwrap_or_else(|| panic!("tests/fixtures/{file} missing"));
    assert_eq!(wave.sample_rate(), 16_000, "{file} must be 16 kHz");
    wave.samples().to_vec()
}

/// What a live recording of `audio` pastes, and how many chunks it was decoded in. `period` ends
/// each chunk decoded at a pause with a period, as the model did live on 2026-12-03.
fn dictate(rec: &Recognizer, cfg: &Config, audio: &[f32], period: bool) -> (String, usize) {
    let mut vad = Vad::new(&cfg.vad_model_path(), cfg.min_silence_ms).expect("load VAD");
    let mut speech = Dictation::default();
    let mut chunks = 0;
    // 100 ms at a time, as the mic delivers it
    for piece in audio.chunks(1_600) {
        let segs = vad.push(piece);
        let quiet = vad.quiet_samples();
        let last = speech.add(segs);
        if speech.ready(quiet, last) {
            speech.decode(rec);
            if period {
                speech.end_with_period();
            }
            chunks += 1;
        }
    }
    speech.add(vad.flush());
    if speech.buffered() > 0 {
        speech.decode_final(rec);
        chunks += 1;
    }
    let raw = speech.take_text();
    (cleanup::clean(&raw, &Dictionary::seed(), &Snippets::default(), cfg, Profile::Plain), chunks)
}

#[test]
fn a_long_pause_ends_a_sentence_only_where_the_speaker_did() {
    let cfg = Config::default();
    let dir = cfg.model_dir_path();
    if !dir.join("encoder.int8.onnx").exists() {
        eprintln!("model not installed; skipping");
        return;
    }
    let rec = Recognizer::load(&dir, 4).expect("load model");
    // two of Jeff's sentences with 2 s between them; the first is long enough to decode at the pause
    let mut two = clip("split_one_sentence.wav");
    two.extend(std::iter::repeat_n(0.0, 16_000 * 2));
    two.extend(clip("split_one_sentence_3.wav"));
    let cases = [
        ("split_one_sentence", clip("split_one_sentence.wav"), DEMONS.to_string()),
        ("split_one_sentence_2", clip("split_one_sentence_2.wav"), DEMONS.to_string()),
        // 2026-12-03: "because the Spring is squeaking" after a pause
        ("split_capital", clip("split_capital.wav"), GARAGE.to_string()),
        ("demons then build", two, format!("{DEMONS} {BUILD}")),
    ];
    let mut failures = Vec::new();
    for (name, audio, want) in &cases {
        for period in [false, true] {
            let (got, chunks) = dictate(&rec, &cfg, audio, period);
            if chunks < 2 {
                failures.push(format!("{name}: the pause didn't split the recording"));
            } else if !got.ends_with(want.as_str()) || (*name != "split_capital" && got != *want) {
                failures.push(format!("{name} (period {period}): want {want:?}, got {got:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
