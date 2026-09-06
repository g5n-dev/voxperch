//! AppState：管道句柄 + 会话状态（T02 起挂真实 Pipeline）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::audio::SourceKind;
use crate::pipeline::PipelineSlot;

/// 全局应用状态（Builder.manage 挂载）
pub struct AppState {
    /// 捕获管道（启停互斥由内层 Mutex 保护）
    pub pipeline: PipelineSlot,
    /// 当前选中的音频源（前端切换时更新；管道重启时生效）
    pub source_kind: Mutex<SourceKind>,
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
}
