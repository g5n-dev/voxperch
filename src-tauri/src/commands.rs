//! #[tauri::command] 控制面（请求-响应）；数据推送一律走 events.rs 事件。

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State, Window};

use crate::audio::{self, AudioError, SourceKind};
use crate::events::{
    ErrorPayload, SubtitleUpdatedPayload, EVENT_AUDIO_LEVEL, EVENT_ERROR, EVENT_HEARTBEAT,
    EVENT_SUBTITLE_PARTIAL, EVENT_SUBTITLE_LINE, EVENT_SUBTITLE_UPDATED,
};
use crate::history::HistoryStore;
use crate::pipeline::backpressure::{TranslateDispatcher, TranslateSink};
use crate::pipeline::{EventSink, Pipeline, TranslateConfig, WATCHDOG_CHECK_INTERVAL};
use crate::state::AppState;
use crate::translate::embedded::{self, EmbeddedTranslator};
use crate::translate::ollama::{self, OllamaTranslator};
use crate::translate::{cloud, EngineKind, TranslateError, Translator};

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

/// ASR 状态（授权 + 当前配置 + 语言能力；T04 起 + whisper 模型就绪态）
#[tauri::command]
pub fn asr_status(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let auth = crate::asr::system::authorization_status();
    let locale = state.current_asr_locale();
    // 语言能力（onDevice）单查——全量枚举走 asr_locales（设置页懒加载）
    let on_device = crate::asr::system::locale_ondevice(&locale);
    let whisper_ready = crate::asr::whisper_model::model_ready(&whisper_models_dir(&app));
    serde_json::json!({
        "authStatus": auth.as_str(),
        "locale": locale,
        "mode": state.current_asr_mode().as_str(),
        "localeOnDevice": on_device,
        "whisperReady": whisper_ready,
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

/// 设置识别模式（system-auto / system-ondevice / whisper）；运行中热重启生效
/// （T04 起 whisper 为真实档位——引擎切换 = 管道 ASR 线程重建，音频流短暂重启）
#[tauri::command]
pub fn set_asr_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<(), String> {
    let m = crate::asr::AsrMode::parse(&mode)
        .ok_or_else(|| format!("unknown asr mode: {mode}"))?;
    // whisper 档前置校验：模型未就绪直接拒绝（不打断当前运行中的识别）
    if m == crate::asr::AsrMode::Whisper {
        let dir = whisper_models_dir(&app);
        if !crate::asr::whisper_model::model_ready(&dir) {
            return Err(
                "whisper-model-missing|whisper 模型未下载，请先在设置页下载（约 148MB）"
                    .to_string(),
            );
        }
    }
    let was_running = state.is_running();
    if was_running {
        stop_capture(state.clone())?;
    }
    state.set_asr_mode(m);
    if was_running {
        start_capture(app, state)?;
    }
    Ok(())
}

// ===== T04 whisper 高精度档 =====

/// whisper 模型下载状态查询（设置页档位卡数据源）
#[tauri::command]
pub fn whisper_model_status(app: AppHandle, state: State<'_, AppState>) -> serde_json::Value {
    let dir = whisper_models_dir(&app);
    let running = *state.whisper_download.state.lock().unwrap_or_else(|e| e.into_inner())
        == crate::asr::whisper_model::DownloadState::Running;
    let progress = state
        .whisper_download
        .progress
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    serde_json::json!({
        "ready": crate::asr::whisper_model::model_ready(&dir),
        "modelPath": crate::asr::whisper_model::model_path(&dir).to_string_lossy(),
        "modelSize": crate::asr::whisper_model::MODEL_SIZE,
        "downloading": running,
        "progress": progress,
    })
}

/// 开始下载 whisper 模型（后台线程 + 断点续传 + 进度事件 whisper-model-progress）
#[tauri::command]
pub fn whisper_model_download(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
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
    crate::asr::whisper_model::start_download(&dir, &state.whisper_download_arc()).map_err(|e| {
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

/// 组装翻译引擎工厂（embedded / ollama / cloud；off 档调用方不应走到）
fn make_engine_factory_boxed(
    app: &AppHandle,
    state: &AppState,
    engine: EngineKind,
) -> Result<crate::pipeline::backpressure::EngineFactory, String> {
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
        EngineKind::Cloud => {
            let cfg = state.current_cloud_config();
            Ok(Box::new(move |_kind, sink| {
                Ok(TranslateDispatcher::start(EngineKind::Cloud, sink, move || {
                    cloud::CloudTranslator::new(&cfg)
                }))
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
) -> Result<(), String> {
    let kind = state.current_source_kind();
    let mut source = audio::create_source(kind);
    let sink: Box<dyn EventSink + Send + 'static> = Box::new(TauriEventSink {
        app: app.clone(),
        history: history_arc(state),
    });
    // T04：whisper 档 ASR locale 编码为 "模型路径::语言"（pipeline 分流用）；
    // 模型未就绪时前置失败（不启动管道，错误直达用户）
    let mode = state.current_asr_mode();
    let asr = if mode == crate::asr::AsrMode::Whisper {
        let dir = whisper_models_dir(app);
        if !crate::asr::whisper_model::model_ready(&dir) {
            let payload = ErrorPayload {
                code: "whisper-model-missing".into(),
                user_hint: "whisper 模型未下载，请到设置页先下载模型（约 148MB）".into(),
                detail: None,
            };
            let _ = app.emit(EVENT_ERROR, payload.clone());
            return Err(format!("{}|{}", payload.code, payload.user_hint));
        }
        // whisper 语言映射：asr_locale（BCP 47，如 zh-CN）取主语言子 tag（zh/en/ja…）
        let lang = state
            .current_asr_locale()
            .split('-')
            .next()
            .unwrap_or("en")
            .to_string();
        Some((
            crate::asr::whisper_model::model_path(&dir).to_string_lossy().to_string() + "::" + &lang,
            mode,
        ))
    } else {
        Some((state.current_asr_locale(), mode))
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
                // 源语言从 ASR locale 确定性派生（含 whisper 复合编码）
                source_lang: crate::translate::derive_source_lang(&asr.as_ref().map(|(l, _)| l.clone()).unwrap_or_default()),
                target_lang: state.current_target_lang(),
            }),
            Some(factory),
        )
    } else {
        (None, None)
    };
    let translate_sink: Arc<dyn TranslateSink> = Arc::new(TauriTranslateSink {
        app: app.clone(),
        history: history_arc(state),
    });
    let translate_cfg_for_pipeline = translate_cfg.clone();
    let engine_factory = engine_factory
        .unwrap_or_else(|| Box::new(|_e, _s| Err(TranslateError::Cancelled)));
    match Pipeline::start_with_budget(
        source.as_mut(),
        sink,
        asr,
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

/// supervisor 巡检（T03.5 watchdog，D8；Iteration #20 起决策走 pipeline::watchdog
/// 纯函数——decide 判停 + patrol 执行）：Running 态下心跳停滞超阈值且音频帧停滞
/// 超阈值（真实停摆特征——静音场景 tap 仍持续供帧，不会误伤）→ 消耗重启预算后
/// stop+start 重建管道（含识别器重启与 TCC 状态随 start_session 重查）；
/// 预算耗尽则停管道置 error 态通知用户。
/// 启动宽限：uptime < 20s 不判停（嵌入式模型冷加载可达 10s+）。
fn watchdog_check(app: &AppHandle, state: &AppState) {
    use crate::pipeline::watchdog::{decide, WatchdogAction, WatchdogInput, WatchdogParams};
    let mut slot = state.pipeline.inner.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = slot.as_mut() else { return };
    if !state.is_running() {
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
            state.set_running(false);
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
            log::warn!("watchdog: pipeline stalled — restarting (budget left: {})", p.restart_budget());
            if !p.consume_restart_budget() {
                p.stop();
                state.set_running(false);
                drop(slot);
                let _ = app.emit(
                    EVENT_ERROR,
                    ErrorPayload {
                        code: "pipeline-watchdog-gave-up".into(),
                        user_hint: "字幕管道多次自动恢复失败，已停止。请重新开始捕获或重启应用".into(),
                        detail: None,
                    },
                );
                return;
            }
            // 预算跨重建继承（Iteration #20 根因修复）：新管道带上旧管道余量，
            // 防持续故障下每次重建预算重置导致 GiveUp 死码、无限重启风暴
            let inherited = p.restart_budget();
            p.stop();
            state.set_running(false);
            drop(slot);
            match start_pipeline_locked(app, state, Some(inherited)) {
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

/// 启动捕获（幂等：已运行直接返回 ok；T02.5 起含 ASR 管道，T03 起含翻译 dispatcher；
/// T03.5 起 supervisor 线程随首个管道启动，进程生命周期常驻）
#[tauri::command]
pub fn start_capture(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.is_running() {
        return Ok(());
    }
    ensure_supervisor_running(&app);
    start_pipeline_locked(&app, &state, None)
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

// ===== T03 翻译控制（T03.5 起运行态切换走原位 swap，不中断音频/ASR 流）=====

/// 运行中管道原位切换翻译链路；返回 true = 走了 swap 路径（false = 管道未运行）
fn swap_translate_locked(
    app: &AppHandle,
    state: &AppState,
    engine: EngineKind,
) -> Result<bool, String> {
    let mut slot = state.pipeline.inner.lock().unwrap_or_else(|e| e.into_inner());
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
        history: history_arc(state),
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
#[tauri::command]
pub fn set_translation_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    state.set_translate_enabled(enabled);
    let engine = if enabled {
        state.current_translate_engine()
    } else {
        EngineKind::Off
    };
    swap_translate_locked(&app, &state, engine)?;
    Ok(())
}

/// 翻译引擎档位（embedded / ollama）；运行态原位切换 = 停旧引擎线程 + 起新引擎（≤10s）
#[tauri::command]
pub fn set_translate_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    engine: String,
) -> Result<(), String> {
    let e = EngineKind::parse(&engine).ok_or_else(|| format!("unknown engine: {engine}"))?;
    state.set_translate_engine(e);
    if state.is_running() && state.translate_enabled() {
        swap_translate_locked(&app, &state, e)?;
    }
    Ok(())
}

/// 目标语言（zh/en/ja）；T03.5 起运行态原位切换（换通道即可——新 dispatcher
/// 全新 KV 会话，目标语言即时生效，无需动音频/ASR）
#[tauri::command]
pub fn set_target_lang(
    app: AppHandle,
    state: State<'_, AppState>,
    lang: String,
) -> Result<(), String> {
    if !matches!(lang.as_str(), "zh" | "en" | "ja") {
        return Err(format!("unsupported target lang: {lang}"));
    }
    state.set_target_lang(lang.clone());
    if state.is_running() && state.translate_enabled() {
        let engine = state.current_translate_engine();
        swap_translate_locked(&app, &state, engine)?;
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
#[tauri::command]
pub fn probe_cloud(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let cfg = state.current_cloud_config();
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
fn history_arc(state: &AppState) -> Option<Arc<crate::history::HistoryDb>> {
    state.history()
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
    let db = state
        .history()
        .ok_or("history-db|历史数据库不可用")?;
    db.export_txt()
        .map_err(|e| format!("{}|{}", e.code(), e.user_hint()))
}

/// 清空全部历史（前端二次确认后调用）
#[tauri::command]
pub fn history_clear(state: State<'_, AppState>) -> Result<(), String> {
    let db = state
        .history()
        .ok_or("history-db|历史数据库不可用")?;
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
