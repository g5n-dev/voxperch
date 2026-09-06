//! 系统 Speech 引擎（T02.5）：调 Swift 桥（swift/SpeechAsrBridge.swift），
//! partial/final 双通道分发、final 后会话续接、55s 上限自动重建、语言能力枚举。
//!
//! 线程模型：
//! - 管道线程：append_audio / tick / start_session / stop
//! - Speech 框架线程：trampoline 回调 → 立即转发 AsrSink（轻量、线程安全）
//!
//! 会话续接（关键）：SFSpeechAudioBufferRecognitionRequest 在 isFinal 后 task
//! 即结束，后续 append 无效——final 回调置 final_seen 标志，管道线程下一轮
//! tick 重建会话。55s 无 final 防御性重建（Speech 长会话 1100 错误规避）。

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::asr::{AsrError, AsrMode, AsrSink};

// ===== Swift 桥 C ABI（SpeechAsrBridge.swift @_cdecl 导出）=====

type LsTextCallback = unsafe extern "C" fn(i32, *const c_char, *mut c_void);
type LsErrorCallback = unsafe extern "C" fn(i32, *const c_char, *mut c_void);

unsafe extern "C" {
    fn ls_asr_authorization_status() -> i32;
    fn ls_asr_request_authorization();
    fn ls_asr_wait_authorization(wait_secs: f64) -> i32;
    fn ls_asr_locale_list_json() -> *mut c_char;
    fn ls_asr_locale_ondevice(locale_id: *const c_char) -> i32;
    fn ls_asr_start(
        locale_id: *const c_char,
        on_device_only: bool,
        on_text: LsTextCallback,
        on_error: LsErrorCallback,
        ctx: *mut c_void,
    ) -> i32;
    fn ls_asr_append_audio(samples: *const f32, count: i64);
    fn ls_asr_stop();
    fn free(p: *mut c_char);
}

// ===== 授权状态（SFSpeechRecognizerAuthorizationStatus raw: 0/1/2/3）=====

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStatus {
    NotDetermined,
    Denied,
    Restricted,
    Authorized,
}

impl AuthStatus {
    fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(AuthStatus::NotDetermined),
            1 => Some(AuthStatus::Denied),
            2 => Some(AuthStatus::Restricted),
            3 => Some(AuthStatus::Authorized),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AuthStatus::NotDetermined => "notDetermined",
            AuthStatus::Denied => "denied",
            AuthStatus::Restricted => "restricted",
            AuthStatus::Authorized => "authorized",
        }
    }
}

/// 同步查询授权状态（不弹窗）
pub fn authorization_status() -> AuthStatus {
    let raw = unsafe { ls_asr_authorization_status() };
    AuthStatus::from_raw(raw).unwrap_or(AuthStatus::NotDetermined)
}

/// 请求 TCC 授权（弹系统弹窗），阻塞等待最多 timeout
pub fn request_authorization_wait(timeout: Duration) -> Result<AuthStatus, AsrError> {
    unsafe { ls_asr_request_authorization() };
    let raw = unsafe { ls_asr_wait_authorization(timeout.as_secs_f64()) };
    match AuthStatus::from_raw(raw) {
        Some(AuthStatus::Authorized) => Ok(AuthStatus::Authorized),
        Some(_) => Err(AsrError::NotAuthorized(raw)),
        None => Err(AsrError::UnknownCode(raw)),
    }
}

// ===== 语言能力枚举 =====

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LocaleCapability {
    pub id: String,
    #[serde(rename = "onDevice")]
    pub on_device: bool,
}

/// 枚举全部 supported locales 的本机识别能力（Swift 侧进程级缓存）
pub fn locale_capabilities() -> Vec<LocaleCapability> {
    unsafe {
        let ptr = ls_asr_locale_list_json();
        if ptr.is_null() {
            return vec![];
        }
        let json = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        free(ptr);
        serde_json::from_str(&json).unwrap_or_default()
    }
}

/// 查询单语言是否支持本机识别（None = locale 不受系统支持）
pub fn locale_ondevice(locale_id: &str) -> Option<bool> {
    let c = CString::new(locale_id).ok()?;
    match unsafe { ls_asr_locale_ondevice(c.as_ptr()) } {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

// ===== 回调上下文（Swift ctx 裸指针指向的堆对象；引擎 Drop 时释放）=====

struct CtxBox {
    sink: Arc<dyn AsrSink>,
    /// final 已到达（管道线程消费后清零并重建会话）
    final_seen: Arc<AtomicBool>,
}

unsafe extern "C" fn trampoline_text(kind: i32, text: *const c_char, ctx: *mut c_void) {
    if text.is_null() || ctx.is_null() {
        return;
    }
    let cbx = &*(ctx as *const CtxBox);
    let text = CStr::from_ptr(text).to_string_lossy().into_owned();
    if kind == 1 {
        cbx.sink.final_result(&text);
        cbx.final_seen.store(true, Ordering::Release);
    } else {
        cbx.sink.partial(&text);
    }
}

unsafe extern "C" fn trampoline_error(code: i32, detail: *const c_char, ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let cbx = &*(ctx as *const CtxBox);
    let detail = if detail.is_null() {
        String::new()
    } else {
        CStr::from_ptr(detail).to_string_lossy().into_owned()
    };
    let err = match code {
        1 => AsrError::NotAuthorized(1),
        2 => AsrError::UnsupportedLocale(detail),
        3 => AsrError::NotOnDevice(String::new()),
        4 => AsrError::SessionFailed(detail),
        other => AsrError::UnknownCode(other),
    };
    cbx.sink.asr_error(&err);
}

// ===== 引擎 =====

/// Speech 单会话防御上限（55s；kAFAssistantErrorDomain#1100 规避）
const SESSION_CAP: Duration = Duration::from_secs(55);

pub struct SystemSpeechEngine {
    locale: String,
    #[allow(dead_code)] // AsrMode 保留给档位路由（whisper M2）；当前两档都强制本机
    mode: AsrMode,
    sink: Arc<dyn AsrSink>,
    final_seen: Arc<AtomicBool>,
    /// CtxBox 堆指针（Drop 时释放；trampoline 只读借用）
    ctx: *mut CtxBox,
    session_started: Instant,
    stopped: bool,
}

// ctx 裸指针独占于引擎实例（start/stop 串行）；sink 跨线程回调由 AsrSink: Send 约束
unsafe impl Send for SystemSpeechEngine {}

impl SystemSpeechEngine {
    pub fn new(locale: &str, mode: AsrMode, sink: Arc<dyn AsrSink>) -> Self {
        let final_seen = Arc::new(AtomicBool::new(false));
        Self {
            locale: locale.to_string(),
            mode,
            sink: Arc::clone(&sink),
            final_seen,
            ctx: std::ptr::null_mut(),
            session_started: Instant::now(),
            stopped: true,
        }
    }

    /// 分配回调上下文并开首个识别会话
    pub fn start_session(&mut self) -> Result<(), AsrError> {
        if self.ctx.is_null() {
            let cbx = Box::new(CtxBox {
                sink: Arc::clone(&self.sink),
                final_seen: Arc::clone(&self.final_seen),
            });
            self.ctx = Box::into_raw(cbx);
        }
        let c_locale = CString::new(self.locale.clone())
            .map_err(|_| AsrError::UnsupportedLocale(self.locale.clone()))?;
        let rc = unsafe {
            ls_asr_start(
                c_locale.as_ptr(),
                true, // 安全红线：绝不回退服务器识别
                trampoline_text,
                trampoline_error,
                self.ctx as *mut c_void,
            )
        };
        match rc {
            0 => {
                self.stopped = false;
                self.session_started = Instant::now();
                self.final_seen.store(false, Ordering::Release);
                Ok(())
            }
            1 => Err(AsrError::NotAuthorized(unsafe { ls_asr_authorization_status() })),
            2 => Err(AsrError::UnsupportedLocale(self.locale.clone())),
            3 => Err(AsrError::NotOnDevice(self.locale.clone())),
            4 => Err(AsrError::SessionFailed("start failed".into())),
            other => Err(AsrError::UnknownCode(other)),
        }
    }

    /// start_session 失败显式上报（失败路径不经 Swift 回调通道）
    pub fn report_start_error(&self, e: &AsrError) {
        self.sink.asr_error(e);
    }

    /// 灌入音频（f32/16k/mono；管道线程调用）
    pub fn append_audio(&mut self, chunk: &[f32]) {
        if self.stopped || chunk.is_empty() {
            return;
        }
        unsafe { ls_asr_append_audio(chunk.as_ptr(), chunk.len() as i64) };
    }

    /// 会话维护（管道线程周期调用）：final 后续接；55s 上限重建；返回 false = 已停止
    pub fn tick(&mut self) -> bool {
        if self.stopped {
            return false;
        }
        let need_rebuild = self.final_seen.swap(false, Ordering::AcqRel)
            || self.session_started.elapsed() > SESSION_CAP;
        if need_rebuild {
            if self.session_started.elapsed() > SESSION_CAP {
                log::info!("asr: session rebuild (55s cap)");
            }
            unsafe { ls_asr_stop() };
            if let Err(e) = self.start_session() {
                self.sink.asr_error(&e);
                return false;
            }
        }
        true
    }

    /// 停止引擎（幂等）
    pub fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            unsafe { ls_asr_stop() };
        }
    }
}

impl Drop for SystemSpeechEngine {
    fn drop(&mut self) {
        self.stop();
        if !self.ctx.is_null() {
            unsafe { drop(Box::from_raw(self.ctx)) };
            self.ctx = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_status_mapping() {
        assert_eq!(AuthStatus::from_raw(0), Some(AuthStatus::NotDetermined));
        assert_eq!(AuthStatus::from_raw(1), Some(AuthStatus::Denied));
        assert_eq!(AuthStatus::from_raw(2), Some(AuthStatus::Restricted));
        assert_eq!(AuthStatus::from_raw(3), Some(AuthStatus::Authorized));
        assert_eq!(AuthStatus::from_raw(99), None);
        assert_eq!(AuthStatus::Authorized.as_str(), "authorized");
    }
}
