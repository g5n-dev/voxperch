//! Write-only EventKit access. Draft extraction and the opt-in for automatic creation
//! live in the settings window. Status and save never open a permission prompt.

use rusqlite::{params, Connection};
use std::ffi::{c_char, c_void, CString};
use std::path::Path;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::time::Duration;
use tauri::Manager;

extern "C" {
    fn ls_calendar_status() -> i32;
    fn ls_calendar_authorize(context: *mut c_void, callback: extern "C" fn(*mut c_void, i32));
    fn ls_calendar_create(
        title: *const c_char,
        start_ms: i64,
        end_ms: i64,
        note: *const c_char,
    ) -> i32;
    // CommonCrypto, part of libSystem on macOS.
    fn CC_SHA256(data: *const c_void, len: u32, digest: *mut u8) -> *mut u8;
}

#[derive(serde::Serialize)]
pub struct CalendarStatus {
    authorized: bool,
    denied: bool,
    hint: &'static str,
}

fn status(code: i32) -> CalendarStatus {
    let hint = match code {
        0 => "将写入系统默认日历，不读取已有日程或发送邀请。",
        1 => "请先允许实时字幕添加日历事件。",
        2 => "请在「系统设置 → 隐私与安全性 → 日历」中允许 VoxPerch 添加事件。",
        3 => "此设备限制了日历访问，暂时只能保留草稿。",
        5 => "没有可写入的默认日历，请先在「日历」中设置默认日历。",
        6 => "请检查日程标题和起止时间。",
        7 => "无法保存日程，请检查系统默认日历是否可写。",
        8 => "正在等待日历授权，请先处理系统弹窗。",
        _ => "系统日历暂不可用，已保留草稿。",
    };
    CalendarStatus {
        authorized: code == 0,
        denied: code == 2,
        hint,
    }
}

#[tauri::command]
pub async fn calendar_status() -> CalendarStatus {
    status(unsafe { ls_calendar_status() })
}

extern "C" fn authorization_reply(context: *mut c_void, code: i32) {
    // The Swift task owns the sender until this one callback, including after a timeout.
    let sender = unsafe { Box::from_raw(context.cast::<SyncSender<i32>>()) };
    let _ = sender.send(code);
}

#[tauri::command]
pub async fn authorize_calendar() -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let (sender, receiver) = sync_channel::<i32>(1);
        let context = Box::into_raw(Box::new(sender)).cast();
        unsafe { ls_calendar_authorize(context, authorization_reply) };
        let code = receiver
            .recv_timeout(Duration::from_secs(180))
            .map_err(|_| "等待日历授权超时，请处理系统弹窗后重试。".to_owned())?;
        let result = status(code);
        if result.authorized {
            Ok(true)
        } else {
            Err(result.hint.to_owned())
        }
    })
    .await
    .map_err(|_| "日历授权未完成，请重试。".to_owned())?
}

struct Event {
    title: CString,
    start_ms: i64,
    end_ms: i64,
    note: CString,
    key: String,
}

impl Event {
    fn checked(
        title: &str,
        start_ms: i64,
        end_ms: i64,
        note: &str,
        key: &str,
        now_ms: i64,
    ) -> Result<Self, String> {
        let title = title.trim();
        let key = key.trim();
        // Upper bound is 9999-12-31T23:59:59.999Z. Reject seconds or microseconds passed as ms.
        if title.is_empty()
            || key.is_empty()
            || key.contains('\0')
            || end_ms <= start_ms
            || end_ms > 253_402_300_799_999
        {
            return Err(status(6).hint.to_owned());
        }
        if start_ms <= now_ms {
            return Err("日程开始时间已过，请重新确认时间。".into());
        }
        Ok(Self {
            title: CString::new(title).map_err(|_| "日程标题包含无效字符。")?,
            note: CString::new(note.trim()).map_err(|_| "日程备注包含无效字符。")?,
            start_ms,
            end_ms,
            key: key.into(),
        })
    }

    fn save(&self) -> Result<(), String> {
        let code = unsafe {
            ls_calendar_create(
                self.title.as_ptr(),
                self.start_ms,
                self.end_ms,
                self.note.as_ptr(),
            )
        };
        if code == 0 {
            Ok(())
        } else {
            Err(status(code).hint.to_owned())
        }
    }
}

const TRACKING_ERROR: &str = "无法确认本机的日程写入记录，为避免重复，已暂停添加。";
const PENDING: &str = "该日程正在写入或上次结果未确认，请先在「日历」中核对。";

// Store only fingerprints and a completion bit, never a second copy of the transcript.
fn fingerprint(bytes: &[u8]) -> Result<[u8; 32], String> {
    let len = u32::try_from(bytes.len()).map_err(|_| "日程文本过长。")?;
    let mut digest = [0u8; 32];
    unsafe {
        CC_SHA256(bytes.as_ptr().cast(), len, digest.as_mut_ptr());
    }
    Ok(digest)
}

fn open_receipts(path: &Path) -> Result<Connection, rusqlite::Error> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS calendar_writes(
            request BLOB PRIMARY KEY, identity BLOB NOT NULL UNIQUE,
            saved INTEGER NOT NULL DEFAULT 0
         ) WITHOUT ROWID;",
    )?;
    Ok(db)
}

fn save_once(
    db: &Connection,
    event: &Event,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    let request = fingerprint(event.key.as_bytes())?;
    let mut identity = event.start_ms.to_be_bytes().to_vec();
    identity.extend_from_slice(event.title.as_bytes());
    let identity = fingerprint(&identity)?;

    // Commit a unique reservation BEFORE the non-transactional EventKit call. A crash
    // after EventKit has saved must never result in an automatic second insertion.
    let claimed = db
        .execute(
            "INSERT INTO calendar_writes(request, identity) VALUES (?1, ?2)
         ON CONFLICT DO NOTHING",
            params![&request, &identity],
        )
        .map_err(|_| TRACKING_ERROR)?;
    if claimed == 0 {
        let (saved, identical) = db
            .query_row(
                "SELECT saved, request=?1 AND identity=?2 FROM calendar_writes
             WHERE request=?1 OR identity=?2 LIMIT 1",
                params![&request, &identity],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
            )
            .map_err(|_| PENDING)?;
        return match (saved, identical) {
            (false, _) => Err(PENDING.into()),
            (true, true) => Ok(event.key.clone()),
            (true, false) => {
                Err("该日程编号或相同时间和标题的日程已添加，请在「日历」中核对。".into())
            }
        };
    }
    if let Err(error) = save() {
        db.execute(
            "DELETE FROM calendar_writes WHERE request=?1 AND saved=0",
            [&request],
        )
        .map_err(|_| PENDING)?;
        return Err(error);
    }
    match db.execute(
        "UPDATE calendar_writes SET saved=1 WHERE request=?1",
        [&request],
    ) {
        Ok(1) => Ok(event.key.clone()),
        _ => Err("日程已添加，但本机未能记录结果，请勿重复提交。".into()),
    }
}

#[tauri::command]
pub async fn create_calendar_event(
    app: tauri::AppHandle,
    title: String,
    start_ms: i64,
    end_ms: i64,
    note: String,
    key: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let event = Event::checked(
            &title,
            start_ms,
            end_ms,
            &note,
            &key,
            chrono::Utc::now().timestamp_millis(),
        )?;
        let access = status(unsafe { ls_calendar_status() });
        if !access.authorized {
            return Err(access.hint.into());
        }
        let dir = app.path().app_data_dir().map_err(|_| TRACKING_ERROR)?;
        std::fs::create_dir_all(&dir).map_err(|_| TRACKING_ERROR)?;
        let db = open_receipts(&dir.join("calendar-writes.sqlite3")).map_err(|_| TRACKING_ERROR)?;
        save_once(&db, &event, || event.save())
    })
    .await
    .map_err(|_| "日程写入中断，请在「日历」中核对。".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const NOW: i64 = 1_900_000_000_000;
    const START: i64 = NOW + 3_600_000;
    const END: i64 = START + 1_800_000;

    fn sample(key: &str) -> Event {
        Event::checked("设计评审", START, END, "仅用于测试", key, NOW).unwrap()
    }

    #[test]
    fn status_does_not_treat_pending_or_denied_as_permission() {
        assert!(status(0).authorized);
        for code in [1, 2, 3, 4, 5, 6, 7, 8, -1] {
            assert!(!status(code).authorized);
            assert_eq!(status(code).denied, code == 2);
            assert!(!status(code).hint.is_empty());
        }
        assert!(status(2).hint.contains("系统设置"));
    }

    #[test]
    fn rejects_invalid_dates_ids_and_nul_before_any_calendar_operation() {
        assert!(Event::checked("会議", START, END, "", "meeting-1", NOW).is_ok());
        for (title, start, end, note, id) in [
            ("  ", START, END, "", "a"),
            ("会議", NOW, END, "", "a"),
            ("会議", START, START, "", "a"),
            ("会議", END, START, "", "a"),
            ("会議", START / 1000, END / 1000, "", "a"),
            ("会議", START * 1000, END * 1000, "", "a"),
            ("会議", START, END, "", "\n"),
            ("会議", START, END, "a\0b", "a"),
            ("会\0議", START, END, "", "a"),
        ] {
            assert!(Event::checked(title, start, end, note, id, NOW).is_err());
        }
    }

    #[test]
    fn failed_save_can_retry_but_success_is_idempotent_even_with_a_new_caption_id() {
        let db = open_receipts(Path::new(":memory:")).unwrap();
        let event = sample("a");
        let calls = Cell::new(0);
        let save = || {
            calls.set(calls.get() + 1);
            Ok(())
        };
        assert_eq!(
            save_once(&db, &event, || Err("拒绝".into())).unwrap_err(),
            "拒绝"
        );
        assert_eq!(save_once(&db, &event, save).unwrap(), "a");
        assert_eq!(save_once(&db, &event, save).unwrap(), "a");
        assert!(save_once(&db, &sample("b"), save).is_err());
        let changed = Event::checked("另一件事", START, END, "", "a", NOW).unwrap();
        assert!(save_once(&db, &changed, save).is_err());
        let other = Event::checked("另一件事", START, END, "", "b", NOW).unwrap();
        assert_eq!(save_once(&db, &other, save).unwrap(), "b");
        assert_eq!(calls.get(), 2);
        let sizes: (usize, usize) = db
            .query_row(
                "SELECT length(request), length(identity) FROM calendar_writes LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(sizes, (32, 32));
    }

    #[test]
    fn concurrent_request_cannot_create_again_even_across_connections_and_relaunch() {
        let path = std::env::temp_dir().join(format!("ls-calendar-{}.db", ulid::Ulid::new()));
        let db = open_receipts(&path).unwrap();
        let (started, wait) = sync_channel(1);
        let (resume, paused) = sync_channel(1);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let writer = open_receipts(&path).unwrap();
                save_once(&writer, &sample("a"), move || {
                    started.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(())
                })
            });
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let pending = save_once(&db, &sample("a"), || panic!("second writer"));
            assert_eq!(pending.unwrap_err(), PENDING);
            resume.send(()).unwrap();
            assert_eq!(worker.join().unwrap().unwrap(), "a");
        });
        drop(db);
        let reopened = open_receipts(&path).unwrap();
        assert_eq!(
            save_once(&reopened, &sample("a"), || panic!("duplicate")).unwrap(),
            "a"
        );
        drop(reopened);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn interrupted_acknowledgement_never_blindly_retries_the_external_write() {
        let db = open_receipts(Path::new(":memory:")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER no_ack BEFORE UPDATE ON calendar_writes
             BEGIN SELECT RAISE(FAIL, 'disk unavailable'); END;",
        )
        .unwrap();
        assert!(save_once(&db, &sample("a"), || Ok(()))
            .unwrap_err()
            .contains("已添加"));
        let retry = save_once(&db, &sample("a"), || {
            panic!("duplicate after failed receipt")
        });
        assert_eq!(retry.unwrap_err(), PENDING);
    }

    #[test]
    fn authorization_callback_is_safe_after_receiver_has_timed_out() {
        let (tx, rx) = sync_channel::<i32>(1);
        drop(rx);
        authorization_reply(Box::into_raw(Box::new(tx)).cast(), 2);
    }
}
