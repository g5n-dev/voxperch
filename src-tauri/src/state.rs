//! AppState：管道句柄 + 会话状态（T02 起挂真实 Pipeline）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::asr::AsrMode;
use crate::audio::SourceKind;
use crate::pipeline::PipelineSlot;

/// 全局应用状态（Builder.manage 挂载）
pub struct AppState {
    /// 捕获管道（启停互斥由内层 Mutex 保护）
    pub pipeline: PipelineSlot,
    /// 当前选中的音频源（前端切换时更新；管道重启时生效）
    pub source_kind: Mutex<SourceKind>,
    /// 识别语言（BCP 47，如 "zh-CN"；R9 实测后为用户设置项）
    pub asr_locale: Mutex<String>,
    /// 识别模式（system-auto / system-ondevice）
    pub asr_mode: Mutex<AsrMode>,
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
            source_kind: Mutex::new(SourceKind::System),
            asr_locale: Mutex::new("zh-CN".to_string()),
            asr_mode: Mutex::new(AsrMode::SystemAuto),
            running: AtomicBool::new(false),
        }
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
        *self
            .source_kind
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = kind;
    }

    pub fn current_asr_locale(&self) -> String {
        self.asr_locale
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_asr_locale(&self, locale: String) {
        *self
            .asr_locale
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = locale;
    }

    pub fn current_asr_mode(&self) -> AsrMode {
        *self.asr_mode.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_asr_mode(&self, mode: AsrMode) {
        *self.asr_mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    }
}
