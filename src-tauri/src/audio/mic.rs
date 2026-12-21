//! 麦克风捕获（默认输入设备 + IO 回调，与 tap 同款线程模型）。
//!
//! 架构定位：P2 功能，但 T02 验收含"麦克风模式切换即时生效"。
//! 全部 CoreAudio 生命周期在独占捕获线程内完成（同 tap.rs 线程亲和性论证）。
//! 只有显式开始麦克风采集才可弹授权框。设备启动及自动重建只读检查权限。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use cidre::cat;
use cidre::core_audio as ca;

use super::resample::ResampleStage;
use super::{AudioError, AudioSource, Capture, CaptureHandle, SampleChunk, SourceKind};

/// mic 回调队列（同 tap 背压语义）
const MIC_QUEUE_CAP: usize = 64;
/// 64 块单声道缓冲合计 512 KiB。较大的设备回调分块入队，无需扩容。
const MIC_BLOCK_FRAMES: usize = 2048;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(3);

extern "C" {
    fn ls_mic_status() -> i32;
    fn ls_mic_request() -> i32;
}

/// 与日历相同的只读授权状态。此入口不会请求权限或访问音频设备。
pub(crate) fn access_status() -> i32 {
    unsafe { ls_mic_status() }
}

fn check_access(status: i32) -> Result<(), AudioError> {
    let hint = match status {
        0 => return Ok(()),
        1 => "尚未授权麦克风。请选择麦克风并点击开始。",
        2 => "请在「系统设置 → 隐私与安全性 → 麦克风」中允许 VoxPerch，再点击开始。",
        3 => "此 Mac 限制了麦克风访问，请检查屏幕使用时间限制或联系设备管理员。",
        5 => "等待麦克风授权超时。请在系统提示中选择允许，再点击开始。",
        _ => "无法确认麦克风权限，请检查系统设置后重试。",
    };
    Err(AudioError::MicAccess(hint.into()))
}

fn authorize_start(status: i32, request: impl FnOnce() -> i32) -> Result<(), String> {
    let result = if status == 1 { request() } else { status };
    check_access(result).map_err(|e| format!("{}|{}", e.code(), e.user_hint()))
}

/// 仅由用户开始或主动切换到麦克风的命令在工作线程调用。
pub(crate) fn request_access_for_start() -> Result<(), String> {
    authorize_start(access_status(), || unsafe { ls_mic_request() })
}

struct MicCallbackState {
    stop: Arc<AtomicBool>,
    tx: mpsc::SyncSender<SampleChunk>,
    free: mpsc::Receiver<SampleChunk>,
}

extern "C" fn mic_io_proc(
    _device: ca::Device,
    _now: &cat::AudioTimeStamp,
    input: &cat::AudioBufList<1>,
    _it: &cat::AudioTimeStamp,
    _out: &mut cat::AudioBufList<0>,
    _ot: &cat::AudioTimeStamp,
    client_data: Option<&mut MicCallbackState>,
) -> cidre::os::Status {
    let Some(state) = client_data else {
        return cidre::os::Status::NO_ERR;
    };
    if state.stop.load(Ordering::Acquire) || input.number_buffers == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let b = &input.buffers[0];
    if b.data.is_null() || b.data_bytes_size == 0 || b.data_bytes_size % 4 != 0 {
        return cidre::os::Status::NO_ERR;
    }
    let n = (b.data_bytes_size / 4) as usize;
    // 分离声道时一个 buffer 只包含一个通道，不能按设备总声道数分块。
    let ch = b.number_channels.max(1) as usize;
    if n % ch != 0 {
        return cidre::os::Status::NO_ERR;
    }
    let samples = unsafe { std::slice::from_raw_parts(b.data as *const f32, n) };
    for block in samples.chunks(MIC_BLOCK_FRAMES * ch) {
        // 所有缓冲都在队列或重采样线程中时，跳过本次剩余输入，不等待也不下混。
        let Ok(mut mono) = state.free.try_recv() else {
            break;
        };
        mono.clear();
        if ch == 1 {
            mono.extend_from_slice(block);
        } else {
            for frame in block.chunks_exact(ch) {
                mono.push(frame.iter().sum::<f32>() / ch as f32);
            }
        }
        if state.tx.try_send(mono).is_err() {
            break;
        }
    }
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
    if !src_rate.is_finite() || src_rate < 1.0 {
        let _ = ready_tx.send(Err(AudioError::DeviceStart("mic 采样率无效".into())));
        return;
    }
    log::info!("mic input: rate={src_rate} ch={channels}");

    // ---- 2. 通道 ----
    let (raw_tx, raw_rx) = mpsc::sync_channel::<SampleChunk>(MIC_QUEUE_CAP);
    let (recycle, free) = mpsc::sync_channel(MIC_QUEUE_CAP);
    for _ in 0..MIC_QUEUE_CAP {
        let _ = recycle.try_send(Vec::with_capacity(MIC_BLOCK_FRAMES));
    }
    let registration = match super::io::Registration::new(
        device,
        mic_io_proc,
        MicCallbackState {
            stop: Arc::clone(&stop),
            tx: raw_tx,
            free,
        },
    ) {
        Ok(registration) => registration,
        Err(e) => {
            let _ = ready_tx.send(Err(AudioError::DeviceStart(format!(
                "create io proc: {e:?}"
            ))));
            return;
        }
    };

    // ---- 3. 启动 IO + 就绪握手 ----
    if stop.load(Ordering::Acquire) {
        return;
    }
    let started = match registration.start() {
        Ok(s) => s,
        Err(e) => {
            let _ = ready_tx.send(Err(AudioError::DeviceStart(format!("device start: {e:?}"))));
            return;
        }
    };
    if ready_tx.send(Ok(src_rate)).is_err() {
        return;
    }

    // ---- 4. 运行循环 ----
    let mut stage = ResampleStage::new(src_rate as usize, super::TARGET_RATE);
    while !stop.load(Ordering::Acquire) {
        match raw_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => {
                let result = stage.process(&chunk);
                let _ = recycle.try_send(chunk);
                match result {
                    Ok(resampled) => {
                        if !resampled.is_empty() && out_tx.send(resampled).is_err() {
                            break;
                        }
                    }
                    Err(e) => log::warn!("mic resample error: {e}"),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // ---- 5. 逆序销毁（本线程 = 创建线程）----
    drop(started); // AudioDeviceStop（Device 为 Copy 句柄，无独立销毁语义）
    drop(registration);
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
            .is_some_and(|f| !f.load(Ordering::Acquire))
        {
            return Err(AudioError::DeviceStart("already running".into()));
        }

        // 当前授权可能已撤回。后台重启在此直接失败，不能再次询问用户。
        check_access(access_status())?;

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
    use super::*;

    #[test]
    fn mic_access_only_prompts_when_undecided_and_explicitly_started() {
        for status in [0, 2, 3, 4, 99] {
            let result = authorize_start(status, || panic!("已有决定或状态未知时不能请求授权"));
            assert_eq!(result.is_ok(), status == 0);
        }
        assert!(authorize_start(1, || 0).is_ok());
        for (status, hint) in [
            (1, "尚未授权"),
            (2, "隐私与安全性"),
            (3, "限制"),
            (4, "无法确认"),
            (5, "超时"),
        ] {
            let error = authorize_start(1, || status).unwrap_err();
            assert!(error.starts_with("mic-access|"));
            assert!(error.contains(hint));
            assert_eq!(check_access(status).unwrap_err().code(), "mic-access");
        }
    }

    #[test]
    fn mic_callback_reuses_storage_for_mono_and_interleaved_blocks() {
        let (tx, rx) = mpsc::sync_channel(2);
        let (recycle, free) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let mut state = MicCallbackState {
            stop: stop.clone(),
            tx,
            free,
        };
        let mut send = |pcm: &mut [f32], channels| {
            let input = cat::AudioBufList {
                number_buffers: 1,
                buffers: [cat::AudioBuf {
                    number_channels: channels,
                    data_bytes_size: std::mem::size_of_val(pcm) as u32,
                    data: pcm.as_mut_ptr().cast(),
                }],
            };
            let mut output = cat::AudioBufList {
                number_buffers: 0,
                buffers: [],
            };
            let ts = cat::AudioTimeStamp::invalid();
            assert!(mic_io_proc(
                ca::Device(ca::Obj(1)),
                &ts,
                &input,
                &ts,
                &mut output,
                &ts,
                Some(&mut state)
            )
            .is_ok());
        };
        let storage = Vec::with_capacity(MIC_BLOCK_FRAMES);
        let ptr = storage.as_ptr();
        recycle.try_send(storage).unwrap();
        recycle
            .try_send(Vec::with_capacity(MIC_BLOCK_FRAMES))
            .unwrap();
        send(&mut [0.5; 3], 2); // 不完整的立体声帧
        assert!(rx.try_recv().is_err());
        let mut stereo = [0.75, -0.25].repeat(MIC_BLOCK_FRAMES + 7);
        send(&mut stereo, 2);
        let first = rx.try_recv().unwrap();
        assert_eq!(first.as_ptr(), ptr);
        assert_eq!(first, [0.25; MIC_BLOCK_FRAMES]);
        let second = rx.try_recv().unwrap();
        assert_eq!(second, [0.25; 7]);

        // 工作线程持有全部块时不得临时分配。归还一块后，单声道也复用同一块。
        send(&mut [0.5; 32], 1);
        assert!(rx.try_recv().is_err());
        recycle.try_send(first).unwrap();
        send(&mut [-0.5; 16], 1);
        let mono = rx.try_recv().unwrap();
        assert_eq!(mono.as_ptr(), ptr);
        assert_eq!(mono, [-0.5; 16]);
        recycle.try_send(mono).unwrap();
        stop.store(true, Ordering::Release);
        send(&mut [1.0; 32], 1);
        assert!(rx.try_recv().is_err());
    }
}
