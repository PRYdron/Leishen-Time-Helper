use chrono::{Duration, Local};
use leishen_shared::security::SecretToken;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION_MODIFIED, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum LogEvent {
    LoginOrLogout { pid: u32 },
    ManualTimeOp { pid: u32, is_pause: bool },
    AllTasksDone { pid: u32 },
    AccelStatusChange {
        pid: u32,
        status: String,
        game_id: i64,
        game_name: String,
        is_free: bool,
        token: Option<SecretToken>,
    },
    ParseError { pid: u32, detail: String },
    LogTruncated,
}

pub struct LogFeed {
    folder: PathBuf,
    offsets: HashMap<PathBuf, u64>,
}

impl LogFeed {
    pub fn new(leishen_root: &Path) -> Self {
        Self {
            folder: leishen_root.join("resources").join("llogs"),
            offsets: HashMap::new(),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn rewind(&mut self) {
        self.offsets.clear();
    }

    pub fn read_new_events(
        &mut self,
        valid_pids: &HashSet<u32>,
        tracked_pids: &HashSet<u32>,
    ) -> Result<Vec<LogEvent>, String> {
        if !self.folder.is_dir() {
            return Err("雷神日志目录不存在".to_string());
        }
        let mut events = Vec::new();
        let today = Local::now().date_naive();
        let days = [today - Duration::days(1), today];

        for day in days {
            let path = self.folder.join(format!("main-{}.log", day.format("%Y-%m-%d")));
            if !path.is_file() {
                continue;
            }
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
                .open(&path)
                .map_err(|e| format!("无法读取日志文件: {}", e))?;

            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            let off = self.offsets.get(&path).copied().unwrap_or(0);
            let mut start_off = off;
            if len < start_off {
                start_off = 0;
                events.push(LogEvent::LogTruncated);
            }
            if len == start_off {
                continue;
            }
            file.seek(SeekFrom::Start(start_off))
                .map_err(|e| format!("定位日志偏移失败: {}", e))?;

            let mut buf = vec![0u8; 65536];
            let mut partial = Vec::new();
            let mut cursor = start_off;
            loop {
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                let mut seg_start = 0;
                for i in 0..n {
                    if buf[i] == b'\n' {
                        partial.extend_from_slice(&buf[seg_start..i]);
                        let line = String::from_utf8_lossy(&partial).trim_end_matches('\r').to_string();
                        if let Some(ev) = parse_log_line(&line, valid_pids, tracked_pids) {
                            events.push(ev);
                        }
                        cursor += (i - seg_start + 1) as u64;
                        self.offsets.insert(path.clone(), cursor);
                        partial.clear();
                        seg_start = i + 1;
                    }
                }
                partial.extend_from_slice(&buf[seg_start..n]);
                cursor += (n - seg_start) as u64;
                if partial.len() > 16_000_000 {
                    return Err("单行日志超过安全上限".to_string());
                }
            }
        }
        Ok(events)
    }
}

pub fn parse_log_line(
    line: &str,
    valid_pids: &HashSet<u32>,
    tracked_pids: &HashSet<u32>,
) -> Option<LogEvent> {
    const MARK: &str = "[accelerating-status-change]";
    let is_login = line.contains("ipc handle login ") || line.contains("ipc handle logout ");
    let is_manual_pause = line.contains("ipc handle pause-user-time");
    let is_manual_recover = line.contains("ipc handle recover-user-time");
    let is_done = line.contains("[accelerating-all-task-done]");
    let is_status = line.contains(MARK);

    if !is_login && !is_manual_pause && !is_manual_recover && !is_done && !is_status {
        return None;
    }

    // Format: [PID][YYYY-MM-DD HH:MM:SS.mmm] ...
    if !line.starts_with('[') {
        return None;
    }
    let close_pid = line.find(']')?;
    let pid: u32 = line[1..close_pid].parse().ok()?;
    if !valid_pids.is_empty() && !valid_pids.contains(&pid) && !tracked_pids.contains(&pid) {
        return None;
    }

    if is_login {
        return Some(LogEvent::LoginOrLogout { pid });
    }
    if is_manual_pause || is_manual_recover {
        return Some(LogEvent::ManualTimeOp {
            pid,
            is_pause: is_manual_pause,
        });
    }
    if is_done {
        return Some(LogEvent::AllTasksDone { pid });
    }

    let mark_pos = line.find(MARK)?;
    let brace_rel = line[mark_pos + MARK.len()..].find('{')?;
    let json_slice = &line[mark_pos + MARK.len() + brace_rel..];
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_slice) else {
        return Some(LogEvent::ParseError {
            pid,
            detail: "加速事件 JSON 解析失败".to_string(),
        });
    };
    let status = val.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let Some(opt) = val.get("option").and_then(|v| v.as_object()) else {
        return Some(LogEvent::ParseError {
            pid,
            detail: "加速事件缺少 option 字段".to_string(),
        });
    };
    let game_id = opt
        .get("game_id")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(0);
    let game_name = opt
        .get("game_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if game_id <= 0 || game_name.is_empty() {
        return Some(LogEvent::ParseError {
            pid,
            detail: "加速事件 game_id 或 game_name 无效".to_string(),
        });
    }
    let is_free = opt
        .get("isFreeTime")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let token = opt
        .get("account_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(SecretToken::new);

    Some(LogEvent::AccelStatusChange {
        pid,
        status,
        game_id,
        game_name,
        is_free,
        token,
    })
}

/// Spawns a kernel-event-driven directory watcher (`ReadDirectoryChangesW`) on `resources\llogs`.
/// Consumes ~0.00% CPU while idle and immediately signals the daemon loop whenever Leishen writes a log line.
pub fn spawn_dir_watcher(folder: PathBuf, stop: Arc<AtomicBool>, wake_tx: Sender<()>) {
    let _ = thread::Builder::new()
        .name("log-dir-watcher".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if !folder.is_dir() {
                    thread::sleep(std::time::Duration::from_secs(3));
                    continue;
                }
                let wide: Vec<u16> = folder
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let handle = unsafe {
                    CreateFileW(
                        PCWSTR(wide.as_ptr()),
                        FILE_LIST_DIRECTORY.0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        None,
                        OPEN_EXISTING,
                        FILE_FLAG_BACKUP_SEMANTICS,
                        HANDLE::default(),
                    )
                };
                let Ok(dir_handle) = handle else {
                    thread::sleep(std::time::Duration::from_secs(3));
                    continue;
                };
                if dir_handle == INVALID_HANDLE_VALUE {
                    thread::sleep(std::time::Duration::from_secs(3));
                    continue;
                }

                let mut buf = [0u8; 4096];
                let mut bytes_returned = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    let ok = unsafe {
                        ReadDirectoryChangesW(
                            dir_handle,
                            buf.as_mut_ptr() as *mut _,
                            buf.len() as u32,
                            false,
                            FILE_NOTIFY_CHANGE_LAST_WRITE
                                | FILE_NOTIFY_CHANGE_SIZE
                                | FILE_NOTIFY_CHANGE_FILE_NAME,
                            Some(&mut bytes_returned),
                            None,
                            None,
                        )
                    };
                    if ok.is_err() {
                        break;
                    }
                    let _ = FILE_ACTION_MODIFIED;
                    if wake_tx.send(()).is_err() {
                        break;
                    }
                }
                unsafe {
                    let _ = CloseHandle(dir_handle);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_leigod_log_lines() {
        let mut valid = HashSet::new();
        valid.insert(24020);
        let tracked = HashSet::new();

        let line = r#"[24020][2026-12-27 22:39:58.885] [debug] notify [accelerating-status-change] {"id":"2106","status":"running","option":{"game_id":2106,"game_name":"鹅鸭杀","isFreeTime":false,"account_token":"tok123"}}"#;
        match parse_log_line(line, &valid, &tracked) {
            Some(LogEvent::AccelStatusChange {
                pid,
                status,
                game_id,
                game_name,
                is_free,
                token,
            }) => {
                assert_eq!(pid, 24020);
                assert_eq!(status, "running");
                assert_eq!(game_id, 2106);
                assert_eq!(game_name, "鹅鸭杀");
                assert!(!is_free);
                assert_eq!(token.unwrap().expose(), "tok123");
            }
            other => panic!("unexpected: {:?}", other),
        }

        let done = "[24020][2026-12-27 22:42:44.139] [debug] notify [accelerating-all-task-done] null";
        assert!(matches!(
            parse_log_line(done, &valid, &tracked),
            Some(LogEvent::AllTasksDone { pid: 24020 })
        ));
    }
}
