use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use crossbeam_channel::Sender;
use sherpa_onnx::LinearResampler;
use std::collections::VecDeque;

pub const TARGET_RATE: u32 = 16_000;

/// Append audio in order, evicting old samples before the buffer would grow past the limit.
pub fn push_recent(buffer: &mut VecDeque<f32>, samples: &[f32], limit: usize) {
    let samples = &samples[samples.len().saturating_sub(limit)..];
    buffer.drain(..(buffer.len() + samples.len()).saturating_sub(limit));
    buffer.extend(samples);
}

pub struct Capture {
    _stream: cpal::Stream,
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// True for errors that leave the stream dead: it has to be dropped and opened again.
pub fn needs_reopen(kind: cpal::ErrorKind) -> bool {
    matches!(kind, cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable)
}

pub fn inputs() -> Vec<(String, String)> {
    let host = cpal::default_host();
    let mut inputs = vec![(String::new(), "System default".into())];
    if let Ok(devices) = host.input_devices() {
        for device in devices {
            if let (Ok(id), Ok(description)) = (device.id(), device.description()) {
                inputs.push((id.to_string(), description.name().to_string()));
            }
        }
    }
    inputs
}

impl Capture {
    /// Opens the default input device and streams 16 kHz mono f32 chunks to `tx` until dropped.
    /// `lost` is signalled when the stream dies (the device went away or the default changed);
    /// the owner then drops this capture and starts another.
    pub fn start(tx: Sender<Vec<f32>>, lost: Sender<()>) -> Result<Capture> {
        Self::start_on(tx, lost, "")
    }

    pub fn start_on(tx: Sender<Vec<f32>>, lost: Sender<()>, preferred: &str) -> Result<Capture> {
        let host = cpal::default_host();
        let device = if preferred.is_empty() {
            host.default_input_device().ok_or_else(|| anyhow!("no default input device"))?
        } else {
            let id = preferred.parse::<cpal::DeviceId>().map_err(|_| anyhow!("invalid microphone ID"))?;
            host.device_by_id(&id).ok_or_else(|| anyhow!("selected microphone is disconnected"))?
        };
        let supported = device.default_input_config().context("default input config")?;
        #[allow(unused_mut)]
        let mut config = supported.config();
        // WASAPI's default is its smallest shared buffer (10-20 ms), so a short stall of cpal's
        // thread drops samples even while idle. 200 ms of slack; the callback period is unchanged.
        #[cfg(windows)]
        {
            config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate / 5);
        }
        let channels = config.channels as usize;
        let rate = config.sample_rate;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|e| format!("? ({e})"));
        log::info!("mic: {name}, {rate} Hz, {channels} ch, {:?}", supported.sample_format());
        let resampler = if rate != TARGET_RATE {
            Some(
                LinearResampler::create(rate as i32, TARGET_RATE as i32)
                    .ok_or_else(|| anyhow!("resampler"))?,
            )
        } else {
            None
        };
        // cpal 0.18 reports capture overruns, which come with CPU load and aren't fatal
        let err_fn = move |e: cpal::Error| match e.kind() {
            cpal::ErrorKind::Xrun => log::warn!("audio overrun (samples dropped)"),
            kind => {
                log::error!("audio stream error: {e:?}");
                if needs_reopen(kind) {
                    // never blocks: this is cpal's audio thread, and one pending signal is enough
                    let _ = lost.try_send(());
                }
            }
        };

        macro_rules! build {
            ($t:ty, $conv:expr) => {{
                // Resampling returns its own vector. Keep the downmix scratch space
                // across callbacks, including while the mic is open between dictations.
                let mut mono = Vec::new();
                device.build_input_stream(
                    config,
                    move |data: &[$t], _: &cpal::InputCallbackInfo| {
                        if data.is_empty() {
                            return;
                        }
                        mono.clear();
                        if channels == 1 {
                            mono.extend(data.iter().copied().map($conv));
                        } else {
                            mono.extend(data.chunks(channels).map(|f| f.iter().map(|&s| $conv(s)).sum::<f32>() / channels as f32));
                        }
                        let out = match &resampler {
                            Some(r) => r.resample(&mono, false),
                            None => std::mem::take(&mut mono),
                        };
                        let _ = tx.try_send(out);
                    },
                    err_fn,
                    None,
                )?
            }};
        }

        let stream = match supported.sample_format() {
            SampleFormat::F32 => build!(f32, |s: f32| s),
            SampleFormat::I16 => build!(i16, |s: i16| s as f32 / i16::MAX as f32),
            SampleFormat::U16 => build!(u16, |s: u16| (s as f32 - 32768.0) / 32768.0),
            other => return Err(anyhow!("unsupported sample format {other:?}")),
        };
        stream.play().context("start input stream")?;
        Ok(Capture { _stream: stream })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_audio_stays_in_order_and_never_outgrows_the_window() {
        let mut ring = VecDeque::with_capacity(4);
        push_recent(&mut ring, &[1., 2., 3.], 4);
        push_recent(&mut ring, &[4., 5.], 4);
        assert_eq!(ring, [2., 3., 4., 5.]);
        push_recent(&mut ring, &[6., 7., 8., 9., 10.], 4);
        assert_eq!(ring, [7., 8., 9., 10.]);
        assert_eq!(ring.capacity(), 4);
    }

    #[test]
    fn rms_of_silence_is_zero_and_of_ones_is_one() {
        assert_eq!(rms(&[0.0; 8]), 0.0);
        assert!((rms(&[1.0, -1.0, 1.0, -1.0]) - 1.0).abs() < 1e-6);
        assert_eq!(rms(&[]), 0.0);
    }

    #[test]
    fn a_dead_stream_needs_reopening() {
        assert!(needs_reopen(cpal::ErrorKind::StreamInvalidated));
        assert!(needs_reopen(cpal::ErrorKind::DeviceNotAvailable));
    }

    #[test]
    fn a_live_stream_is_left_alone() {
        assert!(!needs_reopen(cpal::ErrorKind::Xrun));
        // cpal already rerouted the stream
        assert!(!needs_reopen(cpal::ErrorKind::DeviceChanged));
        assert!(!needs_reopen(cpal::ErrorKind::BackendError));
    }
}
