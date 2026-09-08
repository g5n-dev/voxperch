//! 麦克风捕获（默认输入设备 + IO 回调，与 tap 同款线程模型）。
//!
//! 架构定位：P2 功能，但 T02 验收含"麦克风模式切换即时生效"。
//! 全部 CoreAudio 生命周期在独占捕获线程内完成（同 tap.rs 线程亲和性论证）。
//! TCC：麦克风会触发权限弹窗（与 tap 的零弹窗不同），首次启动由系统引导。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use cidre::core_audio as ca;
use cidre::cat;

use super::resample::ResampleStage;
use super::{AudioError, AudioSource, Capture, CaptureHandle, SampleChunk, SourceKind};

/// mic 回调队列（同 tap 背压语义）
const MIC_QUEUE_CAP: usize = 64;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(3);

struct MicCallbackState {
    stop: Arc<AtomicBool>,
    tx: mpsc::SyncSender<SampleChunk>,
    /// 输入声道数（运行期探明，回调内做下混）
    channels: u32,
}

extern "C" fn mic_io_proc(
    _device: ca::Device,
    _now: &cat::AudioTimeStamp,
    input: &cat::AudioBufList<1>,
    _it: &cat::AudioTimeStamp,
    _out: &mut cat::AudioBufList<1>,
    _ot: &cat::AudioTimeStamp,
    client_data: Option<&mut std::ffi::c_void>,
) -> cidre::os::Status {
    let Some(state) = client_data.map(|p| unsafe {
        &*((p as *mut std::ffi::c_void).cast::<MicCallbackState>())
    }) else {
        return cidre::os::Status::NO_ERR;
    };
    if state.stop.load(Ordering::Acquire) || input.number_buffers == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let b = &input.buffers[0];
    if b.data.is_null() || b.data_bytes_size == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let n = (b.data_bytes_size / 4) as usize;
    if n == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let samples = unsafe { std::slice::from_raw_parts(b.data as *const f32, n) };
    // interleaved 多声道 → mono 下混
    let ch = state.channels.max(1) as usize;
    let mono: Vec<f32> = if ch == 1 {
        samples.to_vec()
    } else {
        samples
            .chunks(ch)
            .map(|frame| frame.iter().sum::<f32>() / ch as f32)
            .collect()
    };
    let _ = state.tx.try_send(mono);
    cidre::os::Status::NO_ERR
}

/// 捕获线程内完成设备生命周期（同 tap.rs 设计）
fn run_mic_lifecycle(
    stop: Arc<AtomicBool>,
    out_tx: mpsc::Sender<SampleChunk>,
    ready_tx: mpsc::Sender<Result<f64, AudioError>>,
) {
    // ---- 1. 默认输入设备（无设备即报可操作错误）----
    let device = match ca::System::default_input_device() {
        Ok(d) => d,
        Err(_) => {
            let _ = ready_tx.send(Err(AudioError::NoInputDevice));
            return;
        }
    };

    let asbd = match device.input_asbd() {
        Ok(a) => a,
        Err(e) => {
            let _ = ready_tx.send(Err(AudioError::DeviceStart(format!("input asbd: {e:?}"))));
            return;
        }
    };
    let src_rate = asbd.sample_rate;
    let channels = asbd.channels_per_frame.max(1);
    if src_rate <= 0.0 {
        let _ = ready_tx.send(Err(AudioError::DeviceStart("mic 采样率无效".into())));
        return;
    }
    log::info!("mic input: rate={src_rate} ch={channels}");

    // ---- 2. 通道 ----
    let (raw_tx, raw_rx) = mpsc::sync_channel::<SampleChunk>(MIC_QUEUE_CAP);
    let cb_state = Box::new(MicCallbackState {
        stop: Arc::clone(&stop),
        tx: raw_tx,
        channels,
    });
    let cb_ptr = Box::into_raw(cb_state);

    let proc_id = match device.create_io_proc_id::<1, 1, std::ffi::c_void>(
        mic_io_proc,
        Some(unsafe { &mut *(cb_ptr as *mut std::ffi::c_void) }),
    ) {
        Ok(p) => p,
        Err(e) => {
            unsafe { drop(Box::from_raw(cb_ptr)); }
            let _ = ready_tx.send(Err(AudioError::DeviceStart(format!(
                "create io proc: {e:?}"
            ))));
            return;
        }
    };

    // ---- 3. 启动 IO + 就绪握手 ----
    // 注意：proc_id 为 Copy 句柄，真正销毁走 device Drop（进程级回收）；
    // AudioDeviceStop 由 started Drop 执行
    let started = match ca::device_start(&device, Some(proc_id)) {
        Ok(s) => s,
        Err(e) => {
            unsafe { drop(Box::from_raw(cb_ptr)); }
            let _ = ready_tx.send(Err(AudioError::DeviceStart(format!(
                "device start: {e:?}"
            ))));
            return;
        }
    };
    let _ = ready_tx.send(Ok(src_rate));

    // ---- 4. 运行循环 ----
    let mut stage = ResampleStage::new(src_rate as usize, super::TARGET_RATE);
    while !stop.load(Ordering::Acquire) {
        match raw_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => match stage.process(&chunk) {
                Ok(resampled) => {
                    if out_tx.send(resampled).is_err() {
                        break;
                    }
                }
                Err(e) => log::warn!("mic resample error: {e}"),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // ---- 5. 逆序销毁（本线程 = 创建线程）----
    drop(started); // AudioDeviceStop（Device 为 Copy 句柄，无独立销毁语义）
    unsafe { drop(Box::from_raw(cb_ptr)); }
    log::info!("mic capture thread exit");
}

/// 麦克风捕获源
pub struct MicSource {
    running: Option<Arc<AtomicBool>>,
}

impl MicSource {
    pub fn new() -> Self {
        Self { running: None }
    }
}

impl Default for MicSource {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for MicSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Mic
    }

    fn start(&mut self) -> Result<Capture, AudioError> {
        if self
            .running
            .as_ref()
            .is_some_and(|f| f.load(Ordering::Acquire))
        {
            return Err(AudioError::DeviceStart("already running".into()));
        }

        let (out_tx, out_rx) = mpsc::channel::<SampleChunk>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<f64, AudioError>>();
        let stop = Arc::new(AtomicBool::new(false));

        let thread_stop = Arc::clone(&stop);
        thread::Builder::new()
            .name("ls-mic-capture".into())
            .spawn(move || run_mic_lifecycle(thread_stop, out_tx, ready_tx))
            .map_err(|e| AudioError::DeviceStart(format!("spawn mic thread: {e}")))?;

        let src_rate = match ready_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(rate)) => rate,
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                stop.store(true, Ordering::Release);
                return Err(AudioError::DeviceStart(
                    "麦克风线程就绪超时（设备构建异常）".into(),
                ));
            }
        };
        log::info!("mic source started: src_rate={src_rate}");

        self.running = Some(Arc::clone(&stop));
        let teardown_stop = Arc::clone(&stop);
        Ok(Capture {
            handle: CaptureHandle::new(stop, move || {
                teardown_stop.store(true, Ordering::Release);
            }),
            samples: out_rx,
        })
    }
}

#[cfg(test)]
mod tests {
    // 常量约束编译期自检（clippy assertions_on_constants 建议：匿名常量上下文）。
    // 运行时 queue_cap_sane 已删——与 const 断言语义完全重复。
    const _: () = assert!(super::MIC_QUEUE_CAP >= 16);
}
