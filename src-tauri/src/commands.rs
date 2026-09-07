//! #[tauri::command] 控制面（请求-响应）；数据推送一律走 events.rs 事件。

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State, Window};

use crate::audio::{self, AudioError, SourceKind};
use crate::events::{
    ErrorPayload, SubtitleUpdatedPayload, EVENT_AUDIO_LEVEL, EVENT_ERROR, EVENT_HEARTBEAT,
    EVENT_SUBTITLE_PARTIAL, EVENT_SUBTITLE_LINE, EVENT_SUBTITLE_UPDATED,
};
use crate::pipeline::backpressure::{TranslateDispatcher, TranslateSink};
use crate::pipeline::{EventSink, Pipeline, TranslateConfig};
use crate::state::AppState;
use crate::translate::embedded::{self, EmbeddedTranslator};
use crate::translate::ollama::{self, OllamaTranslator};
use crate::translate::{EngineKind, TranslateError};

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
        let _ = self.app.emit(EVENT_SUBTITLE_PARTIAL, payload);
    }
    fn subtitle_line(&self, payload: crate::events::SubtitleLinePayload) {
        let _ = self.app.emit(EVENT_SUBTITLE_LINE, payload);
    }
    fn error(&self, payload: ErrorPayload) {
        let _ = self.app.emit(EVENT_ERROR, payload);
    }
}

/// Tauri 翻译事件转发 sink（T03：subtitle-updated 回填 + 错误/丢弃日志）
struct TauriTranslateSink {
    app: AppHandle,
}

impl TranslateSink for TauriTranslateSink {
    fn subtitle_updated(&self, payload: SubtitleUpdatedPayload) {
        let _ = self.app.emit(EVENT_SUBTITLE_UPDATED, payload);
    }
    fn error(&self, payload: ErrorPayload) {
        let _ = self.app.emit(EVENT_ERROR, payload);
    }
    fn dropped(&self, line_id: &str, reason: &str) {
        log::debug!("translate dropped line={line_id} reason={reason}");
    }
}

/// 引擎工厂类型（复杂签名收敛：embedded → EmbeddedTranslator::load 线程内执行）
type EngineFactoryFn = Box<
    dyn FnOnce(
            EngineKind,
            Arc<dyn TranslateSink>,
        ) -> Result<TranslateDispatcher, TranslateError>
        + Send,
>;

/// 构建翻译引擎工厂（embedded：懒加载模型路径解析；ollama：直连客户端）
fn make_engine_factory(app: &AppHandle, engine: EngineKind) -> Result<EngineFactoryFn, String> {
    match engine {
        EngineKind::Embedded => {
            let resource_dir = app
                .path()
                .resource_dir()
                .map_err(|e| format!("resource dir: {e}"))?;
            let model_path = embedded::resolve_model_path(Some(&resource_dir));
            Ok(Box::new(move |_kind, sink| {
                Ok(TranslateDispatcher::start(EngineKind::Embedded, sink, move || {
                    EmbeddedTranslator::load(&model_path)
                }))
            }))
        }
        EngineKind::Ollama => Ok(Box::new(move |_kind, sink| {
            Ok(TranslateDispatcher::start(EngineKind::Ollama, sink, || {
                Ok(OllamaTranslator::new())
            }))
        })),
        EngineKind::Off => Err("off 档无需引擎工厂".into()),
    }
}

fn audio_error_payload(e: &AudioError) -> ErrorPayload {
    ErrorPayload {
        code: e.code().to_string(),
        user_hint: e.user_hint(),
        detail: Some(e.to_string()),
    }
}

/// 启动捕获（幂等：已运行直接返回 ok；T02.5 起含 ASR 管道，T03 起含翻译 dispatcher）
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
    // 翻译配置（T03）：off 档 None（模型不加载，ASR-only）
    let engine = if state.translate_enabled() {
        state.current_translate_engine()
    } else {
        EngineKind::Off
    };
    let (translate_cfg, engine_factory) = if engine != EngineKind::Off {
        let factory = make_engine_factory(&app, engine)?;
        (
            Some(TranslateConfig {
                engine,
                target_lang: state.current_target_lang(),
            }),
            Some(factory),
        )
    } else {
        (None, None)
    };
    let translate_sink: Arc<dyn TranslateSink> = Arc::new(TauriTranslateSink { app: app.clone() });
    let translate_cfg_for_pipeline = translate_cfg.clone();
    let engine_factory = engine_factory
        .unwrap_or_else(|| Box::new(|_e, _s| Err(TranslateError::Cancelled)));
    match Pipeline::start(
        source.as_mut(),
        sink,
        asr,
        translate_cfg_for_pipeline,
        translate_sink,
        engine_factory,
    ) {
        Ok(p) => {
            *state
                .pipeline
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(p);
            state.set_running(true);
            log::info!("capture started: kind={:?} translate={}", kind, engine.as_str());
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

// ===== T03 翻译控制 =====

/// 翻译开关（false = ASR-only：模型不加载/已加载则随管道停止释放）
#[tauri::command]
pub fn set_translation_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    state.set_translate_enabled(enabled);
    // 运行中热切换：重建管道（翻译链路随管道启停）
    if state.is_running() {
        stop_capture(state.clone())?;
        start_capture(app, state)?;
    }
    Ok(())
}

/// 翻译引擎档位（embedded / ollama）；运行中热切换 = 销毁旧引擎 + 构建新引擎（≤10s）
#[tauri::command]
pub fn set_translate_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: String,
) -> Result<(), String> {
    let e = EngineKind::parse(&engine).ok_or_else(|| format!("unknown engine: {engine}"))?;
    state.set_translate_engine(e);
    if state.is_running() && state.translate_enabled() {
        stop_capture(state.clone())?;
        start_capture(app, state)?;
    }
    Ok(())
}

/// 目标语言（zh/en/ja）；下一条字幕生效（引擎内新句即时应用）
#[tauri::command]
pub fn set_target_lang(
    app: AppHandle,
    state: State<'_, AppState>,
    lang: String,
) -> Result<(), String> {
    if !matches!(lang.as_str(), "zh" | "en" | "ja") {
        return Err(format!("unsupported target lang: {lang}"));
    }
    state.set_target_lang(lang);
    // 运行中热切换：重建管道（引擎会话随管道重建，语言即时生效）
    if state.is_running() {
        stop_capture(state.clone())?;
        start_capture(app, state)?;
    }
    Ok(())
}

/// 探测 Ollama 增强档可用性（设置页打开时轻量探测；未运行返回 false 不打扰）
#[tauri::command]
pub fn probe_ollama() -> serde_json::Value {
    serde_json::json!({
        "available": ollama::probe_enhance_model(),
    })
}

/// 翻译链路状态（档位/丢弃计数/模型路径可用性）
#[tauri::command]
pub fn translation_status(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let engine = if state.translate_enabled() {
        state.current_translate_engine()
    } else {
        EngineKind::Off
    };
    let resource_dir = app
        .path()
        .resource_dir()
        .ok();
    let model_path = embedded::resolve_model_path(resource_dir.as_deref());
    let dispatcher_status = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|p| p.translate_status());
    serde_json::json!({
        "engine": engine.as_str(),
        "enabled": state.translate_enabled(),
        "targetLang": state.current_target_lang(),
        "modelPath": model_path.to_string_lossy(),
        "modelExists": model_path.exists(),
        "dispatcher": dispatcher_status,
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
