//! Jeff's dictations with a long pause, replayed through the same VAD, chunking and cleanup as a
//! live recording: a pause mid-sentence must not end the sentence, a pause between sentences must.
//! Record the clips with: cargo run --release --bin record -- split_one_sentence split_two_sentences

use murmur_lib::{cleanup, config::Config, context::Profile, dictation::Dictation, dictionary::Dictionary, snippets::Snippets, stt::Recognizer, vad::Vad};
use sherpa_onnx::Wave;

const CLIPS: &[(&str, &str)] = &[
    // 2026-12-03: "demons that are. Being spawned" after a 1.6 s pause
    ("split_one_sentence.wav", "It literally feels like a fight against demons that are being spawned from my own heart and mind."),
    ("split_two_sentences.wav", "The build passed on the first try. Now we can ship it to the team."),
];

#[test]
fn a_long_pause_ends_a_sentence_only_where_the_speaker_did() {
    let cfg = Config::default();
    let dir = cfg.model_dir_path();
    if !dir.join("encoder.int8.onnx").exists() {
        eprintln!("model not installed; skipping");
        return;
    }
    let rec = Recognizer::load(&dir, 4).expect("load model");
    let dict = Dictionary::seed();
    let mut failures = Vec::new();
    for (file, want) in CLIPS {
        let wave = Wave::read(&format!("tests/fixtures/{file}")).unwrap_or_else(|| panic!("tests/fixtures/{file} missing"));
        assert_eq!(wave.sample_rate(), 16_000, "{file} must be 16 kHz");
        let mut vad = Vad::new(&cfg.vad_model_path(), cfg.min_silence_ms).expect("load VAD");
        let mut speech = Dictation::default();
        let mut chunks = 0;
        // 100 ms at a time, as the mic delivers it
        for piece in wave.samples().chunks(1_600) {
            let segs = vad.push(piece);
            let quiet = vad.quiet_samples();
            let last = speech.add(segs);
            if speech.ready(quiet, last) {
                speech.decode(&rec);
                chunks += 1;
            }
        }
        speech.add(vad.flush());
        if speech.buffered() > 0 {
            speech.decode(&rec);
            chunks += 1;
        }
        let raw = speech.take_text();
        let got = cleanup::clean(&raw, &dict, &Snippets::default(), &cfg, Profile::Plain);
        if chunks < 2 {
            failures.push(format!("{file}: the pause didn't split the recording; record it with a longer pause"));
        } else if got != *want {
            failures.push(format!("{file}: want {want:?}, got {got:?} (raw {raw:?})"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
