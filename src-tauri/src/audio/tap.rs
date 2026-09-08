//! CoreAudio Process Tap 捕获（macOS 14.2+，主链路，零 TCC 弹窗）。
//!
//! 链路（PoC 验证通过，见 iteration-log Run #2）：
//! mono global tap → tap-only private aggregate → IO 回调 →
//! rubato 重采样 48k→16k → channel 送下游。
//!
//! ## 线程模型（关键设计）
//! CoreAudio HAL 对象有创建线程亲和性（aggregate/tap 的销毁与 IO 启停
//! 应在创建线程执行，同类产品 hyprnote/pluely 均如此）。因此本实现的
//! **全部 CoreAudio 生命周期（创建 → 启动 → 运行 → 停止 → 销毁）都在
//! 独占的捕获线程内完成**，start() 只负责拉起线程并等待就绪握手：
//! - start()：拉线程 + 等就绪信号（带超时）
//! - 捕获线程：建 tap/aggregate/IO → 运行循环（重采样+转发）→ 退出时逆序销毁
//! - stop()：置 stop 标志 → 线程自然退出（Stop 设备 → 销毁 aggregate → 销毁 tap）
//!
//! cidre Drop 语义（自动执行逆序销毁）：
//! - `StartedDevice` Drop → `AudioDeviceStop`
//! - `AggregateDevice` Drop → `AudioHardwareDestroyAggregateDevice`
//! - `TapGuard` Drop → `AudioHardwareDestroyProcessTap`

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use cidre::core_audio::aggregate_device_keys as agg_keys;
use cidre::core_audio as ca;
use cidre::{cat, cf, ns};

use super::resample::ResampleStage;
use super::{AudioError, AudioSource, Capture, CaptureHandle, SampleChunk, SourceKind};

/// IO 回调与捕获线程间的块队列上限（背压：满则丢块，D4 延迟优先）
const CALLBACK_QUEUE_CAP: usize = 64;
/// 单块最大帧数（48kHz 下约 341ms，防异常大块）
const CALLBACK_CHUNK_MAX_FRAMES: usize = 16_384;
/// start() 等待捕获线程就绪的超时
const STARTUP_TIMEOUT: Duration = Duration::from_secs(3);

/// IO 回调共享状态（回调线程只做拷贝+入队，绝不做重活）
struct CallbackState {
    /// 停止标志（true 后回调直接返回）
    stop: Arc<AtomicBool>,
    /// 原始 PCM 块队列（回调 → 捕获线程）
    tx: mpsc::SyncSender<SampleChunk>,
    /// 累计原始帧数（日志）
    frames: Arc<AtomicU64>,
}

/// IO 回调：extern "C" 必须（cidre DeviceIoProc 签名）
extern "C" fn tap_io_proc(
    _device: ca::Device,
    _now: &cat::AudioTimeStamp,
    input: &cat::AudioBufList<1>,
    _it: &cat::AudioTimeStamp,
    _out: &mut cat::AudioBufList<1>,
    _ot: &cat::AudioTimeStamp,
    client_data: Option<&mut std::ffi::c_void>,
) -> cidre::os::Status {
    let Some(state) = client_data.map(|p| unsafe {
        &*((p as *mut std::ffi::c_void).cast::<CallbackState>())
    }) else {
        return cidre::os::Status::NO_ERR;
    };
    if state.stop.load(Ordering::Acquire) {
        return cidre::os::Status::NO_ERR;
    }
    if input.number_buffers == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let b = &input.buffers[0];
    if b.data.is_null() || b.data_bytes_size == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let n = (b.data_bytes_size / 4) as usize; // f32 = 4 bytes
    if n == 0 || n > CALLBACK_CHUNK_MAX_FRAMES {
        return cidre::os::Status::NO_ERR;
    }
    let samples =
        unsafe { std::slice::from_raw_parts(b.data as *const f32, n) }.to_vec();
    state.frames.fetch_add(n as u64, Ordering::Relaxed);
    // 满则丢块（延迟优先；丢弃量由 frames 计数与下游帧数差值可推）
    let _ = state.tx.try_send(samples);
    cidre::os::Status::NO_ERR
}

/// 捕获线程内构建完整 tap 链（全部生命周期在本线程，见模块注释）
fn run_tap_lifecycle(
    stop: Arc<AtomicBool>,
    out_tx: mpsc::Sender<SampleChunk>,
    ready_tx: mpsc::Sender<Result<f64, AudioError>>,
) {
    // ---- 1. mono global tap（排除空列表 = 捕获全部进程输出）----
    let tap_desc = ca::TapDesc::with_mono_global_tap_excluding_processes(&ns::Array::new());
    let tap = match tap_desc.create_process_tap() {
        Ok(t) => t,
        Err(e) => {
            let _ = ready_tx.send(Err(map_os_err(AudioError::TapCreate)(e)));
            return;
        }
    };
    let tap_uid = match tap.uid() {
        Ok(u) => u,
        Err(e) => {
            let _ = ready_tx.send(Err(map_os_err(AudioError::TapCreate)(e)));
            return;
        }
    };

    // ---- 2. tap-only 私有 aggregate（最简组合，PoC 已验证）----
    // owned CF 值先 retain 成 R<cf::Type> 防悬垂（with_keys_values 借用期短于字典）
    let name_str = cf::str!(c"Live Subtitles Tap").retained();
    let agg_uid = cf::Uuid::new().to_cf_string();
    let private_num = cf::Number::from_i32(1);
    let tap_dict = cf::DictionaryOf::<cf::String, cf::Type>::with_keys_values(
        &[agg_keys::uid()],
        &[tap_uid.as_type_ref()],
    );
    let tap_arr = cf::ArrayOf::<cf::Type>::from_slice(&[tap_dict.as_type_ref()]);
    let owned: Vec<cidre::arc::R<cf::Type>> = vec![
        unsafe { cf::Type::retain::<cf::Type>(private_num.as_type_ref()) },
        unsafe { cf::Type::retain::<cf::Type>(tap_arr.as_type_ref()) },
        unsafe { cf::Type::retain::<cf::Type>(name_str.as_type_ref()) },
        unsafe { cf::Type::retain::<cf::Type>(agg_uid.as_type_ref()) },
    ];
    let keys = [
        agg_keys::is_private(),
        agg_keys::tap_list(),
        agg_keys::name(),
        agg_keys::uid(),
    ];
    let mut fk = [agg_keys::is_private(); 4];
    let mut fv: [&cf::Type; 4] = [cf::Boolean::value_true().as_type_ref(); 4];
    for i in 0..4 {
        fk[i] = keys[i];
        fv[i] = owned[i].as_ref();
    }
    let agg_desc = cf::DictionaryOf::<cf::String, cf::Type>::with_keys_values(&fk, &fv);
    let agg = match ca::AggregateDevice::with_desc(&agg_desc) {
        Ok(a) => a,
        Err(e) => {
            let _ = ready_tx.send(Err(map_os_err(AudioError::AggregateCreate)(e)));
            return; // tap Drop 自动销毁
        }
    };

    // ---- 3. 输入格式探明（采样率送重采样器；PoC 实测 48kHz/f32/mono）----
    let asbd = match agg.input_asbd() {
        Ok(a) => a,
        Err(e) => {
            let _ = ready_tx.send(Err(map_os_err(AudioError::DeviceStart)(e)));
            return;
        }
    };
    let src_rate = asbd.sample_rate;
    if src_rate <= 0.0 {
        let _ = ready_tx.send(Err(AudioError::DeviceStart(
            "aggregate 输入采样率无效".into(),
        )));
        return;
    }
    log::info!(
        "tap aggregate input: rate={src_rate} ch={} bytes/frame={} float={}",
        asbd.channels_per_frame,
        asbd.bytes_per_frame,
        asbd.format_flags.0 & cat::AudioFormatFlags::IS_FLOAT.0 != 0
    );

    // ---- 4. 通道（回调 → 本线程 → 下游）----
    let (raw_tx, raw_rx) = mpsc::sync_channel::<SampleChunk>(CALLBACK_QUEUE_CAP);
    let frames_total = Arc::new(AtomicU64::new(0));

    let cb_state = Box::new(CallbackState {
        stop: Arc::clone(&stop),
        tx: raw_tx,
        frames: Arc::clone(&frames_total),
    });
    let cb_ptr = Box::into_raw(cb_state);

    let proc_id = match agg.create_io_proc_id::<1, 1, std::ffi::c_void>(
        tap_io_proc,
        Some(unsafe { &mut *(cb_ptr as *mut std::ffi::c_void) }),
    ) {
        Ok(p) => p,
        Err(e) => {
            unsafe { drop(Box::from_raw(cb_ptr)); }
            let _ = ready_tx.send(Err(map_os_err(AudioError::DeviceStart)(e)));
            return;
        }
    };

    // ---- 5. 启动 IO（就绪握手在此之后）----
    let started = match ca::device_start(&agg, Some(proc_id)) {
        Ok(s) => s,
        Err(e) => {
            unsafe { drop(Box::from_raw(cb_ptr)); }
            let _ = ready_tx.send(Err(map_os_err(AudioError::DeviceStart)(e)));
            return; // io_proc 未创建成功时 agg Drop 自动清理；proc_id 泄漏由进程回收
        }
    };

    // 就绪：采样率回传 start()
    if ready_tx.send(Ok(src_rate)).is_err() {
        // start() 已放弃（超时/取消）：走正常退出路径清理
    }

    // ---- 6. 运行循环：重采样 + 转发 ----
    let mut stage = ResampleStage::new(src_rate as usize, super::TARGET_RATE);
    while !stop.load(Ordering::Acquire) {
        match raw_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => match stage.process(&chunk) {
                Ok(resampled) => {
                    if out_tx.send(resampled).is_err() {
                        break; // 下游已关闭
                    }
                }
                Err(e) => log::warn!("resample error: {e}"),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // ---- 7. 逆序销毁（本线程 = 创建线程，满足 HAL 线程亲和性）----
    drop(started); // AudioDeviceStop
    drop(agg); // AudioHardwareDestroyAggregateDevice
    drop(tap); // AudioHardwareDestroyProcessTap
    unsafe { drop(Box::from_raw(cb_ptr)); }
    log::info!(
        "tap capture thread exit: frames={}",
        frames_total.load(Ordering::Relaxed)
    );
}

/// Process Tap 捕获源
pub struct ProcessTapSource {
    running: Option<Arc<AtomicBool>>,
}

impl ProcessTapSource {
    pub fn new() -> Self {
        Self { running: None }
    }
}

impl Default for ProcessTapSource {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for ProcessTapSource {
    fn kind(&self) -> SourceKind {
        SourceKind::System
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
            .name("ls-tap-capture".into())
            .spawn(move || run_tap_lifecycle(thread_stop, out_tx, ready_tx))
            .map_err(|e| AudioError::DeviceStart(format!("spawn capture thread: {e}")))?;

        // 就绪握手（超时 = 设备链构建卡死，放弃并请求停止）
        let src_rate = match ready_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(rate)) => rate,
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                stop.store(true, Ordering::Release);
                return Err(AudioError::DeviceStart(
                    "捕获线程就绪超时（tap/aggregate 构建异常）".into(),
                ));
            }
        };
        log::info!("tap source started: src_rate={src_rate}");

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

fn map_os_err(ctor: fn(String) -> AudioError) -> impl Fn(cidre::os::Error) -> AudioError {
    move |e: cidre::os::Error| {
        // os::Status 无 Display，用 Debug（含 fourcc 与 osstatus.com 链接）
        ctor(format!("os error {e:?}"))
    }
}

#[cfg(test)]
mod tests {
    // 常量约束编译期自检（clippy assertions_on_constants 建议：匿名常量上下文）
    const _: () = assert!(super::CALLBACK_QUEUE_CAP >= 16);

    #[test]
    fn chunk_cap_sane() {
        // 48kHz 下 16384 帧 ≈ 341ms，覆盖 CoreAudio 异常大块
        assert_eq!(super::CALLBACK_CHUNK_MAX_FRAMES, 16_384);
    }
}
