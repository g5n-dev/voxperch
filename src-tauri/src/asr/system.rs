//! macOS 本机识别。SpeechAnalyzer 的一句定稿不会终止会话，旧版
//! SFSpeechRecognizer 则必须在 final 后续接。两种路径都禁止服务器识别。
//! Rust 管道线程串行拥有会话句柄，Swift 在 stop 返回前断开所有回调。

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
    fn ls_asr_uses_analyzer(locale_id: *const c_char) -> bool;
    fn ls_asr_asset_status(locale_id: *const c_char) -> i32;
    fn ls_asr_prepare(locale_id: *const c_char) -> i32;
    fn ls_asr_start(
        locale_id: *const c_char,
        use_analyzer: bool,
        on_text: LsTextCallback,
        on_error: LsErrorCallback,
        ctx: *mut c_void,
        out_session: *mut *mut c_void,
    ) -> i32;
    fn ls_asr_append_audio(session: *mut c_void, samples: *const f32, count: usize);
    fn ls_asr_stop(session: *mut c_void);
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
    #[serde(rename = "usesAnalyzer")]
    pub uses_analyzer: bool,
}

/// 枚举本机识别和可下载的语言。下载结束时 Swift 会刷新已安装列表。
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

/// 已有 SpeechAnalyzer 本机语言包时无需旧版 SFSpeechRecognizer 授权。
pub fn uses_analyzer(locale_id: &str) -> bool {
    CString::new(locale_id).is_ok_and(|id| unsafe { ls_asr_uses_analyzer(id.as_ptr()) })
}

/// SpeechTranscriber 的资源状态。旧版接口是否也能本机识别由 locale_ondevice 单独返回。
pub fn speech_asset_status(locale: &str) -> &'static str {
    let Ok(id) = CString::new(locale) else {
        return "unsupported";
    };
    match unsafe { ls_asr_asset_status(id.as_ptr()) } {
        0 => "installed",
        1 => "supported",
        2 => "downloading",
        3 => "unsupported",
        _ => "unavailable",
    }
}

fn install_result(code: i32) -> Result<(), String> {
    let hint = match code {
        0 => return Ok(()),
        2 => "正在下载该语言的识别资源，请稍候。",
        3 => "系统暂不提供该语言的识别资源，可以切换到 Whisper。",
        4 => {
            "本机暂时无法下载识别资源，请在「系统设置 → 键盘 → 听写」中检查语言，或切换到 Whisper。"
        }
        6 => "系统为应用预留的语言数量已达上限。请选已安装的语言，或切换到 Whisper。",
        7 => "等待识别资源下载超时。请检查网络和剩余空间，稍后查看语言状态。",
        _ => "识别资源尚未安装。请检查网络和剩余空间，或在「系统设置 → 键盘 → 听写」中检查语言。",
    };
    Err(hint.into())
}

/// 仅通过显式的下载按钮触发。系统负责下载，成功后刷新 asr_status 和 asr_locales。
#[tauri::command]
pub async fn prepare_apple_speech(locale: String) -> Result<(), String> {
    let id = CString::new(locale).map_err(|_| "识别语言无效".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || {
        install_result(unsafe { ls_asr_prepare(id.as_ptr()) })
    })
    .await
    .map_err(|e| e.to_string())?
}

struct CtxBox {
    sink: Arc<dyn AsrSink>,
    continuous: bool,
    final_seen: AtomicBool,
    failed: AtomicBool,
}

impl CtxBox {
    fn needs_restart(&self, elapsed: Duration) -> bool {
        if self.failed.load(Ordering::Acquire) {
            // Limit retry frequency if a system service fails immediately.
            return elapsed >= Duration::from_secs(2);
        }
        !self.continuous && (self.final_seen.load(Ordering::Acquire) || elapsed >= SESSION_CAP)
    }
}

unsafe extern "C" fn trampoline_text(kind: i32, text: *const c_char, ctx: *mut c_void) {
    if text.is_null() || ctx.is_null() {
        return;
    }
    let cbx = &*(ctx as *const CtxBox);
    let text = CStr::from_ptr(text).to_string_lossy().into_owned();
    if kind == 1 {
        if !text.trim().is_empty() {
            cbx.sink.final_result(&text);
        }
        cbx.final_seen.store(true, Ordering::Release);
    } else if !text.trim().is_empty() {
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
    cbx.failed.store(true, Ordering::Release);
}

// ===== 引擎 =====

/// Speech 单会话防御上限（55s；kAFAssistantErrorDomain#1100 规避）
const SESSION_CAP: Duration = Duration::from_secs(55);

pub struct SystemSpeechEngine {
    locale: String,
    ctx: Arc<CtxBox>,
    session: *mut c_void,
    session_started: Instant,
}

impl SystemSpeechEngine {
    pub fn new(locale: &str, _mode: AsrMode, sink: Arc<dyn AsrSink>) -> Self {
        Self {
            locale: locale.to_string(),
            ctx: Arc::new(CtxBox {
                sink,
                continuous: uses_analyzer(locale),
                final_seen: AtomicBool::new(false),
                failed: AtomicBool::new(false),
            }),
            session: std::ptr::null_mut(),
            session_started: Instant::now(),
        }
    }

    pub fn start_session(&mut self) -> Result<(), AsrError> {
        self.stop();
        let c_locale = CString::new(self.locale.as_str())
            .map_err(|_| AsrError::UnsupportedLocale(self.locale.clone()))?;
        // Clear signals before calling Swift, which can call back during start.
        self.ctx.final_seen.store(false, Ordering::Release);
        self.ctx.failed.store(false, Ordering::Release);
        let rc = unsafe {
            ls_asr_start(
                c_locale.as_ptr(),
                self.ctx.continuous,
                trampoline_text,
                trampoline_error,
                Arc::as_ptr(&self.ctx).cast_mut().cast(),
                &mut self.session,
            )
        };
        match rc {
            0 => {
                self.session_started = Instant::now();
                log::info!(
                    "asr: using {}",
                    if self.ctx.continuous {
                        "SpeechAnalyzer"
                    } else {
                        "SFSpeechRecognizer (on device)"
                    }
                );
                Ok(())
            }
            1 => Err(AsrError::NotAuthorized(unsafe {
                ls_asr_authorization_status()
            })),
            2 => Err(AsrError::UnsupportedLocale(self.locale.clone())),
            3 => Err(AsrError::NotOnDevice(self.locale.clone())),
            4 => Err(AsrError::SessionStartFailed),
            other => Err(AsrError::UnknownCode(other)),
        }
    }

    pub fn report_start_error(&self, e: &AsrError) {
        self.ctx.sink.asr_error(e);
    }

    pub fn append_audio(&mut self, chunk: &[f32]) {
        if self.session.is_null() || chunk.is_empty() {
            return;
        }
        if !self.ctx.continuous && self.ctx.final_seen.load(Ordering::Acquire) && !self.tick() {
            return;
        }
        unsafe { ls_asr_append_audio(self.session, chunk.as_ptr(), chunk.len()) };
    }

    /// Pipeline heartbeat. Only legacy recognition tasks have a 55 second cap.
    pub fn tick(&mut self) -> bool {
        if self.session.is_null() {
            return false;
        }
        if self.ctx.needs_restart(self.session_started.elapsed()) {
            if let Err(e) = self.start_session() {
                self.report_start_error(&e);
                return false;
            }
        }
        true
    }

    pub fn stop(&mut self) {
        if !self.session.is_null() {
            // Callback invalidation in Swift is synchronous. No late result can
            // use ctx after its Arc is released or enter the next session.
            unsafe { ls_asr_stop(self.session) };
            self.session = std::ptr::null_mut();
        }
    }
}

impl Drop for SystemSpeechEngine {
    fn drop(&mut self) {
        self.stop();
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

    #[test]
    fn speech_asset_requires_verified_install_and_explains_fallback() {
        assert!(install_result(0).is_ok());
        for code in [1, 2, 3, 4, 5, 6, 7, 99] {
            assert!(install_result(code).is_err());
        }
        assert!(install_result(4).unwrap_err().contains("听写"));
        assert!(install_result(6).unwrap_err().contains("上限"));
        assert_eq!(speech_asset_status("ja\0JP"), "unsupported");
    }

    #[derive(Default)]
    struct Transcript {
        finals: std::sync::Mutex<Vec<String>>,
        partials: std::sync::Mutex<Vec<String>>,
        errors: std::sync::Mutex<Vec<String>>,
    }

    impl AsrSink for Transcript {
        fn partial(&self, text: &str) {
            self.partials.lock().unwrap().push(text.to_string());
        }
        fn final_result(&self, text: &str) {
            self.finals.lock().unwrap().push(text.to_string());
        }
        fn asr_error(&self, err: &AsrError) {
            self.errors.lock().unwrap().push(err.to_string());
        }
    }

    #[test]
    fn analyzer_accepts_multiple_finals_and_only_restarts_on_failure() {
        for continuous in [true, false] {
            let output = Arc::new(Transcript::default());
            let ctx = CtxBox {
                sink: output.clone(),
                continuous,
                final_seen: AtomicBool::new(false),
                failed: AtomicBool::new(false),
            };
            let ptr = std::ptr::from_ref(&ctx).cast_mut().cast();
            assert_eq!(ctx.needs_restart(SESSION_CAP), !continuous);
            unsafe {
                trampoline_text(0, c"live".as_ptr(), ptr);
                trampoline_text(1, c"first".as_ptr(), ptr);
                trampoline_text(1, c"  ".as_ptr(), ptr);
                trampoline_text(1, c"second".as_ptr(), ptr);
            }
            assert_eq!(*output.partials.lock().unwrap(), ["live"]);
            assert_eq!(*output.finals.lock().unwrap(), ["first", "second"]);
            assert_eq!(ctx.needs_restart(Duration::ZERO), !continuous);
            unsafe { trampoline_error(4, c"speech".as_ptr(), ptr) };
            assert_eq!(output.errors.lock().unwrap().len(), 1);
            assert!(!ctx.needs_restart(Duration::ZERO));
            assert!(ctx.needs_restart(Duration::from_secs(2)));
        }
    }

    // Offline integration probe. Supply 16 kHz mono, signed little-endian PCM
    // containing two spoken sentences with silence between and after them.
    #[test]
    #[ignore = "requires macOS 26, installed speech and translation assets, and VP_TEST_PCM"]
    fn analyzer_to_apple_translation() {
        use crate::translate::{apple::AppleTranslator, TranslationRequest, Translator};
        let locale = std::env::var("VP_TEST_LOCALE").unwrap_or_else(|_| "en-US".into());
        let source = crate::translate::derive_source_lang(&locale);
        let target = if source == "zh" { "en" } else { "zh" };
        let pcm = std::fs::read(std::env::var("VP_TEST_PCM").unwrap()).unwrap();
        let output = Arc::new(Transcript::default());
        assert!(uses_analyzer(&locale));
        assert_eq!(locale_ondevice(&locale), Some(true));
        assert!(locale_capabilities()
            .iter()
            .any(|c| c.id == locale && c.on_device && c.uses_analyzer));
        let mut engine = SystemSpeechEngine::new(&locale, AsrMode::SystemOnDevice, output.clone());
        engine.start_session().unwrap();
        let started = Instant::now();
        for bytes in pcm.chunks(1600) {
            let chunk: Vec<f32> = bytes
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                .collect();
            engine.append_audio(&chunk);
            assert!(engine.tick());
            std::thread::sleep(Duration::from_millis(50));
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while output.finals.lock().unwrap().len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        engine.stop();
        assert!(output.errors.lock().unwrap().is_empty());
        let finals = output.finals.lock().unwrap().clone();
        eprintln!(
            "After {:?}, partials: {:?}, finals: {:?}",
            started.elapsed(),
            output.partials.lock().unwrap(),
            finals
        );
        assert!(!output.partials.lock().unwrap().is_empty());
        assert_eq!(finals.len(), 2);
        for text in finals {
            let translated = AppleTranslator
                .translate(&TranslationRequest {
                    line_id: String::new(),
                    source_lang: source.clone(),
                    target_lang: target.into(),
                    text: text.clone(),
                })
                .unwrap();
            eprintln!("{text} => {translated}");
            assert!(!translated.is_empty() && translated != text);
        }
    }
}
