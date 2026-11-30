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

/// What the whole process had used up to one moment: the difference across a decode says whether
/// a slow one was computing, waiting for a core, or waiting for memory. Every thread is counted,
/// the preview's and the windows' too.
#[cfg(target_os = "macos")]
pub struct Usage {
    user_us: i64,
    sys_us: i64,
    /// Time threads were running or ready to run; past the CPU time, they had no core to run on.
    runnable_ns: u64,
    faults: i64,
    /// Faults that read from disk.
    pageins: i64,
    /// Times a thread was pushed off its core. macOS keeps no count of the times one chose to wait.
    preempted: i64,
    /// Pages the whole Mac took back out of compressed memory; no per-process count exists.
    decompressions: u64,
}

#[cfg(target_os = "macos")]
impl Usage {
    #[allow(deprecated)]
    pub fn now() -> Usage {
        use std::sync::OnceLock;
        static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
        static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
        unsafe {
            let mut ru: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_SELF, &mut ru);
            let mut info: libc::rusage_info_v4 = std::mem::zeroed();
            libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t);
            let (numer, denom) = *TIMEBASE.get_or_init(|| {
                let mut tb = libc::mach_timebase_info { numer: 1, denom: 1 };
                libc::mach_timebase_info(&mut tb);
                (tb.numer as u64, tb.denom.max(1) as u64)
            });
            let mut vm: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            let host = *HOST.get_or_init(|| libc::mach_host_self());
            libc::host_statistics64(host, libc::HOST_VM_INFO64, &mut vm as *mut _ as libc::host_info64_t, &mut count);
            let us = |t: libc::timeval| t.tv_sec * 1_000_000 + t.tv_usec as i64;
            Usage {
                user_us: us(ru.ru_utime),
                sys_us: us(ru.ru_stime),
                runnable_ns: info.ri_runnable_time * numer / denom,
                faults: ru.ru_minflt + ru.ru_majflt,
                pageins: ru.ru_majflt,
                preempted: ru.ru_nivcsw,
                decompressions: vm.decompressions,
            }
        }
    }

    /// What was used since `self` was taken, for the log.
    pub fn spent(&self) -> String {
        let now = Usage::now();
        let (user, sys) = ((now.user_us - self.user_us) / 1000, (now.sys_us - self.sys_us) / 1000);
        let runnable = (now.runnable_ns.saturating_sub(self.runnable_ns) / 1_000_000) as i64;
        format!(
            ", cpu {user}+{sys} ms user+system, {} ms waiting for a core, {} faults, {} pageins, {} preempted, {} decompressions",
            (runnable - user - sys).max(0),
            now.faults - self.faults,
            now.pageins - self.pageins,
            now.preempted - self.preempted,
            now.decompressions.saturating_sub(self.decompressions)
        )
    }
}

#[cfg(not(target_os = "macos"))]
pub struct Usage;

#[cfg(not(target_os = "macos"))]
impl Usage {
    pub fn now() -> Usage {
        Usage
    }

    pub fn spent(&self) -> String {
        String::new()
    }
}

/// How long a decode of this much audio takes on a free machine, in ms (M5, 1,897 dictations).
pub fn expected_ms(samples: usize) -> u128 {
    65 + 32 * samples as u128 / 16_000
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// The counters move: a zero in the log has to mean none, not a counter macOS doesn't keep.
    #[test]
    fn usage_counts_cpu_and_faults() {
        let before = Usage::now();
        let mut pages = vec![0u8; 64 << 20];
        let mut x = 0u64;
        for i in 0..40_000_000u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        for p in pages.chunks_mut(4096) {
            p[0] = x as u8;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        let now = Usage::now();
        eprintln!("{}", before.spent());
        assert!(now.user_us > before.user_us, "user time");
        assert!(now.faults - before.faults > 1000, "faults {}", now.faults - before.faults);
        // one busy thread with cores free: ready to run for about as long as it ran
        let (cpu, runnable) = (now.user_us + now.sys_us - before.user_us - before.sys_us, (now.runnable_ns - before.runnable_ns) as i64 / 1000);
        assert!(runnable >= cpu * 9 / 10 && runnable < cpu * 3 + 50_000, "runnable {runnable} us, cpu {cpu} us");
        assert!(now.decompressions > 0, "decompressions");
        std::hint::black_box(pages);
    }
}
