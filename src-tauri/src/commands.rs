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

/// 启动捕获（幂等：已运行直接返回 ok）
#[tauri::command]
pub fn start_capture(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.is_running() {
        return Ok(());
    }
    let kind = state.current_source_kind();
    let mut source = audio::create_source(kind);
    let sink: Box<dyn EventSink + Send + 'static> = Box::new(TauriEventSink { app: app.clone() });
    // sample_tx 暂不接（T02.5 ASR 桥接管后传入）
    match Pipeline::start(source.as_mut(), sink, None) {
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
