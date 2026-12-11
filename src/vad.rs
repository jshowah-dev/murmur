use anyhow::{anyhow, Result};
use sherpa_onnx::{VadModelConfig, VoiceActivityDetector};
use std::path::Path;

pub const WINDOW: usize = 512;
/// Raw audio prepended to every segment. Silero trims the onset, and the first consonant
/// ("Call" -> "All", "Stevie" -> "evie") was landing in the trimmed part.
pub const PRE_ROLL: usize = 4_000; // 250 ms @ 16 kHz

/// How much louder the detector hears the mic than it is. A MacBook's built-in mic reads about
/// seven times quieter than the Windows mics Murmur was tuned on, and Silero then starts a segment
/// up to 0.8 s into the speech, past the pre-roll: the first words were lost. The segments keep the
/// mic's own level, so loud speech can't clip what's transcribed.
#[cfg(target_os = "macos")]
const GAIN: f32 = 7.0;
#[cfg(not(target_os = "macos"))]
const GAIN: f32 = 1.0;

/// A window this much quieter than the recording's loud ones isn't voice. Measured against the
/// recording, not a fixed level, because mics differ sevenfold (`GAIN`).
const VOICE_RATIO: f32 = 0.1;

/// How many windows at the end of `levels` are quieter than voice, leaving out the last `skip`,
/// where the key coming up clicks. "Loud" is the level nine windows in ten stay under, not the
/// loudest: the key going down clicks too, and next to a click soft speech would pass for quiet.
fn quiet_windows(levels: &[f32], skip: usize) -> usize {
    let levels = &levels[..levels.len().saturating_sub(skip)];
    if levels.is_empty() {
        return 0;
    }
    let mut work = levels.to_vec();
    let loud = *work.select_nth_unstable_by((levels.len() - 1) * 9 / 10, f32::total_cmp).1;
    if loud <= 0.0 {
        return 0;
    }
    levels.iter().rev().take_while(|l| **l < loud * VOICE_RATIO).count()
}

pub struct Segment {
    pub samples: Vec<f32>,
    /// How many of `samples` are speech, after the pre-roll. Less than `samples.len() - PRE_ROLL`
    /// would say when the speech began within PRE_ROLL of the start or of the last segment.
    pub speech: usize,
}

pub struct Vad {
    inner: VoiceActivityDetector,
    pending: Vec<f32>,
    /// Original mic samples still available for a segment, ending at `levels.len() * WINDOW`.
    fed: Vec<f32>,
    /// Absolute sample index since reset, like the detector's segment positions.
    last_end: usize,
    /// One RMS per complete window since reset, including discarded audio.
    levels: Vec<f32>,
}

impl Vad {
    pub fn new(model: &Path, min_silence_ms: u32) -> Result<Vad> {
        if let Err(e) = std::fs::metadata(model) {
            return Err(anyhow!("VAD model unreadable: {}: {e}", model.display()));
        }
        let mut config = VadModelConfig::default();
        config.silero_vad.model = Some(model.to_string_lossy().into_owned());
        config.silero_vad.threshold = 0.5;
        config.silero_vad.min_silence_duration = min_silence_ms as f32 / 1000.0;
        // short enough for a one-word "yes" or "done"
        config.silero_vad.min_speech_duration = 0.1;
        config.silero_vad.max_speech_duration = 15.0;
        config.silero_vad.window_size = WINDOW as i32;
        config.sample_rate = 16_000;
        config.num_threads = 1;
        config.provider = Some("cpu".into());
        let inner = VoiceActivityDetector::create(&config, 120.0).ok_or_else(|| anyhow!("create VAD from {}", model.display()))?;
        Ok(Vad { inner, pending: Vec::with_capacity(WINDOW), fed: Vec::new(), last_end: 0, levels: Vec::new() })
    }

    fn drain(&mut self) -> Vec<Segment> {
        let mut out = Vec::new();
        let total = self.levels.len() * WINDOW;
        let base = total - self.fed.len();
        while let Some(seg) = self.inner.front() {
            let start = seg.start().max(0) as usize;
            let end = (start + seg.samples().len()).clamp(base, total);
            // never back into the last segment, which a 15 s force-split abuts: the seam's audio
            // would be heard twice
            let from = start.saturating_sub(PRE_ROLL).max(self.last_end).max(base).min(end);
            // from what was fed, not the detector's copy, which is louder by GAIN
            out.push(Segment { samples: self.fed[from - base..end - base].to_vec(), speech: end - start.clamp(from, end) });
            self.last_end = end;
            self.inner.pop();
        }
        // Finished speech can never be used again. During silence keep the pre-roll plus
        // a second for Silero to confirm an onset (min_speech_duration is 100 ms). Trim
        // in batches so a long pause doesn't shift the whole buffer on every mic callback.
        const LOOKBACK: usize = PRE_ROLL + 16_000;
        if !out.is_empty() {
            self.fed.drain(..self.last_end - base);
        }
        if self.fed.len() > 2 * LOOKBACK && !self.inner.detected() {
            self.fed.drain(..self.fed.len() - LOOKBACK);
        }
        out
    }

    fn feed(&mut self, window: &[f32]) {
        self.fed.extend_from_slice(window);
        self.levels.push(crate::audio::rms(window));
        if GAIN == 1.0 {
            self.inner.accept_waveform(window);
        } else {
            let mut louder = [0.0; WINDOW];
            for (dst, s) in louder.iter_mut().zip(window) {
                *dst = (s * GAIN).clamp(-1.0, 1.0);
            }
            self.inner.accept_waveform(&louder);
        }
    }

    pub fn push(&mut self, mut samples: &[f32]) -> Vec<Segment> {
        if !self.pending.is_empty() {
            let n = samples.len().min(WINDOW - self.pending.len());
            self.pending.extend_from_slice(&samples[..n]);
            if self.pending.len() < WINDOW {
                return Vec::new();
            }
            let mut window = std::mem::take(&mut self.pending);
            self.feed(&window);
            window.clear();
            self.pending = window;
            samples = &samples[n..];
        }
        let (windows, remainder) = samples.as_chunks::<WINDOW>();
        self.pending.extend_from_slice(remainder);
        for window in windows {
            self.feed(window);
        }
        self.drain()
    }

    pub fn flush(&mut self) -> Vec<Segment> {
        if !self.pending.is_empty() {
            let mut tail = std::mem::take(&mut self.pending);
            tail.resize(WINDOW, 0.0);
            self.feed(&tail);
        }
        self.inner.flush();
        self.drain()
    }

    /// How long the speaker has been quiet since the last finished segment, 0 while speaking.
    pub fn quiet_samples(&self) -> usize {
        if self.inner.detected() {
            0
        } else {
            (self.levels.len() * WINDOW).saturating_sub(self.last_end)
        }
    }

    /// How long before the last `tail` samples the voice stopped, to the nearest window, 0 when it
    /// hadn't. Unlike `quiet_samples` it doesn't wait for `min_silence_duration`, so it sees a
    /// pause of 100 ms. Call before `flush`, which pads with silence.
    pub fn voice_ended(&self, tail: usize) -> usize {
        quiet_windows(&self.levels, (tail + WINDOW / 2) / WINDOW) * WINDOW
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.fed.clear();
        self.levels.clear();
        self.last_end = 0;
        self.inner.reset();
        let _ = self.drain();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_discards_old_audio_without_changing_segments_or_pause_timing() {
        let path = crate::config::Config::default().vad_model_path();
        if !path.exists() {
            eprintln!("VAD not installed; skipped");
            return;
        }
        let wave = sherpa_onnx::Wave::read("tests/fixtures/split_one_sentence.wav").unwrap();
        let mut audio = vec![0.0; 16_000 * 6];
        audio.extend_from_slice(wave.samples());
        audio.extend_from_slice(&[0.0; 16_000 * 5]);
        audio.extend_from_slice(wave.samples());
        let mut vad = Vad::new(&path, 500).unwrap();
        let mut expected = vad.push(&audio);
        let quiet = vad.quiet_samples();
        let ended = vad.voice_ended(1_600);
        expected.extend(vad.flush());
        assert!(expected.len() >= 2);
        vad.reset();
        let mut got = Vec::new();
        for chunk in audio.chunks(173) {
            got.extend(vad.push(chunk));
        }
        assert!(vad.fed.len() < audio.len() / 2);
        assert_eq!(vad.quiet_samples(), quiet);
        assert_eq!(vad.voice_ended(1_600), ended);
        got.extend(vad.flush());
        assert_eq!(got.len(), expected.len());
        for (a, b) in got.iter().zip(expected) {
            assert_eq!(a.speech, b.speech);
            assert!(a.samples == b.samples);
        }
    }

    /// 1 s of silence, then the speech WAV that ships with the model: the first segment must
    /// carry PRE_ROLL samples from before the onset Silero reports.
    #[test]
    fn segment_carries_pre_roll() {
        let cfg = crate::config::Config::default();
        let wav = cfg.model_dir_path().join("test_wavs").join("0.wav");
        if !cfg.vad_model_path().exists() || !wav.exists() {
            eprintln!("model not installed; skipped");
            return;
        }
        let wave = sherpa_onnx::Wave::read(&wav.to_string_lossy()).expect("read wav");
        assert_eq!(wave.sample_rate(), 16_000);
        let mut vad = Vad::new(&cfg.vad_model_path(), 300).unwrap();
        let mut audio = vec![0.0f32; 16_000];
        audio.extend_from_slice(wave.samples());
        let mut segs = vad.push(&audio);
        segs.extend(vad.flush());
        assert!(!segs.is_empty(), "at least one segment expected");
        let seg = &segs[0];
        let head: f32 = seg.samples[..PRE_ROLL].iter().map(|s| s * s).sum::<f32>() / PRE_ROLL as f32;
        let body: f32 = seg.samples[PRE_ROLL..].iter().map(|s| s * s).sum::<f32>() / (seg.samples.len() - PRE_ROLL) as f32;
        eprintln!("segments={} first_len={} head={head:e} body={body:e}", segs.len(), seg.samples.len());
        assert_eq!(seg.speech, seg.samples.len() - PRE_ROLL, "a full pre-roll isn't speech");
        assert!(head < body * 0.5, "pre-roll should be quieter than the speech: head={head} body={body}");
    }

    /// After the speech WAV and 1.5 s of silence, the quiet time covers most of that silence.
    #[test]
    fn quiet_samples_counts_the_pause_after_speech() {
        let cfg = crate::config::Config::default();
        let wav = cfg.model_dir_path().join("test_wavs").join("0.wav");
        if !cfg.vad_model_path().exists() || !wav.exists() {
            eprintln!("model not installed; skipped");
            return;
        }
        let wave = sherpa_onnx::Wave::read(&wav.to_string_lossy()).expect("read wav");
        let mut vad = Vad::new(&cfg.vad_model_path(), 500).unwrap();
        let mut audio = wave.samples().to_vec();
        audio.extend(std::iter::repeat_n(0.0, 24_000));
        let segs = vad.push(&audio);
        assert!(!segs.is_empty(), "the pause should end a segment");
        let quiet = vad.quiet_samples();
        eprintln!("quiet={quiet}");
        // the WAV ends with a little quiet of its own
        assert!((16_000..32_000).contains(&quiet), "quiet={quiet}");
        vad.reset();
        assert_eq!(vad.quiet_samples(), 0);
    }

    /// 300 ms after the speech, too short for the detector to end the segment, the pause is seen.
    #[test]
    fn voice_ended_sees_a_short_pause() {
        let cfg = crate::config::Config::default();
        let wav = cfg.model_dir_path().join("test_wavs").join("0.wav");
        if !cfg.vad_model_path().exists() || !wav.exists() {
            eprintln!("model not installed; skipped");
            return;
        }
        let wave = sherpa_onnx::Wave::read(&wav.to_string_lossy()).expect("read wav");
        // cut where the voice is still going, so the only quiet is the 300 ms added
        let last = wave.samples().iter().rposition(|s| s.abs() > 0.1).expect("the WAV has speech");
        let mut vad = Vad::new(&cfg.vad_model_path(), 500).unwrap();
        let mut audio = wave.samples()[..last].to_vec();
        audio.extend(std::iter::repeat_n(0.0, 4_800));
        vad.push(&audio);
        let ended = vad.voice_ended(0);
        eprintln!("quiet_samples={} voice_ended={ended}", vad.quiet_samples());
        assert_eq!(vad.quiet_samples(), 0, "the detector hasn't called the pause yet");
        assert!((4_800 - 2 * WINDOW..=4_800 + 2 * WINDOW).contains(&ended), "ended={ended}");
        // the last 100 ms came after the key: 200 ms of quiet before it
        let before = vad.voice_ended(1_600);
        assert!((3_200 - 2 * WINDOW..=3_200 + 2 * WINDOW).contains(&before), "before={before}");
        vad.reset();
        assert_eq!(vad.voice_ended(0), 0);
    }

    #[test]
    fn quiet_windows_counts_back_to_the_voice() {
        let voice = |then: &[f32]| [vec![0.2; 20], then.to_vec()].concat();
        assert_eq!(quiet_windows(&voice(&[0.01, 0.01, 0.0]), 0), 3);
        // still speaking
        assert_eq!(quiet_windows(&voice(&[]), 0), 0);
        // a soft last syllable, a quarter of the voice, is voice
        assert_eq!(quiet_windows(&voice(&[0.05, 0.0]), 0), 1);
        // silence throughout: there was no voice to end
        assert_eq!(quiet_windows(&[0.0; 20], 0), 0);
        assert_eq!(quiet_windows(&[], 3), 0);
    }

    /// The key coming up clicks louder than the voice, in the windows after the release: they
    /// are left out.
    #[test]
    fn quiet_windows_leaves_the_release_click_out() {
        let levels = [vec![0.02; 20], vec![0.001, 0.001, 0.5, 0.4]].concat();
        assert_eq!(quiet_windows(&levels, 2), 2);
        assert_eq!(quiet_windows(&levels, 0), 0);
    }

    /// The key going down clicks too. Measured against it, the whole dictation would be quiet.
    #[test]
    fn quiet_windows_ignores_the_click_at_the_start() {
        let levels = [vec![0.5, 0.5], vec![0.03; 20], vec![0.001; 3]].concat();
        assert_eq!(quiet_windows(&levels, 0), 3);
    }

    /// The detector hears the mic GAIN times louder, but what's transcribed is the mic as it was.
    #[cfg(target_os = "macos")]
    #[test]
    fn segments_keep_the_mics_level() {
        let cfg = crate::config::Config::default();
        let wav = cfg.model_dir_path().join("test_wavs").join("0.wav");
        if !cfg.vad_model_path().exists() || !wav.exists() {
            eprintln!("model not installed; skipped");
            return;
        }
        let wave = sherpa_onnx::Wave::read(&wav.to_string_lossy()).expect("read wav");
        let mut vad = Vad::new(&cfg.vad_model_path(), 500).unwrap();
        let mut audio = vec![0.0f32; 16_000];
        audio.extend(wave.samples().iter().map(|s| s * 0.05));
        let mut segs = vad.push(&audio);
        segs.extend(vad.flush());
        let peak = |s: &[f32]| s.iter().fold(0f32, |m, x| m.max(x.abs()));
        let got = segs.iter().map(|s| peak(&s.samples)).fold(0f32, f32::max);
        let want = peak(wave.samples()) * 0.05;
        assert!((got - want).abs() < want * 0.01, "{got} vs {want}");
    }

    /// Speech from the first sample has no pre-roll in front of it, so none of it is taken off.
    #[test]
    fn speech_at_the_start_counts_in_full() {
        let cfg = crate::config::Config::default();
        let wav = cfg.model_dir_path().join("test_wavs").join("0.wav");
        if !cfg.vad_model_path().exists() || !wav.exists() {
            eprintln!("model not installed; skipped");
            return;
        }
        let wave = sherpa_onnx::Wave::read(&wav.to_string_lossy()).expect("read wav");
        // the WAV opens with silence; start where the voice does
        let onset = wave.samples().iter().position(|s| s.abs() > 0.02).expect("the WAV has speech");
        let mut vad = Vad::new(&cfg.vad_model_path(), 300).unwrap();
        let mut segs = vad.push(&wave.samples()[onset..]);
        segs.extend(vad.flush());
        let seg = &segs[0];
        assert!(seg.speech > seg.samples.len() - PRE_ROLL, "speech={} len={}", seg.speech, seg.samples.len());
    }
}
