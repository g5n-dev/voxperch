//! 历史层（T05）：HistoryStore trait + rusqlite 实现（db.rs）。
//!
//! 约定（架构工程约定）：final 定稿入库（source_text + ts）、译文按 ULID 回填；
//! partial 不入库。所有写路径 best-effort——历史失败绝不打断字幕流（记日志）。

pub mod db;

pub use db::HistoryDb;

use crate::events::{SubtitleLinePayload, SubtitleUpdatedPayload};

/// 历史存储接口（测试可注入）
pub trait HistoryStore: Send + Sync + 'static {
    /// final 定稿入库（无译文）；id 已存在时幂等忽略
    fn insert_line(&self, line: &SubtitleLinePayload) -> Result<(), HistoryError>;
    /// 译文回填（按 ULID）
    fn update_translation(&self, updated: &SubtitleUpdatedPayload) -> Result<(), HistoryError>;
    /// 最近 limit 条（时间升序）；offset 翻页
    fn recent(&self, limit: u32, offset: u32) -> Result<Vec<HistoryEntry>, HistoryError>;
    /// 当前总行数
    fn count(&self) -> Result<u64, HistoryError>;
    /// 全量导出为带时间戳 txt（时间升序）
    fn export_txt(&self) -> Result<String, HistoryError>;
    /// 清空全部历史（二次确认后调用）
    fn clear(&self) -> Result<(), HistoryError>;
}

/// 历史行（查询/导出用）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    /// ISO 8601 UTC（final 定稿时刻）
    pub ts: String,
    pub source_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated_text: Option<String>,
}

/// 历史层错误（thiserror 分层 → error 事件 {code,userHint,detail}）
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    /// 数据库打开/初始化失败（磁盘满/权限等）
    #[error("历史数据库不可用: {0}")]
    Db(String),
}

impl HistoryError {
    pub fn code(&self) -> &'static str {
        "history-db"
    }

    pub fn user_hint(&self) -> String {
        match self {
            Self::Db(_) => "字幕历史暂不可用（不影响实时字幕）".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn history_rows_match_live_subtitle_keys_after_translation() {
        let db = HistoryDb::open_in_memory().unwrap();
        let mut line = SubtitleLinePayload {
            id: "a".into(),
            ts: "2026-12-18T12:00:00Z".into(),
            source_text: "Hello".into(),
            translated_text: None,
        };
        db.insert_line(&line).unwrap();
        assert_eq!(
            to_value(db.recent(1, 0).unwrap()).unwrap(),
            json!([{"id":"a", "ts":line.ts, "sourceText":"Hello"}])
        );
        let update = SubtitleUpdatedPayload {
            id: line.id.clone(),
            translated_text: "你好".into(),
        };
        db.update_translation(&update).unwrap();
        line.translated_text = Some(update.translated_text);
        let rows = to_value(db.recent(1, 0).unwrap()).unwrap();
        assert_eq!(rows[0]["translatedText"], "你好");
        assert_eq!(rows[0], to_value(line).unwrap());
    }
}
