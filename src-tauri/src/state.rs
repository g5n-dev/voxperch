//! AppState（T01 占位：T02 起挂 PipelineHandle，T03 起挂翻译引擎句柄）。

use std::sync::Mutex;

/// 全局应用状态（T02 pipeline 接入时挂到 Builder.manage）
#[allow(dead_code)]
#[derive(Default)]
pub struct AppState {
    /// 捕获会话状态（T02 pipeline 接管后替换为管道句柄）
    pub pipeline: Mutex<PipelineHandle>,
}

/// 管道句柄占位（T02 实现真实启停/线程拓扑；T01 仅保留接口形态）
#[derive(Default)]
pub struct PipelineHandle {
    pub running: bool,
}

// T02 pipeline 接入前的预留接口，显式放行 dead_code
#[allow(dead_code)]
impl PipelineHandle {
    pub fn start(&mut self) {
        self.running = true;
    }

    pub fn stop(&mut self) {
        self.running = false;
    }
}
