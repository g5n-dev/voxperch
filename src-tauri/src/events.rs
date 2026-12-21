//! Tauri 按 serde 的字段名原样发送事件，需与 src/composables/useSubtitleStream.ts 一致。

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
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
pub struct SubtitleUpdatedPayload {
    pub id: String,
    pub translated_text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AudioLevelPayload {
    pub level: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatPayload {
    pub ts: String,
    pub audio_seconds: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPayload {
    /// 分层错误码（如 speech-permission-denied）
    pub code: String,
    /// 可操作话术（前端 toast 显示）
    pub user_hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn subtitle_events_use_webview_keys_and_keep_the_line_id() {
        let line = SubtitleLinePayload {
            id: "a".into(),
            ts: "2026-12-18T12:00:00Z".into(),
            source_text: "Hello".into(),
            translated_text: None,
        };
        let update = SubtitleUpdatedPayload {
            id: line.id.clone(),
            translated_text: "你好".into(),
        };
        assert_eq!(
            to_value(&line).unwrap(),
            json!({"id":"a", "ts":"2026-12-18T12:00:00Z", "sourceText":"Hello"})
        );
        assert_eq!(
            to_value(update).unwrap(),
            json!({"id":"a", "translatedText":"你好"})
        );
    }

    #[test]
    fn heartbeat_and_error_reach_the_webview() {
        let heartbeat = HeartbeatPayload {
            ts: "2026-12-18T12:00:00Z".into(),
            audio_seconds: 5.25,
        };
        let error = ErrorPayload {
            code: "speech-permission-denied".into(),
            user_hint: "请允许语音识别".into(),
            detail: None,
        };
        assert_eq!(
            to_value(heartbeat).unwrap(),
            json!({"ts":"2026-12-18T12:00:00Z", "audioSeconds":5.25})
        );
        assert_eq!(
            to_value(error).unwrap(),
            json!({"code":"speech-permission-denied", "userHint":"请允许语音识别"})
        );
    }
}
