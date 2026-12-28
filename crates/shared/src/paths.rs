use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, MAX_PATH};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

pub const APP_DATA_DIR_NAME: &str = "LeishenHelperV4";
pub const AUTOSTART_REG_NAME: &str = "LeishenHelperV4";
pub const V32_REG_SUBKEY: &str = r"Software\LeiTimeLocal";

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join(APP_DATA_DIR_NAME);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn db_path() -> PathBuf {
    data_dir().join("leishen_v4.db")
}

pub fn is_valid_leishen_dir(dir: &Path) -> bool {
    if !dir.is_absolute() {
        return false;
    }
    let s = dir.to_string_lossy();
    if s.starts_with(r"\\") {
        return false;
    }
    dir.join("leigod.exe").is_file()
        && (dir.join("leigod_launcher.exe").is_file()
            || dir.join("resources").join("app.asar").is_file())
}

fn dir_from_exe_string(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find(".exe")?;
    let exe = PathBuf::from(&trimmed[..idx + 4]);
    let parent = exe.parent()?.to_path_buf();
    if is_valid_leishen_dir(&parent) {
        Some(parent)
    } else {
        None
    }
}

fn read_reg_sz(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    unsafe {
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let val: Vec<u16> = value_name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut reg_type = REG_SZ;
        let mut buf = vec![0u8; 2048];
        let mut len = buf.len() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || len < 2 {
            return None;
        }
        let wide: Vec<u16> = buf[..(len as usize)]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&wide))
    }
}

pub fn query_process_image_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; MAX_PATH as usize * 2];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..size as usize])))
    }
}

pub fn detect_leishen_from_running() -> Option<PathBuf> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name_len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
                if name.eq_ignore_ascii_case("leigod.exe")
                    || name.eq_ignore_ascii_case("leigod_launcher.exe")
                {
                    if let Some(path) = query_process_image_path(entry.th32ProcessID) {
                        if let Some(parent) = path.parent() {
                            if is_valid_leishen_dir(parent) {
                                found = Some(parent.to_path_buf());
                                break;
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
        found
    }
}

pub fn detect_leishen_from_registry() -> Option<PathBuf> {
    let hives = [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER];
    let prefixes = [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\",
    ];

    for hive in hives {
        for prefix in prefixes {
            for exe in ["leigod.exe", "leigod_launcher.exe"] {
                let key = format!(r"{}App Paths\{}", prefix, exe);
                if let Some(val) = read_reg_sz(hive, &key, "") {
                    if let Some(dir) = dir_from_exe_string(&val) {
                        return Some(dir);
                    }
                }
            }

            let uninstall_path = format!("{}Uninstall", prefix);
            unsafe {
                let sub: Vec<u16> = uninstall_path.encode_utf16().chain(std::iter::once(0)).collect();
                let mut hkey = HKEY::default();
                if RegOpenKeyExW(hive, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
                    continue;
                }
                let mut idx = 0u32;
                let mut name_buf = [0u16; 256];
                loop {
                    let mut name_len = name_buf.len() as u32;
                    if RegEnumKeyExW(
                        hkey,
                        idx,
                        windows::core::PWSTR(name_buf.as_mut_ptr()),
                        &mut name_len,
                        None,
                        windows::core::PWSTR::null(),
                        None,
                        None,
                    )
                    .is_err()
                    {
                        break;
                    }
                    idx += 1;
                    let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                    let full = format!(r"{}\{}", uninstall_path, sub_name);
                    if let Some(disp) = read_reg_sz(hive, &full, "DisplayName") {
                        let lower = disp.to_ascii_lowercase();
                        if disp.contains("雷神加速器") || lower.contains("leigod") {
                            if let Some(loc) = read_reg_sz(hive, &full, "InstallLocation") {
                                let p = PathBuf::from(loc.trim().trim_matches('"'));
                                if is_valid_leishen_dir(&p) {
                                    let _ = RegCloseKey(hkey);
                                    return Some(p);
                                }
                            }
                            for field in ["DisplayIcon", "UninstallString"] {
                                if let Some(val) = read_reg_sz(hive, &full, field) {
                                    if let Some(dir) = dir_from_exe_string(&val) {
                                        let _ = RegCloseKey(hkey);
                                        return Some(dir);
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = RegCloseKey(hkey);
            }
        }
    }
    None
}

/// Auto-discover Leishen Accelerator install directory without modifying any shortcuts or files.
pub fn auto_locate_leishen(saved_override: Option<&str>) -> Option<PathBuf> {
    if let Some(ov) = saved_override {
        let p = PathBuf::from(ov);
        if is_valid_leishen_dir(&p) {
            return Some(p);
        }
    }
    if let Some(p) = detect_leishen_from_running() {
        return Some(p);
    }
    if let Some(p) = detect_leishen_from_registry() {
        return Some(p);
    }
    // Check V3.2 saved registry path if present (read-only)
    if let Some(v32) = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "ClientFolder") {
        let p = PathBuf::from(v32);
        if is_valid_leishen_dir(&p) {
            return Some(p);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        for rel in [r"Programs\LeiGod_Acc", "LeiGod_Acc", "leigod"] {
            let p = local.join(rel);
            if is_valid_leishen_dir(&p) {
                return Some(p);
            }
        }
    }
    for letter in b'C'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        let root_path = Path::new(&root);
        if !root_path.exists() {
            continue;
        }
        for parent in ["Program Files (x86)", "Program Files", "", "Games", "游戏", "Program"] {
            for folder in ["LeiGod_Acc", "LeiGod", "雷神加速器"] {
                let p = if parent.is_empty() {
                    root_path.join(folder)
                } else {
                    root_path.join(parent).join(folder)
                };
                if is_valid_leishen_dir(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Set or clear HKCU\Software\Microsoft\Windows\CurrentVersion\Run\LeishenHelperV4
pub fn set_autostart(enabled: bool, daemon_exe: &Path) -> Result<(), String> {
    unsafe {
        let sub: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Run"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_WRITE, &mut hkey)
            .ok()
            .map_err(|e| format!("无法打开开机自启注册表项: {}", e))?;

        let name: Vec<u16> = AUTOSTART_REG_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        let res = if enabled {
            let cmd = format!("\"{}\" --autostart", daemon_exe.display());
            let data: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("写入开机自启失败: {}", e))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        res
    }
}

pub fn is_autostart_enabled() -> bool {
    read_reg_sz(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        AUTOSTART_REG_NAME,
    )
    .is_some()
}

/// Read legacy V3.2 settings from HKCU\Software\LeiTimeLocal (non-destructive, read-only).
pub struct LegacyV32Settings {
    pub exit_wait_minutes: Option<u32>,
    pub start_wait_minutes: Option<u32>,
    pub disabled: Option<bool>,
    pub pos_x: Option<i32>,
    pub pos_y: Option<i32>,
    pub pause_on_shutdown: Option<bool>,
    pub client_folder: Option<String>,
}

pub fn read_v32_registry_settings() -> Option<LegacyV32Settings> {
    let delay = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "Delay")
        .and_then(|s| s.parse::<u32>().ok());
    let start_delay = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "StartDelay")
        .and_then(|s| s.parse::<u32>().ok());
    let disabled = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "Disabled").map(|s| s == "1");
    let pos_x = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "PositionX")
        .and_then(|s| s.parse::<i32>().ok());
    let pos_y = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "PositionY")
        .and_then(|s| s.parse::<i32>().ok());
    let no_shutdown =
        read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "NoShutdownPause").map(|s| s != "1");
    let client_folder = read_reg_sz(HKEY_CURRENT_USER, V32_REG_SUBKEY, "ClientFolder")
        .filter(|s| !s.trim().is_empty());

    if delay.is_none()
        && start_delay.is_none()
        && disabled.is_none()
        && pos_x.is_none()
        && client_folder.is_none()
    {
        return None;
    }

    Some(LegacyV32Settings {
        exit_wait_minutes: delay,
        start_wait_minutes: start_delay,
        disabled,
        pos_x,
        pos_y,
        pause_on_shutdown: no_shutdown,
        client_folder,
    })
}
