//! rusqlite 历史库（T05）：单文件 history.db（app data dir），WAL 模式，
//! 同步 NORMAL（字幕写入低频——每句一次，WAL 足以扛住且掉电安全）。

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::{HistoryEntry, HistoryError, HistoryStore};
use crate::events::{SubtitleLinePayload, SubtitleUpdatedPayload};

/// 面向前端/测试的构造入口（commands 用；跨线程共享走 Arc）
pub struct HistoryDb {
    /// 线程安全连接句柄（rusqlite Connection 本身 Send 但非 Sync；
    /// Tauri State 需要 Sync → 持 Mutex）
    conn: std::sync::Mutex<Connection>,
    #[allow(dead_code)]
    path: PathBuf,
}

impl HistoryDb {
    /// 打开（或创建）历史库并初始化 schema（幂等）
    pub fn open(path: &Path) -> Result<Self, HistoryError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)
            .map_err(|e| HistoryError::Db(format!("open {}: {e}", path.display())))?;
        Self::init(conn, path.to_path_buf())
    }

    /// 内存库（单测/冒烟）
    pub fn open_in_memory() -> Result<Self, HistoryError> {
        let conn = Connection::open_in_memory()
            .map_err(|e| HistoryError::Db(format!("in-memory: {e}")))?;
        Self::init(conn, PathBuf::from(":memory:"))
    }

    fn init(conn: Connection, path: PathBuf) -> Result<Self, HistoryError> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS subtitle_lines (
                 id            TEXT PRIMARY KEY,
                 ts            TEXT NOT NULL,
                 source_text   TEXT NOT NULL,
                 translated_text TEXT,
                 translated_at TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_subtitle_lines_ts ON subtitle_lines(ts);",
        )
        .map_err(|e| HistoryError::Db(format!("init schema: {e}")))?;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
            path,
        })
    }
}

impl HistoryStore for HistoryDb {
    fn insert_line(&self, line: &SubtitleLinePayload) -> Result<(), HistoryError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT OR IGNORE INTO subtitle_lines (id, ts, source_text, translated_text, translated_at)
             VALUES (?1, ?2, ?3, ?4, NULL)",
            rusqlite::params![
                line.id,
                line.ts,
                line.source_text,
                line.translated_text,
            ],
        )
        .map_err(|e| HistoryError::Db(format!("insert: {e}")))?;
        Ok(())
    }

    fn update_translation(&self, updated: &SubtitleUpdatedPayload) -> Result<(), HistoryError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE subtitle_lines SET translated_text = ?1, translated_at = ?2 WHERE id = ?3",
            rusqlite::params![
                updated.translated_text,
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                updated.id,
            ],
        )
        .map_err(|e| HistoryError::Db(format!("update translation: {e}")))?;
        Ok(())
    }

    fn recent(&self, limit: u32, offset: u32) -> Result<Vec<HistoryEntry>, HistoryError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT id, ts, source_text, translated_text FROM subtitle_lines
                 ORDER BY rowid DESC LIMIT ?1 OFFSET ?2",
            )
            .map_err(|e| HistoryError::Db(format!("prepare recent: {e}")))?;
        let rows = stmt
            .query_map(
                rusqlite::params![limit, offset],
                |row| {
                    Ok(HistoryEntry {
                        id: row.get(0)?,
                        ts: row.get(1)?,
                        source_text: row.get(2)?,
                        translated_text: row.get(3)?,
                    })
                },
            )
            .map_err(|e| HistoryError::Db(format!("query recent: {e}")))?;
        // DESC 取最近 limit 条，再反转为时间升序（面板从上往下=从旧到新）
        let mut out: Vec<HistoryEntry> = rows.flatten().collect();
        out.reverse();
        Ok(out)
    }

    fn count(&self) -> Result<u64, HistoryError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row("SELECT COUNT(*) FROM subtitle_lines", [], |row| {
            row.get::<_, i64>(0)
        })
        .map(|n| n as u64)
        .map_err(|e| HistoryError::Db(format!("count: {e}")))
    }

    fn export_txt(&self) -> Result<String, HistoryError> {
        let entries = self.recent(u32::MAX, 0)?;
        let mut out = String::with_capacity(entries.len() * 128);
        out.push_str("# Live Subtitles 历史导出\n\n");
        for e in entries {
            out.push_str(&format!("[{}] {}\n", e.ts, e.source_text));
            if let Some(t) = e.translated_text {
                out.push_str(&format!("    → {}\n", t));
            }
        }
        Ok(out)
    }

    fn clear(&self) -> Result<(), HistoryError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM subtitle_lines", [])
            .map_err(|e| HistoryError::Db(format!("clear: {e}")))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, text: &str) -> SubtitleLinePayload {
        SubtitleLinePayload {
            id: id.into(),
            ts: format!("2026-09-08T00:00:0{}Z", id.len() % 10),
            source_text: text.into(),
            translated_text: None,
        }
    }

    #[test]
    fn insert_query_roundtrip() {
        let db = HistoryDb::open_in_memory().expect("open");
        db.insert_line(&line("a", "hello")).expect("insert a");
        db.insert_line(&line("b", "world")).expect("insert b");
        let entries = db.recent(10, 0).expect("recent");
        assert_eq!(entries.len(), 2);
        // 升序（先 a 后 b）
        assert_eq!(entries[0].id, "a");
        assert_eq!(entries[1].id, "b");
        assert_eq!(db.count().expect("count"), 2);
    }

    #[test]
    fn insert_idempotent_on_same_ulid() {
        let db = HistoryDb::open_in_memory().expect("open");
        db.insert_line(&line("a", "hello")).expect("insert");
        db.insert_line(&line("a", "hello")).expect("re-insert");
        assert_eq!(db.count().expect("count"), 1, "同 ULID 幂等");
    }

    #[test]
    fn update_translation_fills_by_ulid() {
        let db = HistoryDb::open_in_memory().expect("open");
        db.insert_line(&line("a", "hello")).expect("insert");
        db.update_translation(&SubtitleUpdatedPayload {
            id: "a".into(),
            translated_text: "你好".into(),
        })
        .expect("update");
        let entries = db.recent(10, 0).expect("recent");
        assert_eq!(entries[0].translated_text.as_deref(), Some("你好"));
        // 不存在的 ULID 更新静默（0 行受影响不算错）
        db.update_translation(&SubtitleUpdatedPayload {
            id: "nope".into(),
            translated_text: "x".into(),
        })
        .expect("update missing ok");
    }

    #[test]
    fn recent_desc_fetch_then_asc_return() {
        let db = HistoryDb::open_in_memory().expect("open");
        for i in 0..5 {
            db.insert_line(&line(&format!("l{i}"), "x")).expect("insert");
        }
        // 最近 2 条 = 最新的 l3、l4，且升序返回
        let entries = db.recent(2, 0).expect("recent");
        assert_eq!(
            entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["l3", "l4"]
        );
    }

    #[test]
    fn export_and_clear() {
        let db = HistoryDb::open_in_memory().expect("open");
        db.insert_line(&line("a", "hello world")).expect("insert");
        db.update_translation(&SubtitleUpdatedPayload {
            id: "a".into(),
            translated_text: "你好世界".into(),
        })
        .expect("update");
        let txt = db.export_txt().expect("export");
        assert!(txt.contains("hello world"));
        assert!(txt.contains("你好世界"));
        assert!(txt.contains("→"));
        db.clear().expect("clear");
        assert_eq!(db.count().expect("count"), 0);
        assert_eq!(db.export_txt().expect("export").matches('\n').count(), 2);
    }

    #[test]
    fn disk_roundtrip_reopen_keeps_data() {
        // 真实磁盘路径冒烟：WAL 落盘 + 重新打开数据仍在（T05 验收：库文件在 app data dir）
        let dir = std::env::temp_dir().join(format!("ls-history-smoke-{}", std::process::id()));
        let path = dir.join("history.db");
        let _ = std::fs::remove_dir_all(&dir);
        {
            let db = HistoryDb::open(&path).expect("open disk");
            db.insert_line(&line("a", "disk hello")).expect("insert");
            db.update_translation(&SubtitleUpdatedPayload {
                id: "a".into(),
                translated_text: "磁盘你好".into(),
            })
            .expect("update");
        }
        // 重新打开（模拟重启）
        let db2 = HistoryDb::open(&path).expect("reopen");
        assert_eq!(db2.count().expect("count"), 1);
        let entries = db2.recent(10, 0).expect("recent");
        assert_eq!(entries[0].source_text, "disk hello");
        assert_eq!(entries[0].translated_text.as_deref(), Some("磁盘你好"));
        // schema 幂等（二次 open 不炸）
        let _ = HistoryDb::open(&path).expect("idempotent schema");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
