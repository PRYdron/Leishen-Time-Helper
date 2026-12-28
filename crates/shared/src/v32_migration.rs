use crate::config::AppConfig;
use crate::paths::{data_dir, is_valid_leishen_dir, query_process_image_path, V32_REG_SUBKEY};
use crate::protocol::{GameBindingItem, ModifiedShortcutInfo, V32ConflictStatus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, MAX_PATH};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};

pub const V32_AUTOSTART_NAME: &str = "LeiTimeLocal";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct V32RawSettings {
    pub raw_values: BTreeMap<String, String>,
    pub exit_wait_minutes: Option<u32>,
    pub start_wait_minutes: Option<u32>,
    pub disabled: Option<bool>,
    pub mute: Option<bool>,
    pub pause_on_shutdown: Option<bool>,
    pub power_result: Option<String>,
    pub pos_x: Option<i32>,
    pub pos_y: Option<i32>,
    pub client_folder: Option<String>,
    pub game_bindings: BTreeMap<i64, String>,
    pub v32_autostart_cmd: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutBackupEntry {
    pub original_path: String,
    pub backup_copy_path: String,
    pub previous_target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct V32MigrationBackup {
    pub created_at: String,
    pub pre_migration_config: AppConfig,
    pub pre_migration_bindings: Vec<GameBindingItem>,
    pub v32_raw_snapshot: V32RawSettings,
    pub shortcut_backups: Vec<ShortcutBackupEntry>,
    pub disabled_v32_autostart_cmd: Option<String>,
}

pub fn migration_backup_dir() -> PathBuf {
    data_dir().join("v32_migration_backup")
}

pub fn migration_backup_manifest() -> PathBuf {
    migration_backup_dir().join("migration_backup.json")
}

/// Enumerate ALL values under `HKCU\Software\LeiTimeLocal` (including all `Game<ID>` keys,
/// `Delay`, `StartDelay`, `Disabled`, `Mute`, `NoShutdownPause`, `PowerResult`, `PositionX/Y`, `ClientFolder`).
pub fn read_complete_v32_settings() -> Option<V32RawSettings> {
    let mut raw_values = BTreeMap::new();
    unsafe {
        let sub: Vec<u16> = V32_REG_SUBKEY
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut idx = 0u32;
        let mut name_buf = [0u16; 256];
        let mut data_buf = [0u8; 4096];
        loop {
            let mut name_len = name_buf.len() as u32;
            let mut data_len = data_buf.len() as u32;
            let mut val_type = REG_VALUE_TYPE(0);
            let err = RegEnumValueW(
                hkey,
                idx,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                Some(&mut val_type.0),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            );
            if err.is_err() {
                break;
            }
            idx += 1;
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let val_str = if val_type == REG_SZ && data_len >= 2 {
                let wide: Vec<u16> = data_buf[..(data_len as usize)]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&u| u != 0)
                    .collect();
                String::from_utf16_lossy(&wide)
            } else if data_len == 4 {
                let n = u32::from_le_bytes([data_buf[0], data_buf[1], data_buf[2], data_buf[3]]);
                n.to_string()
            } else {
                continue;
            };
            raw_values.insert(name, val_str);
        }
        let _ = RegCloseKey(hkey);
    }

    if raw_values.is_empty() {
        return None;
    }

    Some(parse_v32_raw_map(raw_values, read_v32_autostart_value()))
}

pub fn parse_v32_raw_map(
    raw_values: BTreeMap<String, String>,
    v32_autostart_cmd: Option<String>,
) -> V32RawSettings {
    let mut game_bindings = BTreeMap::new();
    for (k, v) in &raw_values {
        if let Some(rest) = k.strip_prefix("Game") {
            if let Ok(gid) = rest.parse::<i64>() {
                let clean = v
                    .trim()
                    .trim_end_matches(".exe")
                    .trim_end_matches(".EXE")
                    .to_string();
                if !clean.is_empty() {
                    game_bindings.insert(gid, clean);
                }
            }
        }
    }

    V32RawSettings {
        exit_wait_minutes: raw_values.get("Delay").and_then(|s| s.parse().ok()),
        start_wait_minutes: raw_values.get("StartDelay").and_then(|s| s.parse().ok()),
        disabled: raw_values.get("Disabled").map(|s| s == "1"),
        mute: raw_values.get("Mute").map(|s| s == "1"),
        pause_on_shutdown: raw_values.get("NoShutdownPause").map(|s| s != "1"),
        power_result: raw_values
            .get("PowerResult")
            .filter(|s| !s.trim().is_empty())
            .cloned(),
        pos_x: raw_values.get("PositionX").and_then(|s| s.parse().ok()),
        pos_y: raw_values.get("PositionY").and_then(|s| s.parse().ok()),
        client_folder: raw_values
            .get("ClientFolder")
            .filter(|s| !s.trim().is_empty())
            .cloned(),
        game_bindings,
        v32_autostart_cmd,
        raw_values,
    }
}

pub fn apply_v32_to_config(cfg: &mut AppConfig, v32: &V32RawSettings) {
    if let Some(d) = v32.exit_wait_minutes {
        cfg.rules.exit_wait_minutes = d.clamp(1, 60);
    }
    if let Some(sd) = v32.start_wait_minutes {
        if sd == 0 {
            cfg.rules.wait_for_start_enabled = false;
        } else {
            cfg.rules.wait_for_start_enabled = true;
            cfg.rules.wait_for_start_minutes = sd.clamp(1, 60);
        }
    }
    if let Some(dis) = v32.disabled {
        cfg.rules.master_enabled = !dis;
    }
    if let Some(mute) = v32.mute {
        let alerts = !mute;
        cfg.notifications.notify_countdown = alerts;
        cfg.notifications.notify_pause_success = alerts;
        cfg.notifications.restore_overlay_on_alert = alerts;
    }
    if let Some(ps) = v32.pause_on_shutdown {
        cfg.rules.pause_on_shutdown = ps;
    }
    if v32.pos_x.is_some() {
        cfg.overlay.pos_x = v32.pos_x;
    }
    if v32.pos_y.is_some() {
        cfg.overlay.pos_y = v32.pos_y;
    }
    if let Some(ref cf) = v32.client_folder {
        cfg.leishen_path_override = Some(cf.clone());
    }
    cfg.migrated_from_v32 = true;
    cfg.sanitize();
}

pub fn read_v32_autostart_value() -> Option<String> {
    unsafe {
        let sub: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Run"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let val: Vec<u16> = V32_AUTOSTART_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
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

pub fn set_v32_autostart_value(cmd: Option<&str>) -> Result<(), String> {
    unsafe {
        let sub: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Run"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_WRITE, &mut hkey)
            .ok()
            .map_err(|e| format!("无法打开 Run 注册表项: {}", e))?;
        let name: Vec<u16> = V32_AUTOSTART_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let res = if let Some(c) = cmd {
            let data: Vec<u16> = c.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("恢复 V3.2 自启项失败: {}", e))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        res
    }
}

/// Detect running V3.2 processes (`雷神时长助手.exe` or `LeiTime.exe`).
pub fn find_running_v32_pids() -> Vec<u32> {
    let mut out = Vec::new();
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
                if name.eq_ignore_ascii_case("雷神时长助手.exe")
                    || name.eq_ignore_ascii_case("LeiTime.exe")
                {
                    out.push(entry.th32ProcessID);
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

/// Ask running V3.2 processes to exit cleanly via WM_CLOSE (never hard-kills unless needed).
pub fn gracefully_close_v32_processes(pids: &[u32]) {
    if pids.is_empty() {
        return;
    }
    struct CloseCtx<'a> {
        pids: &'a [u32],
    }
    let mut ctx = CloseCtx { pids };
    unsafe {
        unsafe extern "system" fn cb(
            hwnd: windows::Win32::Foundation::HWND,
            lparam: windows::Win32::Foundation::LPARAM,
        ) -> windows::Win32::Foundation::BOOL {
            let ctx = &*(lparam.0 as *const CloseCtx);
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if ctx.pids.contains(&pid) {
                let _ = PostMessageW(
                    hwnd,
                    WM_CLOSE,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
            windows::Win32::Foundation::BOOL(1)
        }
        let _ = EnumWindows(Some(cb), windows::Win32::Foundation::LPARAM(&mut ctx as *mut _ as isize));
    }
}

pub fn read_lnk_target(lnk_path: &Path) -> Option<String> {
    if !lnk_path.is_file() {
        return None;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Option<String> {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let pf: IPersistFile = link.cast().ok()?;
            let wide: Vec<u16> = lnk_path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
            let mut buf = [0u16; MAX_PATH as usize * 2];
            link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        })();
        CoUninitialize();
        result
    }
}

pub fn write_lnk_target(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<(), String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink COM 失败: {}", e))?;
            let t_w: Vec<u16> = target_exe
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let d_w: Vec<u16> = working_dir
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let desc_w: Vec<u16> = description
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let empty: Vec<u16> = vec![0];
            link.SetPath(PCWSTR(t_w.as_ptr()))
                .map_err(|e| format!("SetPath 失败: {}", e))?;
            link.SetArguments(PCWSTR(empty.as_ptr()))
                .map_err(|e| format!("SetArguments 失败: {}", e))?;
            link.SetWorkingDirectory(PCWSTR(d_w.as_ptr()))
                .map_err(|e| format!("SetWorkingDirectory 失败: {}", e))?;
            link.SetDescription(PCWSTR(desc_w.as_ptr()))
                .map_err(|e| format!("SetDescription 失败: {}", e))?;
            link.SetIconLocation(PCWSTR(t_w.as_ptr()), 0)
                .map_err(|e| format!("SetIconLocation 失败: {}", e))?;
            let pf: IPersistFile = link
                .cast()
                .map_err(|e| format!("QueryInterface IPersistFile 失败: {}", e))?;
            let save_w: Vec<u16> = lnk_path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            pf.Save(PCWSTR(save_w.as_ptr()), true)
                .map_err(|e| format!("保存快捷方式失败: {}", e))?;
            Ok(())
        })();
        CoUninitialize();
        res
    }
}

fn is_v32_hijacked_target(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    lower.ends_with("雷神时长助手.exe") || lower.ends_with("leitime.exe")
}

/// Detect V3.2 conflicts (running process, hijacked Desktop/Start Menu shortcuts, V3.2 autostart)
/// purely read-only without mutating anything.
pub fn detect_v32_conflicts(leishen_dir: Option<&Path>) -> V32ConflictStatus {
    let v32_pids = find_running_v32_pids();
    let v32_autostart = read_v32_autostart_value().is_some();

    let mut candidate_shortcuts = Vec::new();
    if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        let desktop = profile.join("Desktop");
        candidate_shortcuts.push(("桌面".to_string(), desktop.join("雷神加速器.lnk")));
        candidate_shortcuts.push(("桌面".to_string(), desktop.join("LeiGod.lnk")));
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        let progs = appdata
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs");
        candidate_shortcuts.push(("开始菜单".to_string(), progs.join("雷神加速器.lnk")));
        candidate_shortcuts.push((
            "开始菜单".to_string(),
            progs.join("雷神加速器").join("雷神加速器.lnk"),
        ));
    }

    let official_exe = leishen_dir.and_then(|d| {
        if !is_valid_leishen_dir(d) {
            return None;
        }
        let launcher = d.join("leigod_launcher.exe");
        if launcher.is_file() {
            Some(launcher)
        } else {
            Some(d.join("leigod.exe"))
        }
    });

    let mut modified_shortcuts = Vec::new();
    let mut v32_backup_root: Option<PathBuf> = None;

    for (location, lnk_path) in candidate_shortcuts {
        if let Some(target) = read_lnk_target(&lnk_path) {
            if is_v32_hijacked_target(&target) {
                if v32_backup_root.is_none() {
                    if let Some(parent) = Path::new(&target).parent() {
                        let b = parent.join("原始快捷方式");
                        if b.is_dir() {
                            v32_backup_root = Some(b);
                        }
                    }
                }
                modified_shortcuts.push(ModifiedShortcutInfo {
                    location,
                    shortcut_path: lnk_path.to_string_lossy().to_string(),
                    current_target: target,
                    official_target: official_exe
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_else(|| "自动定位 leigod_launcher.exe".to_string()),
                });
            }
        }
    }

    // Also check running V3.2 binary directory for backup folder
    if v32_backup_root.is_none() {
        for &pid in &v32_pids {
            if let Some(p) = query_process_image_path(pid) {
                if let Some(parent) = p.parent() {
                    let b = parent.join("原始快捷方式");
                    if b.is_dir() {
                        v32_backup_root = Some(b);
                        break;
                    }
                }
            }
        }
    }

    let has_conflict = !v32_pids.is_empty() || !modified_shortcuts.is_empty() || v32_autostart;
    let backup_exists = migration_backup_manifest().is_file();

    let summary = if has_conflict {
        let mut parts = Vec::new();
        if !v32_pids.is_empty() {
            parts.push(format!("检测到旧版 V3.2 正在运行 (PID {:?})", v32_pids));
        }
        if !modified_shortcuts.is_empty() {
            parts.push(format!(
                "发现 {} 个雷神快捷方式仍指向旧版 V3.2",
                modified_shortcuts.len()
            ));
        }
        if v32_autostart {
            parts.push("发现旧版 V3.2 开机自启项 (LeiTimeLocal)".to_string());
        }
        format!("{}。建议确认迁移以恢复官方快捷方式并避免双版本冲突。", parts.join("；"))
    } else {
        "未检测到旧版 V3.2 运行或快捷方式冲突。".to_string()
    };

    V32ConflictStatus {
        has_conflict,
        v32_running: !v32_pids.is_empty(),
        v32_pids,
        v32_autostart_enabled: v32_autostart,
        modified_shortcuts,
        v32_backup_folder: v32_backup_root.map(|p| p.to_string_lossy().to_string()),
        rollback_available: backup_exists,
        summary,
    }
}

/// User-confirmed migration: backs up current shortcuts + V4.1 config/bindings,
/// restores official Leishen shortcuts (without touching V3.2's own install directory!),
/// disables V3.2 autostart, and gracefully closes running V3.2 processes.
pub fn execute_confirmed_v32_migration(
    leishen_dir: Option<&Path>,
    current_config: &AppConfig,
    current_bindings: &[GameBindingItem],
    restore_shortcuts: bool,
) -> Result<(V32MigrationBackup, Option<V32RawSettings>, usize), String> {
    let bdir = migration_backup_dir();
    let lnk_backup_dir = bdir.join("shortcuts");
    std::fs::create_dir_all(&lnk_backup_dir)
        .map_err(|e| format!("创建迁移备份目录失败: {}", e))?;

    let conflict = detect_v32_conflicts(leishen_dir);
    let v32_raw = read_complete_v32_settings();

    // 1. Gracefully ask running V3.2 to close
    if !conflict.v32_pids.is_empty() {
        gracefully_close_v32_processes(&conflict.v32_pids);
    }

    // 2. Backup & restore modified shortcuts (only if user opted in)
    let mut shortcut_backups = Vec::new();
    let mut restored_count = 0usize;
    if restore_shortcuts {
        for (idx, sc) in conflict.modified_shortcuts.iter().enumerate() {
            let src = PathBuf::from(&sc.shortcut_path);
            let bak_file = lnk_backup_dir.join(format!("shortcut_{}.lnk", idx));
            std::fs::copy(&src, &bak_file)
                .map_err(|e| format!("备份快捷方式 {} 失败: {}", sc.shortcut_path, e))?;
            shortcut_backups.push(ShortcutBackupEntry {
                original_path: sc.shortcut_path.clone(),
                backup_copy_path: bak_file.to_string_lossy().to_string(),
                previous_target: sc.current_target.clone(),
            });

            // Prefer V3.2's own original shortcut backup if present; otherwise write clean official target
            let mut restored = false;
            if let Some(ref v32_bak_root) = conflict.v32_backup_folder {
                let candidate = Path::new(v32_bak_root)
                    .join(&sc.location)
                    .join(src.file_name().unwrap_or_default());
                if candidate.is_file() {
                    if std::fs::copy(&candidate, &src).is_ok() {
                        restored = true;
                    }
                }
            }
            if !restored {
                if let Some(dir) = leishen_dir.filter(|d| is_valid_leishen_dir(d)) {
                    let target = if dir.join("leigod_launcher.exe").is_file() {
                        dir.join("leigod_launcher.exe")
                    } else {
                        dir.join("leigod.exe")
                    };
                    write_lnk_target(&src, &target, dir, "雷神加速器")?;
                    restored = true;
                }
            }
            if restored {
                restored_count += 1;
            }
        }
    }

    // 3. Disable legacy V3.2 autostart (saved in backup for rollback)
    let disabled_autostart = read_v32_autostart_value();
    if disabled_autostart.is_some() {
        let _ = set_v32_autostart_value(None);
    }

    // 4. Write atomic backup manifest for rollback
    let backup = V32MigrationBackup {
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        pre_migration_config: current_config.clone(),
        pre_migration_bindings: current_bindings.to_vec(),
        v32_raw_snapshot: v32_raw.clone().unwrap_or_default(),
        shortcut_backups,
        disabled_v32_autostart_cmd: disabled_autostart,
    };
    let manifest_json =
        serde_json::to_string_pretty(&backup).map_err(|e| format!("序列化备份清单失败: {}", e))?;
    std::fs::write(migration_backup_manifest(), manifest_json)
        .map_err(|e| format!("写入迁移备份文件失败: {}", e))?;

    Ok((backup, v32_raw, restored_count))
}

/// Rollback a previous V3.2 migration: restores backed-up shortcuts, V3.2 autostart entry,
/// and returns the pre-migration V4.1 config & bindings for database restoration.
pub fn rollback_v32_migration() -> Result<V32MigrationBackup, String> {
    let manifest_path = migration_backup_manifest();
    if !manifest_path.is_file() {
        return Err("未找到可回滚的迁移备份记录".to_string());
    }
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("读取迁移备份失败: {}", e))?;
    let backup: V32MigrationBackup =
        serde_json::from_str(&raw).map_err(|e| format!("解析迁移备份失败: {}", e))?;

    for entry in &backup.shortcut_backups {
        let bak = Path::new(&entry.backup_copy_path);
        let dst = Path::new(&entry.original_path);
        if bak.is_file() {
            std::fs::copy(bak, dst)
                .map_err(|e| format!("回滚快捷方式 {} 失败: {}", entry.original_path, e))?;
        }
    }
    if let Some(ref cmd) = backup.disabled_v32_autostart_cmd {
        let _ = set_v32_autostart_value(Some(cmd));
    }

    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_v32_settings_including_game_bindings_and_mute() {
        let mut raw = BTreeMap::new();
        raw.insert("Delay".into(), "3".into());
        raw.insert("StartDelay".into(), "7".into());
        raw.insert("Disabled".into(), "0".into());
        raw.insert("Mute".into(), "1".into());
        raw.insert("NoShutdownPause".into(), "1".into());
        raw.insert("PowerResult".into(), "12-27 22:00 关机已暂停".into());
        raw.insert("PositionX".into(), "320".into());
        raw.insert("PositionY".into(), "180".into());
        raw.insert("ClientFolder".into(), r"D:\Program Files (x86)\LeiGod_Acc".into());
        raw.insert("Game259".into(), "StardewModdingAPI.exe".into());
        raw.insert("Game2106".into(), "Goose Goose Duck".into());

        let parsed = parse_v32_raw_map(raw, Some(r#""D:\雷神时长助手\雷神时长助手.exe" --background"#.into()));
        assert_eq!(parsed.exit_wait_minutes, Some(3));
        assert_eq!(parsed.start_wait_minutes, Some(7));
        assert_eq!(parsed.mute, Some(true));
        assert_eq!(parsed.pause_on_shutdown, Some(false));
        assert_eq!(parsed.game_bindings.get(&259).map(String::as_str), Some("StardewModdingAPI"));
        assert_eq!(parsed.game_bindings.get(&2106).map(String::as_str), Some("Goose Goose Duck"));

        let mut cfg = AppConfig::default();
        apply_v32_to_config(&mut cfg, &parsed);
        assert_eq!(cfg.rules.exit_wait_minutes, 3);
        assert_eq!(cfg.rules.wait_for_start_minutes, 7);
        assert!(cfg.rules.wait_for_start_enabled);
        assert!(cfg.rules.master_enabled);
        assert!(!cfg.rules.pause_on_shutdown);
        assert!(!cfg.notifications.notify_countdown);
        assert!(!cfg.notifications.notify_pause_success);
        assert_eq!(cfg.overlay.pos_x, Some(320));
        assert_eq!(cfg.overlay.pos_y, Some(180));
        assert!(cfg.migrated_from_v32);
    }
}
