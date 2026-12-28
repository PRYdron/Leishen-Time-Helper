use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, SetForegroundWindow,
    TrackPopupMenu, HICON, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RETURNCMD, WM_APP,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 102;

pub const TRAY_CMD_TOGGLE_OVERLAY: u32 = 4001;
pub const TRAY_CMD_OPEN_SETTINGS: u32 = 4002;
pub const TRAY_CMD_PAUSE_NOW: u32 = 4003;
pub const TRAY_CMD_TOGGLE_AUTO: u32 = 4004;
pub const TRAY_CMD_OPEN_LEISHEN: u32 = 4005;
pub const TRAY_CMD_QUIT_ALL: u32 = 4009;

pub struct TrayController {
    hwnd: HWND,
    added: bool,
}

impl TrayController {
    pub fn new(hwnd: HWND) -> Self {
        let mut me = Self { hwnd, added: false };
        me.add();
        me
    }

    pub fn load_app_icon() -> HICON {
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            if let Ok(icon) = LoadIconW(hinst, PCWSTR(1usize as *const u16)) {
                return icon;
            }
            LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
        }
    }

    fn add(&mut self) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: Self::load_app_icon(),
            ..Default::default()
        };
        copy_wide("雷神时长助手", &mut nid.szTip);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    pub fn notify(&self, level: &str, title: &str, body: &str) {
        if !self.added {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: match level {
                "error" => NIIF_ERROR,
                "warn" => NIIF_WARNING,
                _ => NIIF_INFO,
            },
            ..Default::default()
        };
        copy_wide(title, &mut nid.szInfoTitle);
        copy_wide(body, &mut nid.szInfo);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_menu(&self, overlay_visible: bool, auto_pause_on: bool) -> u32 {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return 0 };
            let add = |id: u32, text: &str| {
                let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                let _ = AppendMenuW(menu, MF_STRING, id as usize, PCWSTR(w.as_ptr()));
            };
            add(
                TRAY_CMD_TOGGLE_OVERLAY,
                if overlay_visible {
                    "隐藏桌面悬浮窗"
                } else {
                    "显示桌面悬浮窗"
                },
            );
            add(TRAY_CMD_OPEN_SETTINGS, "打开设置中心 (统计与管理)");
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(TRAY_CMD_PAUSE_NOW, "立即暂停并复核时长");
            add(
                TRAY_CMD_TOGGLE_AUTO,
                if auto_pause_on {
                    "关闭自动暂停监控"
                } else {
                    "开启自动暂停监控"
                },
            );
            add(TRAY_CMD_OPEN_LEISHEN, "打开雷神加速器");
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(TRAY_CMD_QUIT_ALL, "完全退出助手（含后台监听）");

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            cmd.0 as u32
        }
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }
}

fn copy_wide(s: &str, dst: &mut [u16]) {
    let mut i = 0;
    for ch in s.encode_utf16() {
        if i + 1 >= dst.len() {
            break;
        }
        dst[i] = ch;
        i += 1;
    }
    if i < dst.len() {
        dst[i] = 0;
    }
}
