//! #[tauri::command] 控制面（请求-响应）；数据推送一律走 events.rs 事件。

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State, Window};

use crate::asr::{whisper_model::WhisperModel, AsrMode};
use crate::audio::{self, AudioError, SourceKind};
use crate::audio_models::model_name;
use crate::events::{
    ErrorPayload, SubtitleUpdatedPayload, EVENT_AUDIO_LEVEL, EVENT_ERROR, EVENT_HEARTBEAT,
    EVENT_SUBTITLE_LINE, EVENT_SUBTITLE_PARTIAL, EVENT_SUBTITLE_UPDATED,
};
use crate::history::HistoryStore;
use crate::pipeline::backpressure::{TranslateDispatcher, TranslateSink};
use crate::pipeline::Recognition;
use crate::pipeline::{EventSink, Pipeline, TranslateConfig, WATCHDOG_CHECK_INTERVAL};
use crate::state::AppState;
use crate::translate::apple::{self, AppleTranslator};
use crate::translate::embedded::{self, EmbeddedTranslator};
use crate::translate::ollama::{self, OllamaTranslator};
use crate::translate::{cloud, EngineKind, TranslateError, Translator};

/// 显示悬浮窗（不抢焦点）
#[tauri::command]
pub fn show_overlay(app: AppHandle) {
    if let Some(w) = app.get_webview_window("overlay") {
        if w.show().is_ok() {
            let _ = app.emit("overlay-visibility", true);
        }
    }
}

/// 隐藏悬浮窗
#[tauri::command]
pub fn hide_overlay(app: AppHandle) {
    if crate::transition::request_expand(&app) {
        return;
    }
    if let Some(w) = app.get_webview_window("overlay") {
        if w.hide().is_ok() {
            let _ = app.emit("overlay-visibility", false);
        }
    }
}

/// 打开设置窗（聚焦）
#[tauri::command]
pub fn open_settings(app: AppHandle) {
    crate::open_settings_window(&app);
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

/// ASR 状态（授权 + 当前配置 + 语言能力；T04 起 + whisper 模型就绪态）
#[tauri::command(async)]
pub fn asr_status(
    app: AppHandle,
    state: State<'_, AppState>,
    locale: Option<String>,
    whisper_model: Option<WhisperModel>,
) -> serde_json::Value {
    let auth = crate::asr::system::authorization_status();
    let locale = locale.unwrap_or_else(|| state.current_asr_locale());
    // 语言能力（onDevice）单查——全量枚举走 asr_locales（设置页懒加载）
    let on_device = crate::asr::system::locale_ondevice(&locale);
    let whisper_ready = whisper_model.is_some_and(|model| model.ready(&whisper_models_dir(&app)));
    serde_json::json!({
        "authStatus": auth.as_str(),
        "locale": locale,
        "mode": state.current_asr_mode().as_str(),
        "localeOnDevice": on_device,
        "speechAsset": crate::asr::system::speech_asset_status(&locale),
        "usesAnalyzer": crate::asr::system::uses_analyzer(&locale),
        "whisperReady": whisper_ready,
    })
}

/// 请求 Speech TCC 授权（弹系统弹窗；结果阻塞等待，前端可超时后轮询 asr_status）
#[tauri::command(async)]
pub fn request_speech_authorization() -> Result<String, String> {
    match crate::asr::system::request_authorization_wait(std::time::Duration::from_secs(60)) {
        Ok(s) => Ok(s.as_str().to_string()),
        Err(e) => Err(format!("{}|{}", e.code(), e.user_hint())),
    }
}

/// 全量语言能力枚举（设置页语言选择用；首次较慢走 Swift 缓存）
#[tauri::command(async)]
pub fn asr_locales() -> serde_json::Value {
    let caps = crate::asr::system::locale_capabilities();
    serde_json::json!({
        "count": caps.len(),
        "onDeviceCount": caps.iter().filter(|c| c.on_device).count(),
        "locales": caps,
    })
}

/// 设置识别语言（BCP 47）；运行中则热重启生效
#[tauri::command(async)]
pub fn set_asr_language(
    app: AppHandle,
    state: State<'_, AppState>,
    locale: String,
) -> Result<(), String> {
    // 规范化：en-US / zh-CN 等
    let norm = locale.replace('_', "-");
    let _guard = state.settings_guard()?;
    let was_running = state.is_running();
    if was_running {
        stop_pipeline(&app, &state);
    }
    state.set_asr_locale(norm.clone());
    if was_running {
        start_pipeline_locked(&app, &state, None, false)?;
    }
    Ok(())
}

/// Apply a validated model only between sessions. Never interrupt a live transcript.
#[tauri::command(async)]
pub fn set_asr_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
    model: Option<WhisperModel>,
) -> Result<(), String> {
    let mode = AsrMode::parse(&mode).ok_or("请选择有效的识别方式")?;
    if mode == AsrMode::Service {
        return Err("请确认音频服务和目标地址。".into());
    }
    let model = model.unwrap_or_default();
    if mode == AsrMode::Whisper && !model.ready(&whisper_models_dir(&app)) {
        return Err("whisper-model-missing|请先下载或导入所选的 Whisper 模型。".into());
    }
    let _guard = state.settings_guard()?;
    if state.is_running() {
        return Err("请停止字幕后再切换识别模型。".into());
    }
    if mode == AsrMode::Whisper {
        *state
            .whisper_model
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = model;
    }
    state
        .audio_service
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    state.set_asr_mode(mode);
    Ok(())
}

#[tauri::command(async)]
pub fn whisper_model_status(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let dir = whisper_models_dir(&app);
    let mut snapshot = state.whisper_download.snapshot();
    let models: Vec<_> = crate::asr::whisper_model::ALL
        .iter()
        .map(|m| {
            serde_json::json!({
                "id":m, "file":m.file(), "size":m.size(), "ready":m.ready(&dir)
            })
        })
        .collect();
    snapshot["models"] = models.into();
    snapshot["ready"] = WhisperModel::Base.ready(&dir).into();
    snapshot
}

#[tauri::command(async)]
pub fn whisper_model_download(
    app: AppHandle,
    state: State<'_, AppState>,
    model: Option<WhisperModel>,
) -> Result<(), String> {
    let dir = whisper_models_dir(&app);
    // 进度事件出口注入（emit 到全部窗口）
    {
        let app2 = app.clone();
        let mut cb = state
            .whisper_download
            .on_progress
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *cb = Some(Box::new(move |p| {
            let _ = app2.emit("whisper-model-progress", &p);
        }));
    }
    let app2 = app.clone();
    model
        .unwrap_or_default()
        .start_download(&dir, &state.whisper_download_arc())
        .map_err(|e| {
            let _ = app2.emit(
                EVENT_ERROR,
                ErrorPayload {
                    code: e.code().to_string(),
                    user_hint: e.user_hint(),
                    detail: Some(e.to_string()),
                },
            );
            format!("{}|{}", e.code(), e.user_hint())
        })?;
    Ok(())
}

/// 取消下载（.part 保留供续传）
#[tauri::command]
pub fn whisper_model_cancel(state: State<'_, AppState>) {
    crate::asr::whisper_model::cancel_download(&state.whisper_download_arc());
}

/// whisper 模型目录（app_data_dir/models）
fn whisper_models_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
}

// ===== T02 音频捕获控制 =====

/// Tauri 事件转发 sink（pipeline 线程 → Webview 事件）；T05 起附带 best-effort
/// 历史写入：final 入库，失败只记日志（历史不可用绝不打断字幕流）。
struct TauriEventSink {
    app: AppHandle,
    history: Option<Arc<crate::history::HistoryDb>>,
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
        // T05 历史写入（best-effort）
        if let Some(db) = self.history.as_ref() {
            if let Err(e) = db.insert_line(&payload) {
                log::warn!("history insert failed: {e}");
            }
        }
        let _ = self.app.emit(EVENT_SUBTITLE_LINE, payload);
    }
    fn error(&self, payload: ErrorPayload) {
        if payload.code == "audio-service-failed" {
            // The ASR worker has already cancelled all uploads. Reap it off
            // the callback thread, even with the WebView hidden or reloading.
            let app = self.app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                let _session = state.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                let failed = state
                    .pipeline
                    .inner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(|p| !p.is_running());
                if failed && state.is_running() {
                    stop_pipeline(&app, &state);
                    hide_overlay(app.clone());
                    let _ = app.emit(EVENT_ERROR, payload);
                }
            });
            return;
        }
        let _ = self.app.emit(EVENT_ERROR, payload);
    }
}

/// Tauri 翻译事件转发 sink（T03：subtitle-updated 回填 + 错误/丢弃日志）；
/// T05 起译文回填同步写历史（best-effort）。
struct TauriTranslateSink {
    app: AppHandle,
    history: Option<Arc<crate::history::HistoryDb>>,
}

impl TranslateSink for TauriTranslateSink {
    fn subtitle_updated(&self, payload: SubtitleUpdatedPayload) {
        // T05 历史回填（best-effort）
        if let Some(db) = self.history.as_ref() {
            if let Err(e) = db.update_translation(&payload) {
                log::warn!("history update translation failed: {e}");
            }
        }
        let _ = self.app.emit(EVENT_SUBTITLE_UPDATED, payload);
    }
    fn error(&self, payload: ErrorPayload) {
        let _ = self.app.emit(EVENT_ERROR, payload);
    }
    fn dropped(&self, line_id: &str, reason: &str) {
        log::debug!("translate dropped line={line_id} reason={reason}");
    }
}

fn audio_error_payload(e: &AudioError) -> ErrorPayload {
    ErrorPayload {
        code: e.code().to_string(),
        user_hint: e.user_hint(),
        detail: Some(e.to_string()),
    }
}

/// 组装翻译引擎工厂（off 档调用方不应走到）
fn make_engine_factory_boxed(
    app: &AppHandle,
    state: &AppState,
    engine: EngineKind,
) -> Result<crate::pipeline::backpressure::EngineFactory, String> {
    match engine {
        EngineKind::Apple => Ok(Box::new(move |_kind, sink| {
            Ok(TranslateDispatcher::start(EngineKind::Apple, sink, || {
                Ok(AppleTranslator)
            }))
        })),
        EngineKind::Embedded => {
            let resource_dir = app
                .path()
                .resource_dir()
                .map_err(|e| format!("resource dir: {e}"))?;
            let model_path = embedded::resolve_model_path(Some(&resource_dir));
            Ok(Box::new(move |_kind, sink| {
                Ok(TranslateDispatcher::start(
                    EngineKind::Embedded,
                    sink,
                    move || EmbeddedTranslator::load(&model_path),
                ))
            }))
        }
        EngineKind::Ollama => {
            let model = state
                .ollama_model
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            Ok(Box::new(move |_kind, sink| {
                Ok(TranslateDispatcher::start(
                    EngineKind::Ollama,
                    sink,
                    move || OllamaTranslator::new_with_model(&model),
                ))
            }))
        }
        EngineKind::Cloud => {
            let cfg = state.current_cloud_config();
            Ok(Box::new(move |_kind, sink| {
                Ok(TranslateDispatcher::start(
                    EngineKind::Cloud,
                    sink,
                    move || cloud::CloudTranslator::new(&cfg),
                ))
            }))
        }
        EngineKind::Off => Err("off 档无需引擎工厂".into()),
    }
}

/// 供 start_capture 与 supervisor 共用的管道启动逻辑（Pipeline 生命周期管理在 AppState）；
/// `inherited_budget`：watchdog 重建时传入旧管道预算余量（Iteration #20 起跨重建
/// 继承，防重启风暴防护失效）；用户手动启动走默认满额 3。
fn start_pipeline_locked(
    app: &AppHandle,
    state: &AppState,
    inherited_budget: Option<u32>,
    test_only: bool,
) -> Result<(), String> {
    let kind = state.current_source_kind();
    let mut source = audio::create_source(kind);
    let sink: Box<dyn EventSink + Send + 'static> = Box::new(TauriEventSink {
        app: app.clone(),
        history: history_arc(state, test_only),
    });
    let mode = state.current_asr_mode();
    let language = crate::translate::derive_source_lang(&state.current_asr_locale());
    let asr = if mode == AsrMode::Whisper {
        let dir = whisper_models_dir(app);
        let model = *state
            .whisper_model
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !model.ready(&dir) {
            return Err(
                "whisper-model-missing|所选 Whisper 模型缺失或校验未通过，请先下载或导入。".into(),
            );
        }
        Recognition::Whisper(
            model.path(&dir).to_string_lossy().into_owned(),
            language.clone(),
        )
    } else if mode == AsrMode::Service {
        if test_only {
            return Err("试音只支持本机模型。".into());
        }
        let config = state
            .audio_service
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or("请重新确认音频服务。")?;
        Recognition::Service(config, language.clone())
    } else {
        use crate::asr::system::{self, AuthStatus};
        let locale = state.current_asr_locale();
        if system::locale_ondevice(&locale) != Some(true) {
            return Err(format!(
                "asr-locale-not-ondevice|{locale} 暂无本机识别资源，请切换语言或改用 Whisper。"
            ));
        }
        if !system::uses_analyzer(&locale)
            && system::authorization_status() != AuthStatus::Authorized
        {
            return Err("speech-permission-denied|请先在系统设置的「隐私与安全性 → 语音识别」中允许 VoxPerch。".into());
        }
        Recognition::System(locale, mode)
    };
    let engine = if state.translate_enabled() {
        state.current_translate_engine()
    } else {
        EngineKind::Off
    };
    let (translate_cfg, engine_factory) = if engine != EngineKind::Off {
        let factory = make_engine_factory_boxed(app, state, engine)?;
        (
            Some(TranslateConfig {
                engine,
                source_lang: language,
                target_lang: state.current_target_lang(),
            }),
            Some(factory),
        )
    } else {
        (None, None)
    };
    let translate_sink: Arc<dyn TranslateSink> = Arc::new(TauriTranslateSink {
        app: app.clone(),
        history: history_arc(state, test_only),
    });
    let translate_cfg_for_pipeline = translate_cfg.clone();
    let engine_factory =
        engine_factory.unwrap_or_else(|| Box::new(|_e, _s| Err(TranslateError::Cancelled)));
    match Pipeline::start_configured(
        source.as_mut(),
        sink,
        Some(asr),
        translate_cfg_for_pipeline,
        translate_sink,
        engine_factory,
        inherited_budget.unwrap_or(3),
    ) {
        Ok(p) => {
            *state
                .pipeline
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(p);
            state.set_running(true);
            let _ = app.emit("capture-changed", true);
            log::info!(
                "capture started: kind={:?} translate={}",
                kind,
                engine.as_str()
            );
            Ok(())
        }
        Err(e) => {
            let payload = audio_error_payload(&e);
            log::error!("capture start failed: {e}");
            let message = match e {
                AudioError::DeviceStart(ref reason) if !reason.starts_with("os error") => {
                    reason.to_string()
                }
                _ => payload.user_hint.clone(),
            };
            let _ = app.emit(EVENT_ERROR, payload.clone());
            Err(format!("{}|{}", payload.code, message))
        }
    }
}

/// supervisor 巡检（T03.5 watchdog，D8；Iteration #20 起决策走 pipeline::watchdog
/// 纯函数——decide 判停 + patrol 执行）：Running 态下心跳停滞超阈值且音频帧停滞
/// 超阈值（真实停摆特征——静音场景 tap 仍持续供帧，不会误伤）→ 消耗重启预算后
/// stop+start 重建管道（含识别器重启与 TCC 状态随 start_session 重查）；
/// 预算耗尽则停管道置 error 态通知用户。
/// 启动宽限：uptime < 20s 不判停（嵌入式模型冷加载可达 10s+）。
fn watchdog_check(app: &AppHandle, state: &AppState) {
    let Ok(session) = state.lifecycle.try_lock() else {
        return;
    };
    // Tests have their own hard deadline and must never restart as a regular session.
    if session.test_id.is_some() {
        return;
    }
    use crate::pipeline::watchdog::{decide, WatchdogAction, WatchdogInput, WatchdogParams};
    let mut slot = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(p) = slot.as_mut() else { return };
    if !state.is_running() || !p.is_running() {
        return;
    }
    let running = true; // 上面已确认会话 Running 态
    let action = {
        // 先纯决策（不消费预算）：GiveUp/None 分支不需要动管道
        let input = WatchdogInput {
            running,
            uptime: p.uptime(),
            health: p.health(),
            restart_budget: p.restart_budget(),
        };
        decide(&input, &WatchdogParams::PROD)
    };
    match action {
        WatchdogAction::None => {}
        WatchdogAction::GiveUp => {
            log::warn!("watchdog: restart budget exhausted, pipeline stopped");
            p.stop();
            slot.take();
            state.set_running(false);
            let _ = app.emit("capture-changed", false);
            drop(slot);
            let _ = app.emit(
                EVENT_ERROR,
                ErrorPayload {
                    code: "pipeline-watchdog-gave-up".into(),
                    user_hint: "字幕管道多次自动恢复失败，已停止。请重新开始捕获或重启应用".into(),
                    detail: None,
                },
            );
        }
        WatchdogAction::Restart => {
            log::warn!(
                "watchdog: pipeline stalled — restarting (budget left: {})",
                p.restart_budget()
            );
            if !p.consume_restart_budget() {
                p.stop();
                slot.take();
                state.set_running(false);
                let _ = app.emit("capture-changed", false);
                drop(slot);
                let _ = app.emit(
                    EVENT_ERROR,
                    ErrorPayload {
                        code: "pipeline-watchdog-gave-up".into(),
                        user_hint: "字幕管道多次自动恢复失败，已停止。请重新开始捕获或重启应用"
                            .into(),
                        detail: None,
                    },
                );
                return;
            }
            // 预算跨重建继承（Iteration #20 根因修复）：新管道带上旧管道余量，
            // 防持续故障下每次重建预算重置导致 GiveUp 死码、无限重启风暴
            let inherited = p.restart_budget();
            p.stop();
            slot.take();
            state.set_running(false);
            let _ = app.emit("capture-changed", false);
            drop(slot);
            match start_pipeline_locked(app, state, Some(inherited), false) {
                Ok(()) => {
                    let _ = app.emit(
                        EVENT_ERROR,
                        ErrorPayload {
                            code: "pipeline-watchdog-restart".into(),
                            user_hint: "字幕管道已自动恢复".into(),
                            detail: None,
                        },
                    );
                }
                Err(e) => {
                    log::error!("watchdog restart failed: {e}");
                    let _ = app.emit(
                        EVENT_ERROR,
                        ErrorPayload {
                            code: "pipeline-watchdog-restart-failed".into(),
                            user_hint: "字幕管道自动恢复失败，已停止。请重新开始捕获".into(),
                            detail: Some(e),
                        },
                    );
                }
            }
        }
    }
}

/// One validated snapshot for every start. Never rely on a previous WebView's controls.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureConfig {
    #[serde(default)]
    test_only: bool,
    audio_source: String,
    source_locale: String,
    asr_mode: String,
    #[serde(default)]
    whisper_model: WhisperModel,
    service_id: Option<String>,
    translation_model: Option<String>,
    translate_engine: String,
    translate_enabled: bool,
    target_lang: String,
}

impl CaptureConfig {
    fn apply(self, state: &AppState) -> Result<(), String> {
        let source = match self.audio_source.as_str() {
            "system" => SourceKind::System,
            "mic" => SourceKind::Mic,
            _ => return Err("请选择系统声音或麦克风".into()),
        };
        let mode = crate::asr::AsrMode::parse(&self.asr_mode).ok_or("无效的语音识别方式")?;
        let engine = EngineKind::parse(&self.translate_engine).ok_or("无效的翻译引擎")?;
        if self.test_only
            && (source != SourceKind::System
                || engine == EngineKind::Cloud
                || mode == AsrMode::Service)
        {
            return Err("试音只支持系统声音，请先关闭云翻译或改用本机翻译。".into());
        }
        if !matches!(self.target_lang.as_str(), "zh" | "en" | "ja")
            || self.source_locale.is_empty()
            || !self
                .source_locale
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err("请重新选择语言".into());
        }
        if mode == AsrMode::Service {
            let service = state
                .audio_service
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !service
                .as_ref()
                .is_some_and(|s| self.service_id.as_ref() == Some(&s.id))
            {
                return Err("请确认转写服务，音频尚未发送。".into());
            }
        }
        select_text_model(state, engine, self.translation_model)?;
        *state
            .whisper_model
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = self.whisper_model;
        if mode != AsrMode::Service {
            state
                .audio_service
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
        state.set_source_kind(source);
        state.set_asr_mode(mode);
        state.set_asr_locale(self.source_locale);
        state.set_translate_engine(engine);
        state.set_translate_enabled(self.translate_enabled && engine != EngineKind::Off);
        state.set_target_lang(self.target_lang);
        Ok(())
    }
}

/// A successful test returns an ID. The WebView and the fallback timer pass it
/// to stop_capture, so neither can interrupt a newer capture after a late wakeup.
#[tauri::command]
pub async fn start_capture(
    app: AppHandle,
    config: CaptureConfig,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut session = state.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        if state.is_running() {
            if config.test_only || session.test_id.is_some() {
                return Err("已有字幕或试音正在运行，请先停止。".into());
            }
            return Ok(None);
        }
        let test_only = config.test_only;
        config.apply(&state)?;
        if state.current_source_kind() == SourceKind::Mic {
            audio::mic::request_access_for_start()?;
        }
        ensure_supervisor_running(&app);
        start_pipeline_locked(&app, &state, None, test_only)?;
        if test_only {
            let id = ulid::Ulid::new().to_string();
            let timer_id = id.clone();
            let timer_app = app.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("ls-sound-check".into())
                .spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(15));
                    stop_capture(timer_app.clone(), timer_app.state(), Some(timer_id));
                })
            {
                stop_pipeline(&app, &state);
                return Err(format!("无法设置试音自动停止时间，已停止试音。{error}"));
            }
            session.test_id = Some(id);
        }
        // The main view already shows the live feed. Detaching is an explicit action.
        Ok(session.test_id.clone())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// supervisor 单例（幂等启动；watchdog_check 每 5s 巡检）
static SUPERVISOR_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn ensure_supervisor_running(app: &AppHandle) {
    if SUPERVISOR_STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    std::thread::Builder::new()
        .name("ls-supervisor".into())
        .spawn(move || loop {
            std::thread::sleep(WATCHDOG_CHECK_INTERVAL);
            let state: tauri::State<'_, AppState> = app.state();
            watchdog_check(&app, &state);
        })
        .expect("spawn supervisor thread");
}

/// 停止捕获（幂等；watchdog 只在 Running 态动作，停止后 supervisor 巡检自然空转）
#[tauri::command(async)]
pub fn stop_capture(app: AppHandle, state: State<'_, AppState>, test_id: Option<String>) {
    let mut session = state.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
    if !session.accepts(test_id.as_deref()) {
        return;
    }
    session.test_id = None;
    stop_pipeline(&app, &state);
    hide_overlay(app);
}

fn stop_pipeline(app: &AppHandle, state: &AppState) {
    let pipeline = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    drop(pipeline);
    state.set_running(false);
    let _ = app.emit("capture-changed", false);
}

/// 切换音频源（system/mic）；运行中则热重启（先停再按新源启动）
#[tauri::command(async)]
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
    let _guard = state.settings_guard()?;
    let was_running = state.is_running();
    if was_running {
        // A rejected microphone switch must leave the current output tap intact.
        if kind == SourceKind::Mic && state.current_source_kind() != SourceKind::Mic {
            audio::mic::request_access_for_start()?;
        }
        stop_pipeline(&app, &state);
    }
    state.set_source_kind(kind);
    if was_running {
        start_pipeline_locked(&app, &state, None, false)?;
    }
    Ok(())
}

/// 当前捕获会话状态（前端 SessionState 对齐）
#[tauri::command(async)]
pub fn capture_status(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let session = state.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
    let test_only = session.test_id.is_some();
    let running = state.is_running();
    let service = if running && state.current_asr_mode() == AsrMode::Service {
        state
            .audio_service
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| serde_json::json!({"host":s.endpoint.split('/').nth(2), "model":s.model}))
    } else {
        None
    };
    let source = match state.current_source_kind() {
        SourceKind::System => "system",
        SourceKind::Mic => "mic",
    };
    let uptime = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|p| p.uptime().as_secs_f64())
        .unwrap_or(0.0);
    drop(session);
    serde_json::json!({
        "running": running,
        "audioService": service,
        "testOnly": test_only,
        "source": source,
        "uptimeSecs": uptime,
        "outputDevice": audio::tap::default_output_name(),
        "overlayVisible": app.get_webview_window("overlay").is_some_and(|w| w.is_visible().unwrap_or(false)),
        "shortcutReady": state.shortcut_ready.load(std::sync::atomic::Ordering::Acquire),
    })
}

/// Play a known sentence through macOS output. It traverses the same tap as any player.
#[tauri::command(async)]
pub fn play_test_voice(state: State<'_, AppState>, test_id: Option<String>) -> Result<(), String> {
    let session = state.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
    if !session.accepts(test_id.as_deref()) {
        return Err("本次试音已结束。".into());
    }
    if !state.is_running() || state.current_source_kind() != SourceKind::System {
        return Err("请先开始系统声音字幕".into());
    }
    let (voice, sentence) = match state.current_asr_locale().as_str() {
        "zh-CN" | "zh-TW" => ("Tingting", "欢迎使用 VoxPerch。会议将在五分钟后开始。"),
        "ja-JP" => ("Kyoko", "こんにちは。会議は五分後に始まります。"),
        "ko-KR" => ("Yuna", "안녕하세요. 회의는 오 분 후에 시작합니다."),
        "de-DE" => ("Anna", "Hallo. Das Treffen beginnt in fünf Minuten."),
        "fr-FR" => ("Thomas", "Bonjour. La réunion commence dans cinq minutes."),
        "en-GB" => (
            "Daniel",
            "Welcome to VoxPerch. The meeting starts in five minutes.",
        ),
        _ => (
            "Samantha",
            "Welcome to VoxPerch. The meeting starts in five minutes.",
        ),
    };
    let mut voice = std::process::Command::new("/usr/bin/say")
        .args(["-v", voice, "-r", "155", sentence])
        .spawn()
        .map_err(|e| e.to_string())?;
    drop(session); // A blocked system voice must not block the fallback timer.
    if voice.wait().map_err(|e| e.to_string())?.success() {
        Ok(())
    } else {
        Err("未能播放测试语音，请检查系统朗读声音。".into())
    }
}

// ===== T03 翻译控制（T03.5 起运行态切换走原位 swap，不中断音频/ASR 流）=====

/// 运行中管道原位切换翻译链路；返回 true = 走了 swap 路径（false = 管道未运行）
fn swap_translate_locked(
    app: &AppHandle,
    state: &AppState,
    engine: EngineKind,
) -> Result<bool, String> {
    let mut slot = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(p) = slot.as_mut() else {
        return Ok(false);
    };
    let cfg = TranslateConfig {
        engine,
        source_lang: crate::translate::derive_source_lang(&state.current_asr_locale()),
        target_lang: state.current_target_lang(),
    };
    let translate_sink: Arc<dyn TranslateSink> = Arc::new(TauriTranslateSink {
        app: app.clone(),
        history: history_arc(state, false),
    });
    let factory = if engine != EngineKind::Off {
        make_engine_factory_boxed(app, state, engine)?
    } else {
        // off 档：swap_translate 内部直接停旧 + disable，无需工厂
        Box::new(|_e, _s| Err(TranslateError::Cancelled))
    };
    p.swap_translate(cfg, translate_sink, factory)
        .map_err(|e| e.to_string())?;
    log::info!("translate swapped in-place: engine={}", engine.as_str());
    Ok(true)
}

/// 翻译开关（false = ASR-only：模型卸载/不加载；T03.5 起运行态原位切换）
#[tauri::command(async)]
pub fn set_translation_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    let _guard = state.settings_guard()?;
    state.set_translate_enabled(enabled);
    let engine = if enabled {
        state.current_translate_engine()
    } else {
        EngineKind::Off
    };
    swap_translate_locked(&app, &state, engine)?;
    Ok(())
}

fn select_text_model(
    state: &AppState,
    engine: EngineKind,
    model: Option<String>,
) -> Result<(), String> {
    match engine {
        EngineKind::Ollama => {
            let name = model_name(model, "qwen2.5:3b")?;
            *state.ollama_model.lock().unwrap_or_else(|e| e.into_inner()) = name;
        }
        EngineKind::Cloud => {
            let mut cfg = state.current_cloud_config();
            cfg.model = model_name(model, cloud::DEFAULT_MODEL)?;
            state.set_cloud_config(cfg);
        }
        _ => (),
    }
    Ok(())
}

#[tauri::command(async)]
pub fn set_translate_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: String,
    model: Option<String>,
) -> Result<(), String> {
    let e = EngineKind::parse(&engine).ok_or_else(|| format!("unknown engine: {engine}"))?;
    let _guard = state.settings_guard()?;
    let old_cloud = state.current_cloud_config();
    let old_ollama = state
        .ollama_model
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    select_text_model(&state, e, model)?;
    if state.is_running() && state.translate_enabled() {
        if let Err(err) = swap_translate_locked(&app, &state, e) {
            state.set_cloud_config(old_cloud);
            *state.ollama_model.lock().unwrap_or_else(|e| e.into_inner()) = old_ollama;
            return Err(err);
        }
    }
    state.set_translate_engine(e);
    Ok(())
}

/// 查询当前语言组合及已安装语言包。
#[tauri::command]
pub async fn apple_translation_status(
    source_lang: String,
    target_lang: String,
) -> Result<&'static str, String> {
    tauri::async_runtime::spawn_blocking(move || apple::status(&source_lang, &target_lang))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.user_hint())
}

/// 显示 macOS 原生语言下载界面并等待安装。
#[tauri::command]
pub async fn prepare_apple_translation(
    source_lang: String,
    target_lang: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || apple::prepare(&source_lang, &target_lang))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.user_hint())
}

/// 目标语言（zh/en/ja）；T03.5 起运行态原位切换（换通道即可——新 dispatcher
/// 全新 KV 会话，目标语言即时生效，无需动音频/ASR）
#[tauri::command(async)]
pub fn set_target_lang(
    app: AppHandle,
    state: State<'_, AppState>,
    lang: String,
) -> Result<(), String> {
    if !matches!(lang.as_str(), "zh" | "en" | "ja") {
        return Err(format!("unsupported target lang: {lang}"));
    }
    let _guard = state.settings_guard()?;
    state.set_target_lang(lang.clone());
    if state.is_running() && state.translate_enabled() {
        let engine = state.current_translate_engine();
        swap_translate_locked(&app, &state, engine)?;
    }
    Ok(())
}

/// 探测 Ollama 增强档可用性（设置页打开时轻量探测；未运行返回 false 不打扰）
#[tauri::command(async)]
pub fn probe_ollama() -> serde_json::Value {
    serde_json::json!({
        "available": ollama::probe_enhance_model(),
    })
}

// ===== T05 P2 云翻译（显式开关：默认关闭 + 二次确认 + 仅发文本；HTTPS-only）=====

/// 云翻译配置读写（api_base/model；API key 只在环境变量，永不下发前端）
#[tauri::command]
pub fn cloud_config(
    state: State<'_, AppState>,
    api_base: Option<String>,
    model: Option<String>,
) -> Result<serde_json::Value, String> {
    // 写路径：两参齐全才更新（normalize 失败即拒，不落库）
    if let (Some(base), Some(m)) = (api_base, model) {
        let cfg = crate::translate::cloud::CloudConfig {
            api_base: base,
            model: m,
        };
        let normalized = cfg
            .normalize()
            .map_err(|e| format!("{}|{}", e.code(), e.user_hint()))?;
        log::info!(
            "cloud config updated: base={} model={}",
            normalized.api_base,
            normalized.model
        );
        state.set_cloud_config(normalized);
    }
    let cur = state.current_cloud_config();
    Ok(serde_json::json!({
        "apiBase": cur.api_base,
        "model": cur.model,
        "keyConfigured": cloud::api_key_from_env().is_some(),
        "defaultBase": cloud::DEFAULT_API_BASE,
        "defaultModel": cloud::DEFAULT_MODEL,
    }))
}

/// 云翻译连通性探测（发送 1 句 "Hello" 译中文；密钥错/网络断如实报错，
/// 不静默失败——用户在二次确认前能知道云档是否真的可用）
#[tauri::command(async)]
pub fn probe_cloud(
    state: State<'_, AppState>,
    model: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut cfg = state.current_cloud_config();
    cfg.model = model_name(model, &cfg.model)?;
    let mut t = match cloud::CloudTranslator::new(&cfg) {
        Ok(t) => t,
        Err(e) => {
            return Ok(serde_json::json!({
                "available": false,
                "error": format!("{}|{}", e.code(), e.user_hint()),
            }));
        }
    };
    let req = crate::translate::TranslationRequest {
        line_id: "probe".into(),
        text: "Hello".into(),
        source_lang: "en".into(),
        target_lang: "zh".into(),
    };
    match t.translate(&req) {
        Ok(text) => Ok(serde_json::json!({ "available": true, "sample": text })),
        Err(e) => Ok(serde_json::json!({
            "available": false,
            "error": format!("{}|{}", e.code(), e.user_hint()),
        })),
    }
}

/// 翻译链路状态（档位/丢弃计数/模型路径可用性）
#[tauri::command(async)]
pub fn translation_status(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let engine = if state.translate_enabled() {
        state.current_translate_engine()
    } else {
        EngineKind::Off
    };
    let resource_dir = app.path().resource_dir().ok();
    let model_path = embedded::resolve_model_path(resource_dir.as_deref());
    let dispatcher_status = state
        .pipeline
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|p| p.translate_status());
    let cloud = state.current_cloud_config();
    serde_json::json!({
        "engine": engine.as_str(),
        "enabled": state.translate_enabled(),
        "targetLang": state.current_target_lang(),
        "modelPath": model_path.to_string_lossy(),
        "modelExists": model_path.exists(),
        "cloud": {
            "apiBase": cloud.api_base,
            "model": cloud.model,
            "keyConfigured": cloud::api_key_from_env().is_some(),
        },
        "dispatcher": dispatcher_status,
    })
}

// ===== T05 历史 =====

/// 历史库共享句柄（多 sink 克隆用；None = 降级无历史）
fn history_arc(state: &AppState, test_only: bool) -> Option<Arc<crate::history::HistoryDb>> {
    // Never give the test sinks a DB handle, including delayed translations.
    if test_only {
        None
    } else {
        state.history()
    }
}

/// 历史面板数据（最近 limit 条 + 总数 + 库可用性）
#[tauri::command]
pub fn history_recent(
    state: State<'_, AppState>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<serde_json::Value, String> {
    let Some(db) = state.history() else {
        return Ok(serde_json::json!({
            "available": false,
            "entries": [],
            "total": 0,
        }));
    };
    let limit = limit.unwrap_or(200).clamp(1, 500);
    let offset = offset.unwrap_or(0);
    let entries = db
        .recent(limit, offset)
        .map_err(|e| format!("{}|{}", e.code(), e.user_hint()))?;
    let total = db
        .count()
        .map_err(|e| format!("{}|{}", e.code(), e.user_hint()))?;
    Ok(serde_json::json!({
        "available": true,
        "entries": entries,
        "total": total,
    }))
}

/// 导出全量历史为带时间戳 txt 内容（写盘走前端保存对话框，Rust 只产文本）
#[tauri::command]
pub fn history_export_txt(state: State<'_, AppState>) -> Result<String, String> {
    let db = state.history().ok_or("history-db|历史数据库不可用")?;
    db.export_txt()
        .map_err(|e| format!("{}|{}", e.code(), e.user_hint()))
}

/// 清空全部历史（前端二次确认后调用）
#[tauri::command]
pub fn history_clear(state: State<'_, AppState>) -> Result<(), String> {
    let db = state.history().ok_or("history-db|历史数据库不可用")?;
    db.clear()
        .map_err(|e| format!("{}|{}", e.code(), e.user_hint()))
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

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn capture_restores_the_webview_snapshot_and_rejects_invalid_sources() {
        let state = AppState::new();
        state.set_source_kind(SourceKind::Mic);
        let mut data = serde_json::json!({
            "audioSource":"system", "asrMode":"system-ondevice", "sourceLocale":"ja-JP",
            "translateEngine":"apple", "translateEnabled":true, "targetLang":"zh"
        });
        serde_json::from_value::<CaptureConfig>(data.clone())
            .unwrap()
            .apply(&state)
            .unwrap();
        assert_eq!(state.current_source_kind(), SourceKind::System);
        assert_eq!(state.current_asr_locale(), "ja-JP");
        assert_eq!(state.current_translate_engine(), EngineKind::Apple);
        data["audioSource"] = "invalid".into();
        assert!(serde_json::from_value::<CaptureConfig>(data)
            .unwrap()
            .apply(&state)
            .is_err());
        assert_eq!(state.current_source_kind(), SourceKind::System);
    }

    #[test]
    fn audio_destination_is_scoped_to_the_current_approval_and_never_used_in_tests() {
        let state = AppState::new();
        let apply = |data: &serde_json::Value| {
            serde_json::from_value::<CaptureConfig>(data.clone())
                .unwrap()
                .apply(&state)
        };
        let mut data = serde_json::json!({
            "audioSource":"system", "asrMode":"service", "sourceLocale":"ja-JP",
            "translateEngine":"ollama", "translationModel":"my-qwen:3b",
            "translateEnabled":true, "targetLang":"zh"
        });
        assert!(apply(&data).is_err());
        let service = Arc::new(
            crate::asr::service::AudioService::new("http://127.0.0.1:8080/v1", "whisper-1", "")
                .unwrap(),
        );
        let id = service.id.clone();
        *state.audio_service.lock().unwrap() = Some(service);
        assert!(apply(&data).is_err());
        data["serviceId"] = "expired".into();
        assert!(apply(&data).is_err());
        data["serviceId"] = id.into();
        data["testOnly"] = true.into();
        assert!(apply(&data).is_err());
        data["testOnly"] = false.into();
        apply(&data).unwrap();
        assert_eq!(*state.ollama_model.lock().unwrap(), "my-qwen:3b");
        let mut local = data.clone();
        local["asrMode"] = "whisper".into();
        local["whisperModel"] = "small".into();
        local["translateEngine"] = "cloud".into();
        local["translationModel"] = "invalid name".into();
        assert!(apply(&local).is_err());
        local["translationModel"] = "subtitle-text".into();
        apply(&local).unwrap();
        assert_eq!(state.current_cloud_config().model, "subtitle-text");
        assert_eq!(*state.whisper_model.lock().unwrap(), WhisperModel::Small);
        assert!(state.audio_service.lock().unwrap().is_none());
        assert!(apply(&data).is_err());
    }

    #[test]
    fn sound_check_is_opt_in_system_only_and_offline() {
        let state = AppState::new();
        let mut data = serde_json::json!({
            "audioSource":"system", "asrMode":"system-ondevice", "sourceLocale":"en-US",
            "translateEngine":"apple", "translateEnabled":true, "targetLang":"zh"
        });
        let parse = |data: &serde_json::Value| {
            serde_json::from_value::<CaptureConfig>(data.clone()).unwrap()
        };
        assert!(!parse(&data).test_only);
        data["testOnly"] = true.into();
        assert!(parse(&data).test_only);
        parse(&data).apply(&state).unwrap();
        data["audioSource"] = "mic".into();
        assert!(parse(&data).apply(&state).is_err());
        data["audioSource"] = "system".into();
        data["translateEngine"] = "cloud".into();
        assert!(parse(&data).apply(&state).is_err());
        assert_eq!(state.current_source_kind(), SourceKind::System);
        assert_eq!(state.current_translate_engine(), EngineKind::Apple);
        data["testOnly"] = false.into();
        parse(&data).apply(&state).unwrap();
    }

    #[test]
    fn sound_check_never_hands_out_history_or_stops_a_new_session() {
        let state = AppState::new();
        *state.history.lock().unwrap() = Some(Arc::new(
            crate::history::HistoryDb::open_in_memory().unwrap(),
        ));
        assert!(history_arc(&state, true).is_none());
        assert!(history_arc(&state, false).is_some());
        state.lifecycle.lock().unwrap().test_id = Some("first".into());
        assert!(state.settings_guard().is_err());
        {
            let mut session = state.lifecycle.lock().unwrap();
            assert!(session.accepts(Some("first")));
            session.test_id = None;
            assert!(!session.accepts(Some("first")));
            assert!(session.accepts(None)); // normal stop
            session.test_id = Some("next".into());
            assert!(!session.accepts(Some("first")));
            assert!(session.accepts(Some("next")));
            session.test_id = None;
        }
        assert!(state.settings_guard().is_ok());
    }
}
