use anyhow::{anyhow, ensure, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat};
use crossbeam_channel::Sender;
use sherpa_onnx::LinearResampler;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

pub const TARGET_RATE: u32 = 16_000;

/// How an open always-on mic behaves between callbacks: idle keeps a native-rate ring in the
/// callback without resampling or sending; active flushes the ring (or drops it when speakers were
/// playing) and streams 16 kHz chunks.
pub const MODE_IDLE: u8 = 0;
pub const MODE_ACTIVE_PRE_ROLL: u8 = 1;
pub const MODE_ACTIVE_FRESH: u8 = 2;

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
        Self::start_on_gated(tx, lost, preferred, None)
    }

    /// Like `start_on`, but when `mode` is `Some` and reads `MODE_IDLE`, buffers the last 500 ms
    /// at the native sample rate in place with zero resampling or channel sends until activated.
    pub fn start_on_gated(tx: Sender<Vec<f32>>, lost: Sender<()>, preferred: &str, mode: Option<Arc<AtomicU8>>) -> Result<Capture> {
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
        ensure!(channels > 0, "input device reported 0 channels");
        let inv_channels = 1.0 / channels as f32;
        let rate = config.sample_rate;
        let pre_roll_native = (rate as usize / 2).max(1);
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
                let mut mono = Vec::with_capacity(rate as usize / 10);
                let mut idle_ring = VecDeque::with_capacity(if mode.is_some() { pre_roll_native } else { 0 });
                let mut was_active = mode.is_none();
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
                            mono.extend(
                                data.chunks_exact(channels)
                                    .map(|f| f.iter().map(|&s| $conv(s)).sum::<f32>() * inv_channels),
                            );
                        }
                        let cur_mode = mode.as_ref().map_or(MODE_ACTIVE_PRE_ROLL, |m| m.load(Ordering::Acquire));
                        if cur_mode == MODE_IDLE {
                            if was_active {
                                idle_ring.clear();
                                was_active = false;
                            }
                            push_recent(&mut idle_ring, &mono, pre_roll_native);
                            return;
                        }
                        if !was_active {
                            was_active = true;
                            if cur_mode == MODE_ACTIVE_PRE_ROLL && !idle_ring.is_empty() {
                                let pre = idle_ring.make_contiguous();
                                let out = match &resampler {
                                    Some(r) => r.resample(pre, false),
                                    None => pre.to_vec(),
                                };
                                let _ = tx.try_send(out);
                            }
                            idle_ring.clear();
                        }
                        let out = match &resampler {
                            Some(r) => r.resample(&mono, false),
                            None => mono.clone(),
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
            SampleFormat::F64 => build!(f64, |s: f64| s as f32),
            SampleFormat::I32 => build!(i32, |s: i32| s.to_sample::<f32>()),
            SampleFormat::I24 => build!(cpal::I24, |s: cpal::I24| s.to_sample::<f32>()),
            SampleFormat::I16 => build!(i16, |s: i16| s.to_sample::<f32>()),
            SampleFormat::U16 => build!(u16, |s: u16| s.to_sample::<f32>()),
            SampleFormat::I8 => build!(i8, |s: i8| s.to_sample::<f32>()),
            SampleFormat::U8 => build!(u8, |s: u8| s.to_sample::<f32>()),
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
