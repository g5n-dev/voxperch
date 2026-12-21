//! Core Audio Process Tap 捕获（macOS 14.2+，首次采集需要系统音频录制许可）。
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
//! - `Registration` Drop → `AudioDeviceDestroyIOProcID`
//! - `AggregateDevice` Drop → `AudioHardwareDestroyAggregateDevice`
//! - `TapGuard` Drop → `AudioHardwareDestroyProcessTap`

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use cidre::core_audio as ca;
use cidre::core_audio::aggregate_device_keys as agg_keys;
use cidre::{cat, cf, ns};

use super::resample::ResampleStage;
use super::{AudioError, AudioSource, Capture, CaptureHandle, SampleChunk, SourceKind};

/// IO 回调与捕获线程间的块队列上限（背压：满则丢块，D4 延迟优先）
const CALLBACK_QUEUE_CAP: usize = 64;
/// 单块最大帧数（48kHz 下约 341ms，防异常大块）
const CALLBACK_CHUNK_MAX_FRAMES: usize = 16_384;
/// 首次启动可能需要等待用户确认系统音频录制权限。
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const ROUTE_CHECK_INTERVAL: Duration = Duration::from_millis(750);

fn default_output() -> Option<ca::Device> {
    ca::System::default_output_device()
        .ok()
        .filter(|device| !device.is_unknown())
}

/// 只读查询系统默认输出。全局 tap 仍覆盖所有进程的输出，不绑定某个设备。
pub fn default_output_name() -> Option<String> {
    default_output()?.name().ok().map(|name| name.to_string())
}

/// IO 回调共享状态（回调线程只做拷贝+入队，绝不做重活）
struct CallbackState {
    /// 停止标志（true 后回调直接返回）
    stop: Arc<AtomicBool>,
    /// 原始 PCM 块队列（回调 → 捕获线程）
    tx: mpsc::SyncSender<SampleChunk>,
    /// 非实时线程预先分配、消费后归还，回调内不分配 PCM 内存。
    free: mpsc::Receiver<SampleChunk>,
    /// 累计原始帧数（日志）
    frames: Arc<AtomicU64>,
}

/// IO 回调：extern "C" 必须（cidre DeviceIoProc 签名）
extern "C" fn tap_io_proc(
    _device: ca::Device,
    _now: &cat::AudioTimeStamp,
    input: &cat::AudioBufList<1>,
    _it: &cat::AudioTimeStamp,
    _out: &mut cat::AudioBufList<0>,
    _ot: &cat::AudioTimeStamp,
    client_data: Option<&mut CallbackState>,
) -> cidre::os::Status {
    let Some(state) = client_data else {
        return cidre::os::Status::NO_ERR;
    };
    if state.stop.load(Ordering::Acquire) {
        return cidre::os::Status::NO_ERR;
    }
    if input.number_buffers == 0 {
        return cidre::os::Status::NO_ERR;
    }
    let b = &input.buffers[0];
    if b.data.is_null() || b.number_channels != 1 || b.data_bytes_size % 4 != 0 {
        return cidre::os::Status::NO_ERR;
    }
    let n = (b.data_bytes_size / 4) as usize; // f32 = 4 bytes
    if n == 0 || n > CALLBACK_CHUNK_MAX_FRAMES {
        return cidre::os::Status::NO_ERR;
    }
    state.frames.fetch_add(n as u64, Ordering::Relaxed);
    // 所有块都在排队时丢弃本次输入，不能阻塞 Core Audio 实时回调。
    if let Ok(mut samples) = state.free.try_recv() {
        samples.clear();
        samples.extend_from_slice(unsafe { std::slice::from_raw_parts(b.data as *const f32, n) });
        let _ = state.tx.try_send(samples);
    }
    cidre::os::Status::NO_ERR
}

/// 捕获线程内构建完整 tap 链（全部生命周期在本线程，见模块注释）
fn run_tap_lifecycle(
    stop: Arc<AtomicBool>,
    out_tx: mpsc::Sender<SampleChunk>,
    ready_tx: mpsc::Sender<Result<f64, AudioError>>,
) {
    let mut ready = Some(ready_tx);
    let mut retries = 0;
    while !stop.load(Ordering::Acquire) {
        match run_tap_stream(&stop, &out_tx, &mut ready) {
            Ok(StreamExit::Stop) => break,
            Ok(StreamExit::RouteChanged) => {
                log::info!("system output changed, reopening audio tap");
                retries = 0;
            }
            Err(error) => {
                if let Some(tx) = ready.take() {
                    let _ = tx.send(Err(error));
                    break;
                }
                // 路由切换期间，新设备可能尚未就绪。在当前采集线程中有限重试。
                log::warn!("reopen audio tap failed: {error}");
                if retries >= 3 {
                    break;
                }
                retries += 1;
                thread::sleep(Duration::from_millis(300));
            }
        }
    }
    stop.store(true, Ordering::Release);
}

enum StreamExit {
    Stop,
    RouteChanged,
}

fn route_changed(
    previous: Option<ca::Device>,
    current: Option<ca::Device>,
    rate: f64,
    current_rate: Option<f64>,
) -> bool {
    // 切换瞬间可能短暂没有输出设备，不因一次 HAL 查询失败就拆掉仍在工作的 tap。
    (current.is_some() && current != previous)
        || current_rate.is_some_and(|r| r.is_finite() && r > 0.0 && (r - rate).abs() >= 1.0)
}

fn tap_rate(format: cat::AudioStreamBasicDesc) -> Result<f64, AudioError> {
    if !format.is_common_f32()
        || format.channels_per_frame != 1
        || !format.sample_rate.is_finite()
        || format.sample_rate < 1.0
    {
        return Err(AudioError::DeviceStart(format!(
            "不支持的系统音频格式 {format:?}"
        )));
    }
    Ok(format.sample_rate)
}

fn run_tap_stream(
    stop: &Arc<AtomicBool>,
    out_tx: &mpsc::Sender<SampleChunk>,
    ready: &mut Option<mpsc::Sender<Result<f64, AudioError>>>,
) -> Result<StreamExit, AudioError> {
    let initial_output = default_output();
    // ---- 1. mono global tap（排除空列表 = 捕获全部进程输出）----
    let mut tap_desc = ca::TapDesc::with_mono_global_tap_excluding_processes(&ns::Array::new());
    tap_desc.set_private(true);
    tap_desc.set_mute_behavior(ca::TapMuteBehavior::Unmuted);
    let tap = tap_desc
        .create_process_tap()
        .map_err(map_os_err(AudioError::TapCreate))?;
    let tap_uid = tap.uid().map_err(map_os_err(AudioError::TapCreate))?;
    if stop.load(Ordering::Acquire) {
        return Ok(StreamExit::Stop);
    }

    // ---- 2. tap-only 私有 aggregate（最简组合，PoC 已验证）----
    // owned CF 值先 retain 成 R<cf::Type> 防悬垂（with_keys_values 借用期短于字典）
    let name_str = cf::str!(c"VoxPerch Tap").retained();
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
    let agg = ca::AggregateDevice::with_desc(&agg_desc)
        .map_err(map_os_err(AudioError::AggregateCreate))?;

    // 回调会将原始字节解释为 f32，先核验实际输入格式。
    let asbd = agg
        .input_asbd()
        .map_err(map_os_err(AudioError::DeviceStart))?;
    let src_rate = tap_rate(asbd)?;
    let mut stage = ResampleStage::new(src_rate.round() as usize, super::TARGET_RATE);
    let (raw_tx, raw_rx) = mpsc::sync_channel::<SampleChunk>(CALLBACK_QUEUE_CAP);
    let (recycle, free) = mpsc::sync_channel(CALLBACK_QUEUE_CAP);
    for _ in 0..CALLBACK_QUEUE_CAP {
        let _ = recycle.try_send(Vec::with_capacity(CALLBACK_CHUNK_MAX_FRAMES));
    }
    let frames_total = Arc::new(AtomicU64::new(0));
    let registration = super::io::Registration::new(
        *agg,
        tap_io_proc,
        CallbackState {
            stop: Arc::clone(stop),
            tx: raw_tx,
            free,
            frames: Arc::clone(&frames_total),
        },
    )
    .map_err(map_os_err(AudioError::DeviceStart))?;

    if stop.load(Ordering::Acquire) {
        return Ok(StreamExit::Stop);
    }
    let _started = registration
        .start()
        .map_err(map_os_err(AudioError::DeviceStart))?;
    if let Some(tx) = ready.take() {
        if tx.send(Ok(src_rate)).is_err() {
            return Ok(StreamExit::Stop);
        }
    }
    log::info!("tap aggregate input: rate={src_rate} ch=1 format=f32");

    let mut last_check = Instant::now();
    while !stop.load(Ordering::Acquire) {
        // 保持下游通道和当前识别会话，设备切换时只重建音频采集部分。
        if last_check.elapsed() >= ROUTE_CHECK_INTERVAL {
            let rate = agg.input_asbd().ok().map(|desc| desc.sample_rate);
            if route_changed(initial_output, default_output(), src_rate, rate) {
                return Ok(StreamExit::RouteChanged);
            }
            last_check = Instant::now();
        }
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
                    Err(e) => log::warn!("resample error: {e}"),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    log::info!(
        "tap capture thread exit: frames={}",
        frames_total.load(Ordering::Relaxed)
    );
    // 本线程内逆序销毁：设备停机 → 注销 IO 回调 → 销毁 aggregate → 销毁 tap。
    Ok(StreamExit::Stop)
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
            .is_some_and(|f| !f.load(Ordering::Acquire))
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
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(AudioError::DeviceStart("系统音频采集线程已退出".into()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                stop.store(true, Ordering::Release);
                return Err(AudioError::DeviceStart(
                    "等待系统音频超时，请确认系统音频录制授权后重试".into(),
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
    use super::*;

    #[test]
    fn callback_reuses_buffers_and_respects_stop_and_backpressure() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (recycle, free) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let mut state = CallbackState {
            stop: stop.clone(),
            tx,
            free,
            frames: Arc::new(AtomicU64::new(0)),
        };
        let storage = Vec::<f32>::with_capacity(CALLBACK_CHUNK_MAX_FRAMES);
        let ptr = storage.as_ptr();
        recycle.try_send(storage).unwrap();
        let mut send = |pcm: &mut [f32]| {
            let input = cat::AudioBufList {
                number_buffers: 1,
                buffers: [cat::AudioBuf {
                    number_channels: 1,
                    data_bytes_size: std::mem::size_of_val(pcm) as u32,
                    data: pcm.as_mut_ptr().cast(),
                }],
            };
            let mut output = cat::AudioBufList {
                number_buffers: 0,
                buffers: [],
            };
            let ts = cat::AudioTimeStamp::invalid();
            assert!(tap_io_proc(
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
        send(&mut [0.5; 1024]);
        let first = rx.try_recv().unwrap();
        assert_eq!(first.as_ptr(), ptr);
        assert_eq!(first, [0.5; 1024]);
        send(&mut [0.3; 512]); // 缓冲区未归还，丢弃该块
        assert!(rx.try_recv().is_err());
        recycle.try_send(first).unwrap();
        send(&mut [-0.25; 64]);
        let second = rx.try_recv().unwrap();
        assert_eq!(second.as_ptr(), ptr);
        assert_eq!(second, [-0.25; 64]);
        recycle.try_send(second).unwrap();
        stop.store(true, Ordering::Release);
        send(&mut [0.5; 128]);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn output_changes_and_rate_changes_reopen_the_stream() {
        let a = Some(ca::Device(ca::Obj(1)));
        let b = Some(ca::Device(ca::Obj(2)));
        assert!(route_changed(a, b, 48_000.0, Some(48_000.0)));
        assert!(route_changed(a, a, 48_000.0, Some(44_100.0)));
        assert!(!route_changed(a, a, 48_000.0, Some(48_000.0)));
        assert!(!route_changed(a, None, 48_000.0, None));
        assert!(!route_changed(a, a, 48_000.0, Some(0.0)));
    }

    #[test]
    fn tap_accepts_only_valid_mono_float_pcm() {
        let format = cat::AudioStreamBasicDesc::common_f32(44_100.0, 1, true);
        assert_eq!(tap_rate(format).unwrap(), 44_100.0);
        assert!(tap_rate(cat::AudioStreamBasicDesc::common_f32(48_000.0, 2, false)).is_err());
        assert!(tap_rate(cat::AudioStreamBasicDesc {
            bits_per_channel: 16,
            ..format
        })
        .is_err());
        assert!(tap_rate(cat::AudioStreamBasicDesc {
            sample_rate: f64::NAN,
            ..format
        })
        .is_err());
    }

    // 常量约束编译期自检（clippy assertions_on_constants 建议：匿名常量上下文）
    const _: () = assert!(super::CALLBACK_QUEUE_CAP >= 16);

    #[test]
    fn chunk_cap_sane() {
        // 48kHz 下 16384 帧 ≈ 341ms，覆盖 CoreAudio 异常大块
        assert_eq!(super::CALLBACK_CHUNK_MAX_FRAMES, 16_384);
    }
}
