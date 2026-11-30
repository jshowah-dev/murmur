use anyhow::{anyhow, Result};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::path::Path;
use std::time::Instant;

#[cfg(target_os = "macos")]
extern "C" {
    fn pthread_override_qos_class_start_np(thread: libc::pthread_t, class: libc::qos_class_t, relative: libc::c_int) -> *mut libc::c_void;
    fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> libc::c_int;
}

/// The Mach port of every thread in the process.
#[cfg(target_os = "macos")]
fn thread_ports() -> Vec<libc::thread_act_t> {
    unsafe {
        let mut list: libc::thread_act_array_t = std::ptr::null_mut();
        let mut count: libc::mach_msg_type_number_t = 0;
        #[allow(deprecated)]
        let task = libc::mach_task_self();
        if libc::task_threads(task, &mut list, &mut count) != 0 || list.is_null() {
            return Vec::new();
        }
        let ports = std::slice::from_raw_parts(list, count as usize).to_vec();
        libc::vm_deallocate(task, list as libc::vm_address_t, count as usize * std::mem::size_of::<libc::thread_act_t>());
        ports
    }
}

/// Runs `load` and ranks the calling thread, and every thread `load` started, as the user's own
/// work. A thread doesn't get this from the one that starts it, so the recognizer's workers ran at
/// the default priority and shared the cores evenly with a build or a render: 6 s of speech
/// decoded in 290 ms beside ten busy processes, 187 ms ranked above them (M5, 2026-11-29).
#[cfg(target_os = "macos")]
fn prioritized<T>(load: impl FnOnce() -> T) -> T {
    const CLASS: libc::qos_class_t = libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE;
    let before = thread_ports();
    let out = load();
    let mut raised = 0;
    unsafe {
        #[allow(deprecated)]
        let task = libc::mach_task_self();
        libc::pthread_set_qos_class_self_np(CLASS, 0);
        for port in thread_ports() {
            if !before.contains(&port) {
                let thread = libc::pthread_from_mach_thread_np(port);
                // never ended: the workers keep the rank until the recognizer is dropped
                if thread != 0 && !pthread_override_qos_class_start_np(thread, CLASS, 0).is_null() {
                    raised += 1;
                }
            }
            mach_port_deallocate(task, port);
        }
        for port in before {
            mach_port_deallocate(task, port);
        }
    }
    log::info!("{raised} recognition threads ranked as the user's work");
    out
}

#[cfg(not(target_os = "macos"))]
fn prioritized<T>(load: impl FnOnce() -> T) -> T {
    load()
}

pub struct Recognizer {
    inner: OfflineRecognizer,
}

impl Recognizer {
    pub fn load(dir: &Path, threads: i32) -> Result<Recognizer> {
        for f in ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"] {
            if !dir.join(f).exists() {
                return Err(anyhow!("model file missing: {}", dir.join(f).display()));
            }
        }
        let p = |f: &str| Some(dir.join(f).to_string_lossy().into_owned());
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer.encoder = p("encoder.int8.onnx");
        config.model_config.transducer.decoder = p("decoder.int8.onnx");
        config.model_config.transducer.joiner = p("joiner.int8.onnx");
        config.model_config.tokens = p("tokens.txt");
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.num_threads = threads;
        config.model_config.provider = Some("cpu".into());
        let t0 = Instant::now();
        let inner = prioritized(|| OfflineRecognizer::create(&config)).ok_or_else(|| anyhow!("create recognizer from {}", dir.display()))?;
        log::info!("model loaded in {:.2}s on {threads} threads", t0.elapsed().as_secs_f32());
        Ok(Recognizer { inner })
    }

    pub fn transcribe(&self, samples: &[f32]) -> String {
        if samples.is_empty() {
            return String::new();
        }
        let t0 = Instant::now();
        let stream = self.inner.create_stream();
        stream.accept_waveform(16_000, samples);
        self.inner.decode(&stream);
        let text = stream.get_result().map(|r| r.text).unwrap_or_default();
        log::debug!("transcribed {:.2}s audio in {:.3}s: {text}", samples.len() as f32 / 16_000.0, t0.elapsed().as_secs_f32());
        text.trim().to_string()
    }
}
