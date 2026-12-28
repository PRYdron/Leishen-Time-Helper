use leishen_shared::games::{find_rule, is_launcher_process};
use leishen_shared::paths::query_process_image_path;
use leishen_shared::protocol::RunningProcessItem;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SetForegroundWindow, ShowWindowAsync, SW_RESTORE, SW_SHOWNORMAL,
};

pub fn find_pids_by_exe_name(target_exe: &str) -> HashSet<u32> {
    let mut out = HashSet::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if name.eq_ignore_ascii_case(target_exe) {
                    out.insert(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub fn leishen_client_pids() -> HashSet<u32> {
    find_pids_by_exe_name("leigod.exe")
}

pub fn is_leishen_launcher_running() -> bool {
    !find_pids_by_exe_name("leigod_launcher.exe").is_empty()
}

/// Snapshot process base names (without `.exe`) and first matching PID.
/// Called ONLY on-demand when an active game needs matching, never in an idle loop.
pub fn snapshot_process_names_and_pids() -> (HashSet<String>, HashMap<String, u32>) {
    let mut names = HashSet::new();
    let mut pids = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return (names, pids);
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let raw = String::from_utf16_lossy(&entry.szExeFile[..len]);
                let base = raw
                    .trim_end_matches(".exe")
                    .trim_end_matches(".EXE")
                    .to_string();
                if !base.is_empty() {
                    pids.entry(base.to_ascii_lowercase())
                        .or_insert(entry.th32ProcessID);
                    names.insert(base);
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    (names, pids)
}

/// Check if a specific PID is still alive with O(1) kernel wait (zero process enumeration!).
pub fn is_pid_alive(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let status = WaitForSingleObject(h, 0);
        let _ = CloseHandle(h);
        // WAIT_TIMEOUT (0x102) means process has not signaled exit -> still alive
        status.0 == 0x0000_0102
    }
}

/// Spawn a zero-CPU kernel wait thread that immediately fires `on_exit` when `pid` exits.
pub fn watch_pid_exit<F>(pid: u32, on_exit: F)
where
    F: FnOnce(u32) + Send + 'static,
{
    let _ = std::thread::Builder::new()
        .name(format!("pid-wait-{}", pid))
        .spawn(move || {
            let handle: Option<HANDLE> = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok() };
            if let Some(h) = handle {
                unsafe {
                    let _ = WaitForSingleObject(h, u32::MAX);
                    let _ = CloseHandle(h);
                }
                on_exit(pid);
            }
        });
}

/// Task-manager style running process list for the current user session, ranked for a given game.
pub fn list_running_processes(
    game_name: &str,
    bound_exe: &str,
    query: &str,
) -> Vec<RunningProcessItem> {
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut own_session = 0u32;
    unsafe {
        let _ = ProcessIdToSessionId(own_pid, &mut own_session);
    }

    // Collect top-level visible window titles by PID
    let mut titles: HashMap<u32, String> = HashMap::new();
    unsafe {
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return BOOL(1);
            }
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return BOOL(1);
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let got = GetWindowTextW(hwnd, &mut buf);
            if got > 0 {
                let text = String::from_utf16_lossy(&buf[..got as usize]);
                let map = &mut *(lparam.0 as *mut HashMap<u32, String>);
                map.entry(pid).or_insert(text);
            }
            BOOL(1)
        }
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut titles as *mut _ as isize));
    }

    let rule = find_rule(game_name);
    let q_lower = query.trim().to_ascii_lowercase();
    let bound_clean = bound_exe
        .trim()
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE");

    let mut items = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return items;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid >= 5 && pid != own_pid {
                    let mut sess = 0u32;
                    let _ = ProcessIdToSessionId(pid, &mut sess);
                    if sess == own_session {
                        let len = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let raw = String::from_utf16_lossy(&entry.szExeFile[..len]);
                        let base = raw
                            .trim_end_matches(".exe")
                            .trim_end_matches(".EXE")
                            .to_string();
                        if !base.is_empty() {
                            let title = titles.get(&pid).cloned().unwrap_or_default();
                            let launcher = is_launcher_process(&base);
                            let exe_path = query_process_image_path(pid)
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default();

                            let matches_query = q_lower.is_empty()
                                || base.to_ascii_lowercase().contains(&q_lower)
                                || title.to_ascii_lowercase().contains(&q_lower)
                                || pid.to_string().contains(&q_lower);

                            if matches_query {
                                let is_bound = !bound_clean.is_empty()
                                    && base.eq_ignore_ascii_case(bound_clean);
                                let is_rule_hit = !launcher
                                    && (base.eq_ignore_ascii_case(game_name)
                                        || rule.map_or(false, |r| {
                                            r.exe_names
                                                .iter()
                                                .any(|e| e.eq_ignore_ascii_case(&base))
                                        })
                                        || (!game_name.is_empty()
                                            && title
                                                .to_ascii_lowercase()
                                                .contains(&game_name.to_ascii_lowercase())));

                                let rank = if is_bound {
                                    0
                                } else if is_rule_hit {
                                    1
                                } else if !launcher && !title.is_empty() {
                                    2
                                } else if !launcher {
                                    3
                                } else {
                                    4
                                };

                                items.push(RunningProcessItem {
                                    pid,
                                    name: base,
                                    exe_path,
                                    window_title: title,
                                    is_launcher: launcher,
                                    rank,
                                });
                            }
                        }
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    items.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    items
}

/// Bring existing Leishen window to foreground, or launch official `leigod_launcher.exe` / `leigod.exe`.
pub fn open_or_focus_leishen(root: &Path) -> Result<(), String> {
    let pids = leishen_client_pids();
    if !pids.is_empty() {
        struct FocusCtx {
            pids: HashSet<u32>,
            focused: bool,
        }
        let mut ctx = FocusCtx {
            pids,
            focused: false,
        };
        unsafe {
            unsafe extern "system" fn focus_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
                let ctx = &mut *(lparam.0 as *mut FocusCtx);
                let mut pid = 0u32;
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if !ctx.pids.contains(&pid) {
                    return BOOL(1);
                }
                let len = GetWindowTextLengthW(hwnd);
                if len <= 0 {
                    return BOOL(1);
                }
                let mut buf = vec![0u16; (len as usize) + 1];
                let got = GetWindowTextW(hwnd, &mut buf);
                let title = String::from_utf16_lossy(&buf[..got as usize]);
                if title.contains("雷神加速器") || title.to_ascii_lowercase().contains("leigod") {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                    }
                    if SetForegroundWindow(hwnd).as_bool() {
                        ctx.focused = true;
                        return BOOL(0);
                    }
                }
                BOOL(1)
            }
            let _ = EnumWindows(Some(focus_proc), LPARAM(&mut ctx as *mut _ as isize));
        }
        if ctx.focused {
            return Ok(());
        }
    }

    let launcher = root.join("leigod_launcher.exe");
    let target = if launcher.is_file() {
        launcher
    } else {
        root.join("leigod.exe")
    };
    if !target.is_file() {
        return Err("未找到雷神主程序，请检查安装目录".to_string());
    }
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    let file_w: Vec<u16> = target
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dir_w: Vec<u16> = root
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let res = ShellExecuteW(
            HWND::default(),
            PCWSTR(op.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR(dir_w.as_ptr()),
            SW_SHOWNORMAL,
        );
        if (res.0 as usize) <= 32 {
            return Err("启动雷神加速器失败".to_string());
        }
    }
    Ok(())
}
