//! 事件常量与 payload（前后端唯一对齐面，前端 src/composables/useSubtitleStream.ts）。
//! T01 定义齐全；T02 起推送 audio-level/heartbeat，T02.5 起推送 subtitle-*。

// 常量与 payload 为 T02/T02.5/T03 预留（当前阶段尚无发送方），显式放行 dead_code
#![allow(dead_code)]

use serde::{Deserialize, Serialize};

/// 当前行 partial 实时刷新（D5 第一级；不入库不送翻译）
pub const EVENT_SUBTITLE_PARTIAL: &str = "subtitle-partial";
/// final 定稿入列（第二级；入库 + 送翻译）
pub const EVENT_SUBTITLE_LINE: &str = "subtitle-line";
/// 译文原位回填（第三级；按 ULID 关联）
pub const EVENT_SUBTITLE_UPDATED: &str = "subtitle-updated";
/// 音频电平（0.0–1.0 RMS，UI 波形）
pub const EVENT_AUDIO_LEVEL: &str = "audio-level";
/// 管道心跳（每 5s，D8 watchdog 用）
pub const EVENT_HEARTBEAT: &str = "heartbeat";
/// 错误事件（thiserror 分层 → {code,userHint,detail}）
pub const EVENT_ERROR: &str = "error";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SubtitlePartialPayload {
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SubtitleLinePayload {
    /// ULID：final 与译文回填共用同一 ID
    pub id: String,
    /// ISO 8601 UTC
    pub ts: String,
    pub source_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated_text: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SubtitleUpdatedPayload {
    pub id: String,
    pub translated_text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioLevelPayload {
    pub level: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HeartbeatPayload {
    pub ts: String,
    pub audio_seconds: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ErrorPayload {
    /// 分层错误码（如 speech-permission-denied）
    pub code: String,
    /// 可操作话术（前端 toast 显示）
    pub user_hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}
