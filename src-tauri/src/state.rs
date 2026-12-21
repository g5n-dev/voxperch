//! AppState：管道句柄 + 会话状态（T02 起挂真实 Pipeline；T03 增翻译设置；
//! T05 增历史库句柄）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::asr::AsrMode;
use crate::audio::SourceKind;
use crate::pipeline::PipelineSlot;
use crate::translate::EngineKind;

/// The capture mutex protects both pipeline transitions and test ownership.
/// A delayed stop must check the ID and tear down the pipeline under one lock.
#[derive(Default)]
pub struct CaptureSession {
    pub test_id: Option<String>,
}

impl CaptureSession {
    pub fn accepts(&self, test_id: Option<&str>) -> bool {
        test_id.is_none() || self.test_id.as_deref() == test_id
    }
}

/// 全局应用状态（Builder.manage 挂载）
pub struct AppState {
    /// 捕获管道（启停互斥由内层 Mutex 保护）
    pub pipeline: PipelineSlot,
    /// Serializes capture restarts and watchdog recovery across IPC worker threads.
    pub lifecycle: Mutex<CaptureSession>,
    pub shortcut_ready: AtomicBool,
    /// 当前选中的音频源（前端切换时更新；管道重启时生效）
    pub source_kind: Mutex<SourceKind>,
    /// 识别语言（BCP 47，如 "zh-CN"；R9 实测后为用户设置项）
    pub asr_locale: Mutex<String>,
    /// 识别模式（system-auto / system-ondevice）
    pub asr_mode: Mutex<AsrMode>,
    pub whisper_model: Mutex<crate::asr::whisper_model::WhisperModel>,
    pub audio_service: Mutex<Option<std::sync::Arc<crate::asr::service::AudioService>>>,
    pub ollama_model: Mutex<String>,
    /// 翻译开关（T03：false = ASR-only，模型不加载）
    pub translate_enabled: Mutex<bool>,
    /// 翻译引擎档位
    pub translate_engine: Mutex<EngineKind>,
    /// 目标语言简码（zh/en/ja）
    pub target_lang: Mutex<String>,
    /// 云翻译配置（T05 P2：api_base/model 可持久化部分；API key 只在环境变量）
    pub cloud_config: std::sync::Mutex<crate::translate::cloud::CloudConfig>,
    /// 历史库（T05：内层 None = 打开失败已降级——字幕流不受影响，面板如实提示；
    /// Mutex 是 setup 期注入所需——manage 在 Builder 链先挂占位，setup 里 app data dir 可用后填充）
    pub history: std::sync::Mutex<Option<std::sync::Arc<crate::history::HistoryDb>>>,
    /// whisper 模型下载状态（T04：单下载实例互斥 + 进度查询；Arc 供下载线程共享）
    pub whisper_download: std::sync::Arc<crate::asr::whisper_model::DownloadHandle>,
    /// 便捷状态查询（与前端 SessionState 对齐的字符串由命令层映射）
    pub running: AtomicBool,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        Self {
            pipeline: PipelineSlot::default(),
            lifecycle: Mutex::new(CaptureSession::default()),
            shortcut_ready: AtomicBool::new(false),
            source_kind: Mutex::new(SourceKind::System),
            asr_locale: Mutex::new("en-US".to_string()),
            asr_mode: Mutex::new(AsrMode::SystemOnDevice),
            whisper_model: Mutex::default(),
            audio_service: Mutex::default(),
            ollama_model: Mutex::new("qwen2.5:3b".into()),
            translate_enabled: Mutex::new(true),
            translate_engine: Mutex::new(EngineKind::Apple),
            target_lang: Mutex::new("zh".to_string()),
            cloud_config: std::sync::Mutex::new(crate::translate::cloud::CloudConfig::default()),
            history: Mutex::new(None),
            whisper_download: std::sync::Arc::new(
                crate::asr::whisper_model::DownloadHandle::default(),
            ),
            running: AtomicBool::new(false),
        }
    }

    /// whisper 下载句柄（命令层/下载线程共享）
    pub fn whisper_download_arc(
        &self,
    ) -> std::sync::Arc<crate::asr::whisper_model::DownloadHandle> {
        std::sync::Arc::clone(&self.whisper_download)
    }

    /// 历史库句柄（T05：setup 注入后可用；降级态返回 None）
    pub fn history(&self) -> Option<std::sync::Arc<crate::history::HistoryDb>> {
        self.history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Ordinary hot switches are serialized as before. A temporary sound
    /// check keeps its input, offline engine and history policy until stop.
    pub fn settings_guard(&self) -> Result<std::sync::MutexGuard<'_, CaptureSession>, String> {
        let session = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        if session.test_id.is_some() {
            return Err("请等试音结束后再调整识别或翻译设置。".into());
        }
        Ok(session)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn set_running(&self, v: bool) {
        self.running.store(v, Ordering::Release);
    }

    pub fn current_source_kind(&self) -> SourceKind {
        *self.source_kind.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_source_kind(&self, kind: SourceKind) {
        *self.source_kind.lock().unwrap_or_else(|e| e.into_inner()) = kind;
    }

    pub fn current_asr_locale(&self) -> String {
        self.asr_locale
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_asr_locale(&self, locale: String) {
        *self.asr_locale.lock().unwrap_or_else(|e| e.into_inner()) = locale;
    }

    pub fn current_asr_mode(&self) -> AsrMode {
        *self.asr_mode.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_asr_mode(&self, mode: AsrMode) {
        *self.asr_mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    }

    pub fn translate_enabled(&self) -> bool {
        *self
            .translate_enabled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_translate_enabled(&self, v: bool) {
        *self
            .translate_enabled
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = v;
    }

    pub fn current_translate_engine(&self) -> EngineKind {
        *self
            .translate_engine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_translate_engine(&self, engine: EngineKind) {
        *self
            .translate_engine
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = engine;
    }

    pub fn current_target_lang(&self) -> String {
        self.target_lang
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_target_lang(&self, lang: String) {
        *self.target_lang.lock().unwrap_or_else(|e| e.into_inner()) = lang;
    }

    /// 云翻译配置快照（T05 P2）
    pub fn current_cloud_config(&self) -> crate::translate::cloud::CloudConfig {
        self.cloud_config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 云翻译配置更新（normalize 已在命令层校验；失败不落库）
    pub fn set_cloud_config(&self, cfg: crate::translate::cloud::CloudConfig) {
        *self.cloud_config.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
    }
}
