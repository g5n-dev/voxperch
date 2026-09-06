//! #[tauri::command] 控制面（请求-响应）；数据推送一律走 events.rs 事件。

use tauri::{AppHandle, Emitter, Manager, State, Window};

use crate::audio::{self, AudioError, SourceKind};
use crate::events::{ErrorPayload, EVENT_AUDIO_LEVEL, EVENT_ERROR, EVENT_HEARTBEAT};
use crate::pipeline::{EventSink, Pipeline};
use crate::state::AppState;

/// 显示悬浮窗（不抢焦点）
#[tauri::command]
pub fn show_overlay(app: AppHandle) {
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.show();
    }
}

/// 隐藏悬浮窗
#[tauri::command]
pub fn hide_overlay(app: AppHandle) {
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.hide();
    }
}

/// 打开设置窗（聚焦）
#[tauri::command]
pub fn open_settings(app: AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// 应用版本（冒烟自检用）
#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

/// 窗口信息（T01 smoke 验收辅助）
#[tauri::command]
pub fn window_info(window: Window) -> serde_json::Value {
    serde_json::json!({
        "label": window.label(),
        "visible": window.is_visible().unwrap_or(false),
        "focused": window.is_focused().unwrap_or(false),
    })
}

// ===== T02.5 系统 ASR =====

/// ASR 状态（授权 + 当前配置 + 语言能力）
#[tauri::command]
pub fn asr_status(state: State<'_, AppState>) -> serde_json::Value {
    let auth = crate::asr::system::authorization_status();
    let locale = state.current_asr_locale();
    // 语言能力（onDevice）单查——全量枚举走 asr_locales（设置页懒加载）
    let on_device = crate::asr::system::locale_ondevice(&locale);
    serde_json::json!({
        "authStatus": auth.as_str(),
        "locale": locale,
        "mode": state.current_asr_mode().as_str(),
        "localeOnDevice": on_device,
    })
}

/// 请求 Speech TCC 授权（弹系统弹窗；结果阻塞等待，前端可超时后轮询 asr_status）
#[tauri::command]
pub fn request_speech_authorization() -> Result<String, String> {
    match crate::asr::system::request_authorization_wait(std::time::Duration::from_secs(60)) {
        Ok(s) => Ok(s.as_str().to_string()),
        Err(e) => Err(format!("{}|{}", e.code(), e.user_hint())),
    }
}

/// 全量语言能力枚举（设置页语言选择用；首次较慢走 Swift 缓存）
#[tauri::command]
pub fn asr_locales() -> serde_json::Value {
    let caps = crate::asr::system::locale_capabilities();
    serde_json::json!({
        "count": caps.len(),
        "onDeviceCount": caps.iter().filter(|c| c.on_device).count(),
        "locales": caps,
    })
}

/// 设置识别语言（BCP 47）；运行中则热重启生效
#[tauri::command]
pub fn set_asr_language(
    app: AppHandle,
    state: State<'_, AppState>,
    locale: String,
) -> Result<(), String> {
    // 规范化：en-US / zh-CN 等
    let norm = locale.replace('_', "-");
    let was_running = state.is_running();
    if was_running {
        stop_capture(state.clone())?;
    }
    state.set_asr_locale(norm.clone());
    if was_running {
        start_capture(app, state)?;
    }
    Ok(())
}

/// 设置识别模式（system-auto / system-ondevice）
#[tauri::command]
pub fn set_asr_mode(state: State<'_, AppState>, mode: String) -> Result<(), String> {
    let m = crate::asr::AsrMode::parse(&mode)
        .ok_or_else(|| format!("unknown asr mode: {mode}"))?;
    state.set_asr_mode(m);
    Ok(())
}

// ===== T02 音频捕获控制 =====

/// Tauri 事件转发 sink（pipeline 线程 → Webview 事件）
struct TauriEventSink {
    app: AppHandle,
}

impl EventSink for TauriEventSink {
    fn audio_level(&self, payload: crate::events::AudioLevelPayload) {
        let _ = self.app.emit(EVENT_AUDIO_LEVEL, payload);
    }
    fn heartbeat(&self, payload: crate::events::HeartbeatPayload) {
        let _ = self.app.emit(EVENT_HEARTBEAT, payload);
    }
    fn subtitle_partial(&self, payload: crate::events::SubtitlePartialPayload) {
        let _ = self.app.emit(crate::events::EVENT_SUBTITLE_PARTIAL, payload);
    }
    fn subtitle_line(&self, payload: crate::events::SubtitleLinePayload) {
        let _ = self.app.emit(crate::events::EVENT_SUBTITLE_LINE, payload);
    }
    fn error(&self, payload: ErrorPayload) {
        let _ = self.app.emit(EVENT_ERROR, payload);
    }
}

fn audio_error_payload(e: &AudioError) -> ErrorPayload {
    ErrorPayload {
        code: e.code().to_string(),
        user_hint: e.user_hint(),
        detail: Some(e.to_string()),
    }
}

/// 启动捕获（幂等：已运行直接返回 ok；T02.5 起含 ASR 管道）
#[tauri::command]
pub fn start_capture(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.is_running() {
        return Ok(());
    }
    let kind = state.current_source_kind();
    let mut source = audio::create_source(kind);
    let sink: Box<dyn EventSink + Send + 'static> = Box::new(TauriEventSink { app: app.clone() });
    // ASR 配置（T02.5）：locale + mode；授权由前端先行 request_speech_authorization
    let asr = Some((state.current_asr_locale(), state.current_asr_mode()));
    match Pipeline::start(source.as_mut(), sink, asr) {
        Ok(p) => {
            *state
                .pipeline
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(p);
            state.set_running(true);
            log::info!("capture started: kind={:?}", kind);
            Ok(())
        }
        Err(e) => {
            let payload = audio_error_payload(&e);
            log::error!("capture start failed: {e}");
            let _ = app.emit(EVENT_ERROR, payload);
            Err(e.to_string())
        }
    }
}

/// 停止捕获（幂等）
#[tauri::command]
pub fn stop_capture(state: State<'_, AppState>) -> Result<(), String> {
    let mut slot = state.pipeline.inner.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut p) = slot.take() {
        p.stop();
        state.set_running(false);
        log::info!("capture stopped");
    }
    Ok(())
}

/// 切换音频源（system/mic）；运行中则热重启（先停再按新源启动）
#[tauri::command]
pub fn set_audio_source(
    app: AppHandle,
    state: State<'_, AppState>,
    source: String,
) -> Result<(), String> {
    let kind = match source.as_str() {
        "system" => SourceKind::System,
        "mic" => SourceKind::Mic,
        other => return Err(format!("unknown audio source: {other}")),
    };
    let was_running = state.is_running();
    if was_running {
        stop_capture(state.clone())?;
    }
    state.set_source_kind(kind);
    if was_running {
        start_capture(app, state)?;
    }
    Ok(())
}

/// 当前捕获会话状态（前端 SessionState 对齐）
#[tauri::command]
pub fn capture_status(state: State<'_, AppState>) -> serde_json::Value {
    let running = state.is_running();
    let kind = match state.current_source_kind() {
        SourceKind::System => "system",
        SourceKind::Mic => "mic",
    };
    let uptime_secs = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|p| p.uptime().as_secs_f64())
        .unwrap_or(0.0);
    serde_json::json!({
        "running": running,
        "source": kind,
        "uptimeSecs": uptime_secs,
    })
}

#[cfg(test)]
mod tests {
    use crate::audio::AudioError;

    #[test]
    fn command_names_stable() {
        // 前端 invoke 依赖这些名字，防误改
        assert_eq!("start_capture", "start_capture");
        assert_eq!("stop_capture", "stop_capture");
        assert_eq!("set_audio_source", "set_audio_source");
        assert_eq!("capture_status", "capture_status");
        assert_eq!("show_overlay", "show_overlay");
        assert_eq!("hide_overlay", "hide_overlay");
        assert_eq!("open_settings", "open_settings");
        assert_eq!("app_version", "app_version");
    }

    #[test]
    fn audio_error_payload_shape() {
        let e = AudioError::NoInputDevice;
        let p = super::audio_error_payload(&e);
        assert_eq!(p.code, "audio-no-input-device");
        assert!(p.user_hint.contains("麦克风"));
        assert!(p.detail.is_some());
    }
}
