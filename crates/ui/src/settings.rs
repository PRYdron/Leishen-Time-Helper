use crate::d2d::{
    apply_dwm_chrome, draw_button, draw_esports_bolt, draw_text, draw_text_ex, draw_toggle_switch,
    fill_circle, fill_round_rect, hit_rect, rect_f, rgba, stroke_round_rect,
    D2dSurface,
};
use leishen_shared::config::FullscreenBehavior;

use leishen_shared::paths::data_dir;
use leishen_shared::protocol::{
    format_duration_short, HistoryRecord, RunningProcessItem, StateSnapshot, UiCommand,
};
use std::collections::HashMap;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, HBRUSH,
    HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetCursorPos, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    LoadCursorW, MoveWindow, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, ES_AUTOHSCROLL, HMENU, IDC_ARROW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_MINIMIZE, SW_SHOW, SW_SHOWNORMAL, WM_SETFONT, WNDCLASSW, WS_CHILD, WS_POPUP,
};

pub const SETTINGS_W_DIP: f32 = 940.0;
pub const SETTINGS_H_DIP: f32 = 636.0;
pub const SEARCH_EDIT_ID: usize = 5001;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    General,
    Rules,
    Processes,
    Appearance,
    Notifications,
    HistoryStats,
    PrivacySecurity,
    About,
}

impl SettingsTab {
    pub const ALL: &'static [(SettingsTab, &'static str, &'static str)] = &[
        (SettingsTab::General, "\u{E713}", "常规"),
        (SettingsTab::Rules, "\u{E916}", "自动暂停"),
        (SettingsTab::Processes, "\u{E7FC}", "游戏进程"),
        (SettingsTab::Appearance, "\u{E7F4}", "悬浮窗"),
        (SettingsTab::Notifications, "\u{EA8F}", "通知"),
        (SettingsTab::HistoryStats, "\u{E9D2}", "统计与历史"),
        (SettingsTab::PrivacySecurity, "\u{E72E}", "隐私与数据"),
        (SettingsTab::About, "\u{E946}", "关于"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsControlId {
    WinMinimize,
    WinClose,
    Tab(SettingsTab),
    // General
    ToggleAutostart,
    BtnRedetectLeishen,
    BtnBrowseLeishen,
    BtnOpenLeishen,
    BtnAskMigrateV32,
    BtnAskRollbackV32,
    BtnRescanV32, ToggleLegacy,
    // Rules
    ToggleMaster,
    ToggleWaitStart,
    BtnStartMinus,
    BtnStartPlus,
    ToggleExitWait,
    BtnExitMinus,
    BtnExitPlus,
    ToggleClientExit,
    ToggleShutdown,
    BtnRetryMinus,
    BtnRetryPlus,
    BtnPauseNow,
    BtnVerifyNow,
    // Processes
    BtnRefreshProcs,
    BtnBrowseExe,
    BtnBindSelected,
    ProcRow(usize),
    ClearBinding(usize),
    // Appearance
    ToggleTopmost,
    OpacitySlider,
    ToggleEdgeSnap,
    ToggleHoverExpand,
    FsMode(u8),
    BtnResetOverlayPos,
    // Notifications
    ToggleNotifyCountdown,
    ToggleNotifySuccess,
    ToggleNotifyFailure,
    ToggleNotifyMismatch,
    ToggleRestoreOnAlert,
    // History & Stats
    RetentionDays(u32),
    BtnExportCsv,
    BtnExportJson,
    BtnAskClearHistory,
    // Privacy
    BtnOpenDataDir,
    // About
    BtnAskQuitAll,
    // Custom Modal
    ModalConfirm,
    ModalCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmModalKind {
    ClearHistory,
    QuitAll,
    MigrateV32,
    RollbackV32,
}

pub enum SettingsAction {
    Command(UiCommand),
    ResetOverlayPosition,
    HideWindow,
}

pub struct SettingsWindow {
    pub hwnd: HWND,
    pub search_hwnd: HWND,
    pub search_brush: HBRUSH,
    #[allow(dead_code)]
    pub search_font: HFONT,
    pub d2d: D2dSurface,
    pub visible: bool,
    pub active_tab: SettingsTab,
    pub dpi: f32,
    pub dragging: bool,
    pub drag_origin_cursor: POINT,
    pub drag_origin_win: POINT,
    pub hovered: Option<SettingsControlId>,
    pub hit_boxes: HashMap<SettingsControlId, D2D_RECT_F>,
    pub opacity_slider_rect: Option<D2D_RECT_F>,
    pub dragging_slider: bool,
    pub processes: Vec<RunningProcessItem>,
    pub selected_proc_idx: Option<usize>,
    pub proc_scroll: usize,
    pub history: Vec<HistoryRecord>,
    pub history_scroll: usize,
    pub toast_banner: Option<(bool, String)>,
    pub modal: Option<ConfirmModalKind>,
    show_legacy: bool,
}

impl SettingsWindow {
    pub fn create(
        wnd_proc: unsafe extern "system" fn(
            HWND,
            u32,
            WPARAM,
            LPARAM,
        ) -> windows::Win32::Foundation::LRESULT,
    ) -> Result<Self, String> {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cls: Vec<u16> = "LeishenHelperV4Settings\0".encode_utf16().collect();
        let title: Vec<u16> = "雷神时长助手 · 设置\0".encode_utf16().collect();

        unsafe {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                hIcon:crate::tray::TrayController::load_app_icon(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                160,
                100,
                SETTINGS_W_DIP as i32,
                SETTINGS_H_DIP as i32,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("创建设置窗口失败: {}", e))?;

            let dpi = (GetDpiForWindow(hwnd).max(96)) as f32;
            apply_dwm_chrome(hwnd, Some(0x283C5C));

            // Native dark EDIT box for full Chinese IME search inside Game Process Manager tab
            let edit_cls: Vec<u16> = "EDIT\0".encode_utf16().collect();
            let search_hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(edit_cls.as_ptr()),
                PCWSTR::null(),
                WS_CHILD | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                240,
                136,
                420,
                26,
                hwnd,
                HMENU(SEARCH_EDIT_ID as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();

            let font_face: Vec<u16> = "Microsoft YaHei UI\0".encode_utf16().collect();
            let search_font = CreateFontW(
                -((14.0 * dpi / 96.0) as i32),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                PCWSTR(font_face.as_ptr()),
            );
            if !search_hwnd.is_invalid() {
                let _ = SendMessageW(
                    search_hwnd,
                    WM_SETFONT,
                    WPARAM(search_font.0 as usize),
                    LPARAM(1),
                );
                // EM_SETCUEBANNER (0x1501): placeholder hint when search box is empty
                let cue: Vec<u16> = "搜索进程名、窗口标题或 PID...".encode_utf16().chain(std::iter::once(0)).collect();
                let _ = SendMessageW(search_hwnd, 0x1501, WPARAM(1), LPARAM(cue.as_ptr() as isize));
            }
            // COLORREF for #141D2E = 0x002E1D14
            let search_brush = CreateSolidBrush(COLORREF(0x002E1D14));

            let d2d = D2dSurface::new()?;
            let mut me = Self {
                hwnd,
                search_hwnd,
                search_brush,
                search_font,
                d2d,
                visible: false,
                active_tab: SettingsTab::General,
                dpi,
                dragging: false,
                drag_origin_cursor: POINT::default(),
                drag_origin_win: POINT::default(),
                hovered: None,
                hit_boxes: HashMap::new(),
                opacity_slider_rect: None,
                dragging_slider: false,
                processes: Vec::new(),
                selected_proc_idx: None,
                proc_scroll: 0,
                history: Vec::new(),
                history_scroll: 0,
                toast_banner: None,
                modal: None, show_legacy:false,
            };
            me.center_and_size();
            Ok(me)
        }
    }

    pub fn dpi_scale(&self) -> f32 {
        self.dpi / 96.0
    }

    pub fn center_and_size(&mut self) {
        unsafe {
            self.dpi = (GetDpiForWindow(self.hwnd).max(96)) as f32;
            let scale = self.dpi_scale();
            let w_px = (SETTINGS_W_DIP * scale).round() as i32;
            let h_px = (SETTINGS_H_DIP * scale).round() as i32;
            let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left) - w_px) / 2;
            let y = mi.rcWork.top + ((mi.rcWork.bottom - mi.rcWork.top) - h_px) / 2;
            let (x,y)=if crate::offscreen_preview(){(-22000,-22000)}else{(x,y)};
            let _ = SetWindowPos(self.hwnd, HWND::default(), x, y, w_px, h_px, SWP_NOZORDER | SWP_NOACTIVATE);
            self.d2d.resize(w_px as u32, h_px as u32);
            self.sync_search_box_visibility();
        }
    }

    pub fn show(&mut self) {
        self.visible = true;
        self.center_and_size();
        unsafe {
            if crate::offscreen_preview() {
                let _=ShowWindow(self.hwnd,windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE);
            }else{
                let _=ShowWindow(self.hwnd,SW_SHOW);
                let _=SetForegroundWindow(self.hwnd);
            }
        }
        self.invalidate();
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.modal = None;
        self.d2d.discard_target();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn sync_search_box_visibility(&self) {
        if self.search_hwnd.is_invalid() {
            return;
        }
        let scale = self.dpi_scale();
        let show = self.active_tab == SettingsTab::Processes && self.modal.is_none();
        unsafe {
            if show {
                let x = (242.0 * scale).round() as i32;
                let y = (160.0 * scale).round() as i32;
                let w = (400.0 * scale).round() as i32;
                let h = (24.0 * scale).round() as i32;
                let _ = MoveWindow(self.search_hwnd, x, y, w, h, true);
                let _ = ShowWindow(self.search_hwnd, SW_SHOW);
            } else {
                let _ = ShowWindow(self.search_hwnd, SW_HIDE);
            }
        }
    }

    pub fn read_search_query(&self) -> String {
        if self.search_hwnd.is_invalid() {
            return String::new();
        }
        unsafe {
            let len = GetWindowTextLengthW(self.search_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let got = GetWindowTextW(self.search_hwnd, &mut buf);
            String::from_utf16_lossy(&buf[..got as usize])
        }
    }

    pub fn on_scroll(&mut self, delta: i16) {
        let up = delta > 0;
        match self.active_tab {
            SettingsTab::Processes => {
                if up {
                    self.proc_scroll = self.proc_scroll.saturating_sub(2);
                } else if self.proc_scroll + 6 < self.processes.len() {
                    self.proc_scroll += 2;
                }
                self.invalidate();
            }
            SettingsTab::HistoryStats => {
                if up {
                    self.history_scroll = self.history_scroll.saturating_sub(2);
                } else if self.history_scroll + 5 < self.history.len() {
                    self.history_scroll += 2;
                }
                self.invalidate();
            }
            _ => {}
        }
    }

    pub fn on_mouse_move(&mut self, px_x: i32, px_y: i32, snap: &StateSnapshot) -> Option<UiCommand> {
        if self.dragging {
            unsafe {
                let mut cur = POINT::default();
                let _ = GetCursorPos(&mut cur);
                let nx = self.drag_origin_win.x + (cur.x - self.drag_origin_cursor.x);
                let ny = self.drag_origin_win.y + (cur.y - self.drag_origin_cursor.y);
                let _ = SetWindowPos(self.hwnd, HWND::default(), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
            }
            return None;
        }
        let scale = self.dpi_scale();
        let x = px_x as f32 / scale;
        let y = px_y as f32 / scale;

        if self.dragging_slider {
            if let Some(sr) = self.opacity_slider_rect {
                let ratio = ((x - sr.left) / (sr.right - sr.left).max(1.0)).clamp(0.0, 1.0);
                let pct = (45.0 + ratio * 55.0).round() as u8;
                if pct != snap.config.overlay.opacity_percent {
                    let mut cfg = snap.config.clone();
                    cfg.overlay.opacity_percent = pct;
                    return Some(UiCommand::UpdateConfig { config: cfg });
                }
            }
            return None;
        }

        let prev = self.hovered;
        self.hovered = self
            .hit_boxes
            .iter()
            .find(|(_, r)| hit_rect(**r, x, y))
            .map(|(id, _)| *id);
        if prev != self.hovered {
            self.invalidate();
        }
        None
    }

    pub fn on_mouse_up(&mut self) {
        if self.dragging || self.dragging_slider {
            self.dragging = false;
            self.dragging_slider = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    pub fn on_left_click(&mut self, px_x: i32, px_y: i32, snap: &StateSnapshot) -> Option<SettingsAction> {
        let scale = self.dpi_scale();
        let x = px_x as f32 / scale;
        let y = px_y as f32 / scale;

        // If custom modal is active, only modal buttons respond
        if let Some(modal) = self.modal {
            if self
                .hit_boxes
                .get(&SettingsControlId::ModalConfirm)
                .map_or(false, |r| hit_rect(*r, x, y))
            {
                self.modal = None;
                self.sync_search_box_visibility();
                self.invalidate();
                return match modal {
                    ConfirmModalKind::ClearHistory => Some(SettingsAction::Command(UiCommand::ClearHistory)),
                    ConfirmModalKind::QuitAll => Some(SettingsAction::Command(UiCommand::QuitAll)),
                    ConfirmModalKind::MigrateV32 => Some(SettingsAction::Command(UiCommand::MigrateFromV32 { restore_shortcuts: true })),
                    ConfirmModalKind::RollbackV32 => Some(SettingsAction::Command(UiCommand::RollbackV32Migration)),
                };
            }
            if self
                .hit_boxes
                .get(&SettingsControlId::ModalCancel)
                .map_or(false, |r| hit_rect(*r, x, y))
            {
                self.modal = None;
                self.sync_search_box_visibility();
                self.invalidate();
            }
            return None;
        }

        let hit = self
            .hit_boxes
            .iter()
            .find(|(_, r)| hit_rect(**r, x, y))
            .map(|(id, _)| *id);

        let mut cfg = snap.config.clone();
        match hit {
            Some(SettingsControlId::WinMinimize) => {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                }
                None
            }
            Some(SettingsControlId::WinClose) => Some(SettingsAction::HideWindow),
            Some(SettingsControlId::Tab(t)) => {
                self.active_tab = t;
                self.sync_search_box_visibility();
                self.invalidate();
                match t {
                    SettingsTab::Processes => {
                        let g = snap.active_games.first();
                        Some(SettingsAction::Command(UiCommand::ListRunningProcesses {
                            game_name: g.map(|x| x.game_name.clone()).unwrap_or_default(),
                            bound_exe: g.and_then(|x| x.bound_exe.clone()).unwrap_or_default(),
                            query: self.read_search_query(),
                        }))
                    }
                    SettingsTab::HistoryStats => {
                        Some(SettingsAction::Command(UiCommand::QueryHistory { limit: 120 }))
                    }
                    _ => None,
                }
            }
            Some(SettingsControlId::ToggleAutostart) => {
                cfg.autostart_enabled = !cfg.autostart_enabled;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnRedetectLeishen) => {
                Some(SettingsAction::Command(UiCommand::RedetectLeishen))
            }
            Some(SettingsControlId::BtnBrowseLeishen) => {
                if let Some(file) = pick_open_file(self.hwnd, "选择雷神主程序 (leigod.exe)", "雷神程序 (*.exe)\0leigod*.exe\0所有程序 (*.exe)\0*.exe\0\0") {
                    Some(SettingsAction::Command(UiCommand::SetLeishenPath { path: file }))
                } else {
                    None
                }
            }
            Some(SettingsControlId::BtnOpenLeishen) => {
                Some(SettingsAction::Command(UiCommand::OpenLeishen))
            }
            Some(SettingsControlId::BtnAskMigrateV32) => {
                self.modal = Some(ConfirmModalKind::MigrateV32);
                self.sync_search_box_visibility();
                self.invalidate();
                None
            }
            Some(SettingsControlId::BtnAskRollbackV32) => {
                self.modal = Some(ConfirmModalKind::RollbackV32);
                self.sync_search_box_visibility();
                self.invalidate();
                None
            }
            Some(SettingsControlId::ToggleLegacy) => {
                self.show_legacy=!self.show_legacy;
                self.invalidate();
                None
            }
            Some(SettingsControlId::BtnRescanV32) => {
                Some(SettingsAction::Command(UiCommand::RescanV32Conflict))
            }
            Some(SettingsControlId::ToggleMaster) => Some(SettingsAction::Command(
                UiCommand::SetAutoPause {
                    enabled: !snap.auto_pause_enabled,
                },
            )),
            Some(SettingsControlId::ToggleWaitStart) => {
                cfg.rules.wait_for_start_enabled = !cfg.rules.wait_for_start_enabled;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnStartMinus) => {
                cfg.rules.wait_for_start_minutes = cfg.rules.wait_for_start_minutes.saturating_sub(1).max(1);
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnStartPlus) => {
                cfg.rules.wait_for_start_minutes = (cfg.rules.wait_for_start_minutes + 1).min(60);
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleExitWait) => {
                cfg.rules.exit_wait_enabled = !cfg.rules.exit_wait_enabled;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnExitMinus) => {
                cfg.rules.exit_wait_minutes = cfg.rules.exit_wait_minutes.saturating_sub(1).max(1);
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnExitPlus) => {
                cfg.rules.exit_wait_minutes = (cfg.rules.exit_wait_minutes + 1).min(60);
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleClientExit) => {
                cfg.rules.pause_on_client_exit = !cfg.rules.pause_on_client_exit;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleShutdown) => {
                cfg.rules.pause_on_shutdown = !cfg.rules.pause_on_shutdown;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnRetryMinus) => {
                cfg.rules.max_retry_attempts = cfg.rules.max_retry_attempts.saturating_sub(1).max(1);
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnRetryPlus) => {
                cfg.rules.max_retry_attempts = (cfg.rules.max_retry_attempts + 1).min(5);
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnPauseNow) => Some(SettingsAction::Command(UiCommand::PauseNow)),
            Some(SettingsControlId::BtnVerifyNow) => Some(SettingsAction::Command(UiCommand::VerifyNow)),
            Some(SettingsControlId::BtnRefreshProcs) => {
                let g = snap.active_games.first();
                Some(SettingsAction::Command(UiCommand::ListRunningProcesses {
                    game_name: g.map(|x| x.game_name.clone()).unwrap_or_default(),
                    bound_exe: g.and_then(|x| x.bound_exe.clone()).unwrap_or_default(),
                    query: self.read_search_query(),
                }))
            }
            Some(SettingsControlId::ProcRow(idx)) => {
                self.selected_proc_idx = Some(idx);
                self.invalidate();
                None
            }
            Some(SettingsControlId::BtnBindSelected) => {
                let Some(idx) = self.selected_proc_idx else { return None };
                let Some(proc_item) = self.processes.get(idx) else { return None };
                let (gid, gname) = snap
                    .active_games
                    .first()
                    .map(|g| (g.game_id, g.game_name.clone()))
                    .unwrap_or_else(|| (90001, proc_item.name.clone()));
                Some(SettingsAction::Command(UiCommand::BindGameProcess {
                    game_id: gid,
                    game_name: gname,
                    exe_name: proc_item.name.clone(),
                }))
            }
            Some(SettingsControlId::BtnBrowseExe) => {
                if let Some(file) = pick_open_file(self.hwnd, "选择游戏主程序 (.exe)", "游戏程序 (*.exe)\0*.exe\0\0") {
                    let stem = std::path::Path::new(&file)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    if !stem.is_empty() {
                        let (gid, gname) = snap
                            .active_games
                            .first()
                            .map(|g| (g.game_id, g.game_name.clone()))
                            .unwrap_or_else(|| (90002, stem.clone()));
                        return Some(SettingsAction::Command(UiCommand::BindGameProcess {
                            game_id: gid,
                            game_name: gname,
                            exe_name: stem,
                        }));
                    }
                }
                None
            }
            Some(SettingsControlId::ClearBinding(idx)) => {
                let b = snap.bindings.get(idx)?;
                Some(SettingsAction::Command(UiCommand::ClearGameBinding {
                    game_id: b.game_id,
                }))
            }
            Some(SettingsControlId::ToggleTopmost) => {
                cfg.overlay.always_on_top = !cfg.overlay.always_on_top;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::OpacitySlider) => {
                self.dragging_slider = true;
                unsafe {
                    let _ = SetCapture(self.hwnd);
                }
                if let Some(sr) = self.opacity_slider_rect {
                    let ratio = ((x - sr.left) / (sr.right - sr.left).max(1.0)).clamp(0.0, 1.0);
                    cfg.overlay.opacity_percent = (45.0 + ratio * 55.0).round() as u8;
                    return Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }));
                }
                None
            }
            Some(SettingsControlId::ToggleEdgeSnap) => {
                cfg.overlay.edge_snap = !cfg.overlay.edge_snap;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleHoverExpand) => {
                cfg.overlay.hover_expand_when_collapsed = !cfg.overlay.hover_expand_when_collapsed;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::FsMode(m)) => {
                cfg.overlay.fullscreen_behavior = match m {
                    0 => FullscreenBehavior::AutoHide,
                    1 => FullscreenBehavior::LowDistraction,
                    _ => FullscreenBehavior::KeepVisible,
                };
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnResetOverlayPos) => Some(SettingsAction::ResetOverlayPosition),
            Some(SettingsControlId::ToggleNotifyCountdown) => {
                cfg.notifications.notify_countdown = !cfg.notifications.notify_countdown;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleNotifySuccess) => {
                cfg.notifications.notify_pause_success = !cfg.notifications.notify_pause_success;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleNotifyFailure) => {
                cfg.notifications.notify_pause_failure = !cfg.notifications.notify_pause_failure;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleNotifyMismatch) => {
                cfg.notifications.notify_state_mismatch = !cfg.notifications.notify_state_mismatch;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::ToggleRestoreOnAlert) => {
                cfg.notifications.restore_overlay_on_alert = !cfg.notifications.restore_overlay_on_alert;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::RetentionDays(days)) => {
                cfg.history_retention_days = days;
                Some(SettingsAction::Command(UiCommand::UpdateConfig { config: cfg }))
            }
            Some(SettingsControlId::BtnExportCsv) => {
                if let Some(p) = pick_save_file(self.hwnd, "导出历史记录 (CSV)", "CSV 表格 (*.csv)\0*.csv\0\0", "leishen_history.csv") {
                    Some(SettingsAction::Command(UiCommand::ExportHistory { path: p, format: "csv".into() }))
                } else {
                    None
                }
            }
            Some(SettingsControlId::BtnExportJson) => {
                if let Some(p) = pick_save_file(self.hwnd, "导出历史记录 (JSON)", "JSON 文件 (*.json)\0*.json\0\0", "leishen_history.json") {
                    Some(SettingsAction::Command(UiCommand::ExportHistory { path: p, format: "json".into() }))
                } else {
                    None
                }
            }
            Some(SettingsControlId::BtnAskClearHistory) => {
                self.modal = Some(ConfirmModalKind::ClearHistory);
                self.sync_search_box_visibility();
                self.invalidate();
                None
            }
            Some(SettingsControlId::BtnOpenDataDir) => {
                let dir = data_dir();
                let op: Vec<u16> = "open\0".encode_utf16().collect();
                let target: Vec<u16> = dir.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
                unsafe {
                    let _ = ShellExecuteW(self.hwnd, PCWSTR(op.as_ptr()), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
                }
                None
            }
            Some(SettingsControlId::BtnAskQuitAll) => {
                self.modal = Some(ConfirmModalKind::QuitAll);
                self.sync_search_box_visibility();
                self.invalidate();
                None
            }
            _ => {
                // Drag window from top titlebar area
                if y <= 46.0 {
                    unsafe {
                        let mut cur = POINT::default();
                        let _ = GetCursorPos(&mut cur);
                        let mut wr = RECT::default();
                        let _ = GetWindowRect(self.hwnd, &mut wr);
                        self.dragging = true;
                        self.drag_origin_cursor = cur;
                        self.drag_origin_win = POINT { x: wr.left, y: wr.top };
                        let _ = SetCapture(self.hwnd);
                    }
                }
                None
            }
        }
    }

    pub fn paint(&mut self, snap: &StateSnapshot) {
        let hwnd = self.hwnd;
        let scale = self.dpi_scale();
        if self.d2d.ensure_target(hwnd).is_err() {
            return;
        }
        let Some(rt) = self.d2d.rt.clone() else {
            return;
        };

        self.hit_boxes.clear();
        self.opacity_slider_rect = None;

        unsafe {
            rt.BeginDraw();
            let xf = Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: 0.0,
                M32: 0.0,
            };
            rt.SetTransform(&xf);
            rt.Clear(Some(&rgba(0x0B101B, 1.0)));
        }

        // Sidebar background
        fill_round_rect(&rt, rect_f(0.0, 0.0, 208.0, SETTINGS_H_DIP), 0.0, rgba(0x070B13, 1.0));
        fill_round_rect(&rt, rect_f(208.0, 0.0, 1.0, SETTINGS_H_DIP), 0.0, rgba(0xFFFFFF, 0.08));



        // Sidebar Brand Header
        draw_esports_bolt(&rt, 20.0, 22.0, 1.1, rgba(0xC0FC49, 1.0));
        draw_text(
            &rt,
            &self.d2d,
            "雷神时长助手",
            rect_f(48.0, 18.0, 146.0, 22.0),
            15.0,
            true,
            rgba(0xF8FAFC, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        fill_circle(
            &rt,
            52.0,
            49.0,
            3.5,
            if snap.leishen_running {
                rgba(0xC0FC49, 1.0)
            } else {
                rgba(0xC0FC49, 1.0)
            },
        );
        draw_text(
            &rt,
            &self.d2d,
            if snap.leishen_running {
                "雷神运行中"
            } else {
                "雷神未启动"
            },
            rect_f(61.0, 40.0, 136.0, 18.0),
            11.0,
            false,
            rgba(0x94A3B8, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        fill_round_rect(&rt, rect_f(16.0, 72.0, 176.0, 1.0), 0.0, rgba(0xFFFFFF, 0.07));

        // 8 Navigation Tabs
        for (idx, &(tab, icon, label)) in SettingsTab::ALL.iter().enumerate() {
            let y = 86.0 + (idx as f32) * 48.0;
            let r = rect_f(12.0, y, 184.0, 40.0);
            self.hit_boxes.insert(SettingsControlId::Tab(tab), r);
            let active = self.active_tab == tab;
            let hov = self.hovered == Some(SettingsControlId::Tab(tab));
            if active {
                fill_round_rect(&rt, r, 10.0, rgba(0xC0FC49, 0.14));
                fill_round_rect(&rt, rect_f(12.0, y + 8.0, 3.5, 24.0), 2.0, rgba(0xC0FC49, 1.0));
            } else if hov {
                fill_round_rect(&rt, r, 10.0, rgba(0xFFFFFF, 0.05));
            }
            draw_text_ex(&rt,&self.d2d,"Segoe MDL2 Assets",icon,rect_f(24.0,y,24.0,40.0),16.0,DWRITE_FONT_WEIGHT_NORMAL,false,if active {rgba(0xC0FC49,1.0)}else{rgba(0x94A3B8,1.0)},DWRITE_TEXT_ALIGNMENT_CENTER,DWRITE_PARAGRAPH_ALIGNMENT_CENTER,false);
            draw_text(
                &rt,
                &self.d2d,
                label,
                rect_f(52.0, y, 138.0, 40.0),
                13.0,
                active,
                if active { rgba(0xF8FAFC, 1.0) } else { rgba(0xCBD5E1, 0.88) },
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
        }



        // Top Window Controls
        let btn_min = rect_f(SETTINGS_W_DIP - 78.0, 12.0, 30.0, 28.0);
        let btn_cls = rect_f(SETTINGS_W_DIP - 42.0, 12.0, 30.0, 28.0);
        self.hit_boxes.insert(SettingsControlId::WinMinimize, btn_min);
        self.hit_boxes.insert(SettingsControlId::WinClose, btn_cls);
        draw_button(
            &rt,
            &self.d2d,
            btn_min,
            "—",
            rgba(0xFFFFFF, 0.06),
            None,
            rgba(0xCBD5E1, 1.0),
            self.hovered == Some(SettingsControlId::WinMinimize),
            12.0,
            true,
        );
        draw_button(
            &rt,
            &self.d2d,
            btn_cls,
            "✕",
            rgba(0xFF4D6D, 0.14),
            None,
            rgba(0xFF8CA0, 1.0),
            self.hovered == Some(SettingsControlId::WinClose),
            12.0,
            true,
        );

        // Render active page content (x = 232..916)
        match self.active_tab {
            SettingsTab::General => self.paint_tab_general(&rt, snap),
            SettingsTab::Rules => self.paint_tab_rules(&rt, snap),
            SettingsTab::Processes => self.paint_tab_processes(&rt, snap),
            SettingsTab::Appearance => self.paint_tab_appearance(&rt, snap),
            SettingsTab::Notifications => self.paint_tab_notifications(&rt, snap),
            SettingsTab::HistoryStats => self.paint_tab_history_stats(&rt, snap),
            SettingsTab::PrivacySecurity => self.paint_tab_privacy(&rt),
            SettingsTab::About => self.paint_tab_about(&rt, snap),
        }

        // Optional toast banner at bottom of content pane
        if let Some((ok, ref msg)) = self.toast_banner {
            let tr = rect_f(232.0, SETTINGS_H_DIP - 46.0, 684.0, 32.0);
            let col = if ok { rgba(0xC0FC49, 1.0) } else { rgba(0xFFB020, 1.0) };
            fill_round_rect(&rt, tr, 8.0, rgba(0x131C2E, 0.96));
            stroke_round_rect(&rt, tr, 8.0, col, 1.0);
            draw_text(
                &rt,
                &self.d2d,
                msg,
                rect_f(244.0, SETTINGS_H_DIP - 46.0, 660.0, 32.0),
                12.0,
                true,
                col,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
        }

        // Optional custom in-app confirmation modal (replaces cheap MessageBox!)
        if let Some(modal) = self.modal {
            self.paint_modal(&rt, modal);
        }

        stroke_round_rect(
            &rt,
            rect_f(0.5, 0.5, SETTINGS_W_DIP - 1.0, SETTINGS_H_DIP - 1.0),
            12.0,
            rgba(0x94B3E0, 0.18),
            1.0,
        );

        if unsafe { rt.EndDraw(None, None) }.is_err() {
            self.d2d.discard_target();
        }
    }

    fn paint_page_header(
        &self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        title: &str,

    ) {
        draw_text(
            rt,
            &self.d2d,
            title,
            rect_f(234.0, 28.0, 560.0, 30.0),
            20.0,
            true,
            rgba(0xF8FAFC, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

    }

    fn paint_setting_toggle_row(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        y: f32,
        title: &str,
        desc: &str,
        checked: bool,
        id: SettingsControlId,
    ) {
        let card = rect_f(234.0, y, 682.0, 62.0);
        fill_round_rect(rt, card, 12.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, card, 12.0, rgba(0xFFFFFF, 0.07), 1.0);
        draw_text(
            rt,
            &self.d2d,
            title,
            rect_f(252.0,y+if desc.is_empty(){20.0}else{10.0},520.0,20.0),
            13.5,
            true,
            rgba(0xF1F5F9, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        draw_text(
            rt,
            &self.d2d,
            desc,
            rect_f(252.0, y + 33.0, 560.0, 18.0),
            11.5,
            false,
            rgba(0x94A3B8, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        let sw = draw_toggle_switch(rt, 860.0, y + 20.0, checked, true);
        self.hit_boxes.insert(id, rect_f(sw.left - 8.0, sw.top - 8.0, 54.0, 38.0));
    }

    fn paint_tab_general(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(
            rt,
            "常规",

        );
        self.paint_setting_toggle_row(
            rt,
            88.0,
            "开机自动启动助手",
            "打开雷神时显示悬浮窗",
            snap.config.autostart_enabled,
            SettingsControlId::ToggleAutostart,
        );

        // Leishen installation directory card
        let card = rect_f(234.0, 166.0, 682.0, 134.0);
        fill_round_rect(rt, card, 12.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, card, 12.0, rgba(0xFFFFFF, 0.08), 1.0);
        draw_text(
            rt,
            &self.d2d,
            "雷神加速器安装目录",
            rect_f(252.0, 180.0, 300.0, 20.0),
            14.0,
            true,
            rgba(0xF8FAFC, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        let path_box = rect_f(252.0, 210.0, 646.0, 34.0);
        fill_round_rect(rt, path_box, 8.0, rgba(0x0B101B, 1.0));
        stroke_round_rect(rt, path_box, 8.0, rgba(0xC0FC49, 0.22), 1.0);
        draw_text(
            rt,
            &self.d2d,
            snap.leishen_path.as_deref().unwrap_or("未找到雷神，请选择安装位置"),
            rect_f(264.0, 210.0, 622.0, 34.0),
            12.0,
            false,
            rgba(0xE2E8F0, 1.0),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        let b_auto = rect_f(252.0, 256.0, 118.0, 30.0);
        let b_browse = rect_f(380.0, 256.0, 118.0, 30.0);
        let b_open = rect_f(780.0, 256.0, 118.0, 30.0);
        self.hit_boxes.insert(SettingsControlId::BtnRedetectLeishen, b_auto);
        self.hit_boxes.insert(SettingsControlId::BtnBrowseLeishen, b_browse);
        self.hit_boxes.insert(SettingsControlId::BtnOpenLeishen, b_open);
        draw_button(rt, &self.d2d, b_auto, "自动查找", rgba(0xC0FC49, 0.16), Some(rgba(0xC0FC49, 0.35)), rgba(0xCEF88A, 1.0), self.hovered == Some(SettingsControlId::BtnRedetectLeishen), 12.0, true);
        draw_button(rt, &self.d2d, b_browse, "手动选择", rgba(0xFFFFFF, 0.08), Some(rgba(0xFFFFFF, 0.14)), rgba(0xE2E8F0, 1.0), self.hovered == Some(SettingsControlId::BtnBrowseLeishen), 12.0, false);
        draw_button(rt, &self.d2d, b_open, "打开雷神 ↗", rgba(0xC0FC49, 1.0), None, rgba(0x09100B, 1.0), self.hovered == Some(SettingsControlId::BtnOpenLeishen), 12.0, true);

        // Runtime status & V3.2 conflict / migration card (P0-2 & P0-3)
        let conflict=&snap.v32_conflict;
        if !conflict.has_conflict && !conflict.rollback_available {
            let button=rect_f(234.0,316.0,148.0,34.0);
            self.hit_boxes.insert(SettingsControlId::ToggleLegacy,button);
            draw_button(rt,&self.d2d,button,if self.show_legacy {"收起旧版设置  −"}else{"旧版设置迁移  ＋"},rgba(0xFFFFFF,0.05),None,rgba(0xCCD5E2,1.0),self.hovered==Some(SettingsControlId::ToggleLegacy),12.5,false);
            if !self.show_legacy {return}
        }
        let offset=if conflict.has_conflict || conflict.rollback_available {0.0}else{52.0};
        let info = rect_f(234.0, 312.0+offset, 682.0, 134.0);
        fill_round_rect(
            rt,
            info,
            12.0,
            if conflict.has_conflict { rgba(0x1B1813, 1.0) } else { rgba(0x101727, 1.0) },
        );
        stroke_round_rect(
            rt,
            info,
            12.0,
            if conflict.has_conflict { rgba(0xFFB020, 0.50) } else { rgba(0xFFFFFF, 0.08) },
            1.0,
        );
        draw_text(
            rt,
            &self.d2d,
            if conflict.has_conflict {
                "检测到旧版助手冲突"
            } else {
                "旧版设置"
            },
            rect_f(252.0, offset + 324.0, 440.0, 22.0),
            13.5,
            true,
            if conflict.has_conflict { rgba(0xFFB020, 1.0) } else { rgba(0xC0FC49, 1.0) },
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        let note=if conflict.has_conflict {"旧版可能同时运行。迁移会备份设置并恢复雷神快捷方式。"}else if snap.config.migrated_from_v32 {"已导入旧版设置和游戏绑定"}else{"未发现旧版冲突"};
        draw_text(rt,&self.d2d,note,rect_f(252.0,354.0+offset,646.0,22.0),13.0,false,rgba(0xCBD5E1,1.0),DWRITE_TEXT_ALIGNMENT_LEADING,DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let b_mig = rect_f(252.0, 392.0+offset, 206.0, 34.0);
        let b_rescan = rect_f(468.0, 392.0+offset, 102.0, 34.0);
        self.hit_boxes.insert(SettingsControlId::BtnAskMigrateV32, b_mig);
        self.hit_boxes.insert(SettingsControlId::BtnRescanV32, b_rescan);
        draw_button(
            rt,
            &self.d2d,
            b_mig,
            "迁移设置并恢复快捷方式",
            if conflict.has_conflict { rgba(0xFFB020, 1.0) } else { rgba(0xC0FC49, 0.16) },
            if conflict.has_conflict { None } else { Some(rgba(0xC0FC49, 0.35)) },
            if conflict.has_conflict { rgba(0x0B0F17, 1.0) } else { rgba(0xCEF88A, 1.0) },
            self.hovered == Some(SettingsControlId::BtnAskMigrateV32),
            11.5,
            true,
        );
        draw_button(rt, &self.d2d, b_rescan, "重新检测冲突", rgba(0xFFFFFF, 0.08), Some(rgba(0xFFFFFF, 0.14)), rgba(0xE2E8F0, 1.0), self.hovered == Some(SettingsControlId::BtnRescanV32), 11.5, false);

        if conflict.rollback_available {
            let b_rb = rect_f(780.0, 392.0+offset, 118.0, 34.0);
            self.hit_boxes.insert(SettingsControlId::BtnAskRollbackV32, b_rb);
            draw_button(rt, &self.d2d, b_rb, "回滚上次迁移", rgba(0xFF4D6D, 0.16), Some(rgba(0xFF4D6D, 0.45)), rgba(0xFF8CA0, 1.0), self.hovered == Some(SettingsControlId::BtnAskRollbackV32), 11.5, true);
        }
    }

    fn paint_tab_rules(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(
            rt,
            "自动暂停",

        );
        self.paint_setting_toggle_row(
            rt,
            84.0,
            "自动暂停",
            "只加速免费项目时，不触发暂停",
            snap.auto_pause_enabled,
            SettingsControlId::ToggleMaster,
        );

        // Rule 1: Wait for start stepper + toggle
        self.paint_rule_stepper_row(
            rt,
            156.0,
            "加速后未启动游戏",
            "超过等待时间后暂停",
            snap.config.rules.wait_for_start_enabled,
            format!("{} 分钟", snap.config.rules.wait_for_start_minutes),
            SettingsControlId::ToggleWaitStart,
            SettingsControlId::BtnStartMinus,
            SettingsControlId::BtnStartPlus,
        );

        // Rule 2: Game exited stepper + toggle
        self.paint_rule_stepper_row(
            rt,
            232.0,
            "游戏退出后",
            "等待期间重新进入游戏会取消暂停",
            snap.config.rules.exit_wait_enabled,
            format!("{} 分钟", snap.config.rules.exit_wait_minutes),
            SettingsControlId::ToggleExitWait,
            SettingsControlId::BtnExitMinus,
            SettingsControlId::BtnExitPlus,
        );

        // Rule 3: Client exit
        self.paint_setting_toggle_row(
            rt,
            308.0,
            "退出雷神时立即暂停",
            "最小化到托盘时继续监控",
            snap.config.rules.pause_on_client_exit,
            SettingsControlId::ToggleClientExit,
        );

        // Rule 4: Windows shutdown
        let sd_desc = snap
            .last_shutdown_result
            .as_deref()
            .unwrap_or("不含注销和睡眠，关机前可能来不及确认");
        self.paint_setting_toggle_row(
            rt,
            380.0,
            "关机或重启时尝试暂停",
            sd_desc,
            snap.config.rules.pause_on_shutdown,
            SettingsControlId::ToggleShutdown,
        );

        // Retry + Manual actions bar
        let bot = rect_f(234.0, 456.0, 682.0, 66.0);
        fill_round_rect(rt, bot, 12.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, bot, 12.0, rgba(0xFFFFFF, 0.08), 1.0);
        draw_text(rt, &self.d2d, "暂停失败自动重试次数", rect_f(252.0, 470.0, 190.0, 20.0), 13.0, true, rgba(0xF1F5F9, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &self.d2d, "复核未确认时自动重试并告警", rect_f(252.0, 492.0, 200.0, 18.0), 11.0, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let rm = rect_f(446.0, 474.0, 30.0, 30.0);
        let rp = rect_f(534.0, 474.0, 30.0, 30.0);
        self.hit_boxes.insert(SettingsControlId::BtnRetryMinus, rm);
        self.hit_boxes.insert(SettingsControlId::BtnRetryPlus, rp);
        draw_button(rt, &self.d2d, rm, "−", rgba(0x1E293B, 1.0), None, rgba(0xF8FAFC, 1.0), self.hovered == Some(SettingsControlId::BtnRetryMinus), 14.0, true);
        draw_text(rt, &self.d2d, &format!("{} 次", snap.config.rules.max_retry_attempts), rect_f(478.0, 474.0, 54.0, 30.0), 13.0, true, rgba(0xC0FC49, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_button(rt, &self.d2d, rp, "+", rgba(0x1E293B, 1.0), None, rgba(0xF8FAFC, 1.0), self.hovered == Some(SettingsControlId::BtnRetryPlus), 14.0, true);

        let b_ver = rect_f(686.0, 473.0, 102.0, 32.0);
        let b_now = rect_f(798.0, 473.0, 102.0, 32.0);
        self.hit_boxes.insert(SettingsControlId::BtnVerifyNow, b_ver);
        self.hit_boxes.insert(SettingsControlId::BtnPauseNow, b_now);
        draw_button(rt, &self.d2d, b_ver, "立即复核状态", rgba(0xC0FC49, 0.16), Some(rgba(0xC0FC49, 0.35)), rgba(0xCEF88A, 1.0), self.hovered == Some(SettingsControlId::BtnVerifyNow), 12.0, true);
        draw_button(rt, &self.d2d, b_now, "立即暂停", rgba(0xC0FC49, 1.0), None, rgba(0x09100B, 1.0), self.hovered == Some(SettingsControlId::BtnPauseNow), 12.0, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rule_stepper_row(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        y: f32,
        title: &str,
        desc: &str,
        enabled: bool,
        val_text: String,
        toggle_id: SettingsControlId,
        minus_id: SettingsControlId,
        plus_id: SettingsControlId,
    ) {
        let card = rect_f(234.0, y, 682.0, 66.0);
        fill_round_rect(rt, card, 12.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, card, 12.0, rgba(0xFFFFFF, 0.07), 1.0);
        draw_text(rt, &self.d2d, title, rect_f(252.0, y + 11.0, 400.0, 20.0), 13.5, true, rgba(0xF1F5F9, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &self.d2d, desc, rect_f(252.0, y + 35.0, 450.0, 18.0), 11.0, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let rm = rect_f(710.0, y + 18.0, 28.0, 28.0);
        let rp = rect_f(804.0, y + 18.0, 28.0, 28.0);
        self.hit_boxes.insert(minus_id, rm);
        self.hit_boxes.insert(plus_id, rp);
        draw_button(rt, &self.d2d, rm, "−", rgba(0x1E293B, 1.0), None, rgba(0xF8FAFC, 1.0), self.hovered == Some(minus_id), 14.0, true);
        draw_text(rt, &self.d2d, &val_text, rect_f(740.0, y + 18.0, 62.0, 28.0), 12.5, true, if enabled { rgba(0xC0FC49, 1.0) } else { rgba(0x64748B, 1.0) }, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_button(rt, &self.d2d, rp, "+", rgba(0x1E293B, 1.0), None, rgba(0xF8FAFC, 1.0), self.hovered == Some(plus_id), 14.0, true);

        let sw = draw_toggle_switch(rt, 860.0, y + 22.0, enabled, true);
        self.hit_boxes.insert(toggle_id, rect_f(sw.left - 8.0, sw.top - 8.0, 54.0, 38.0));
    }

    fn paint_tab_processes(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(
            rt,
            "游戏进程",

        );

        // Current active game banner
        let gcard = rect_f(234.0, 82.0, 682.0, 56.0);
        fill_round_rect(rt, gcard, 10.0, rgba(0x121C2E, 1.0));
        stroke_round_rect(rt, gcard, 10.0, rgba(0xC0FC49, 0.25), 1.0);
        let active_text = if let Some(g) = snap.active_games.first() {
            format!(
                "当前加速：{} [{}]  ·  匹配进程：{}  ·  自定义绑定：{}",
                g.game_name,
                g.platform,
                g.matched_process.as_deref().unwrap_or("尚未检测到"),
                g.bound_exe.as_deref().unwrap_or("自动识别")
            )
        } else {
            "开始加速后，可在下方指定游戏进程".to_string()
        };
        draw_text(rt, &self.d2d, &active_text, rect_f(248.0, 82.0, 654.0, 56.0), 12.0, true, rgba(0xE2E8F0, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        // Search input frame (Win32 EDIT sits inside 242,160,400,24)
        let sbox = rect_f(234.0, 152.0, 420.0, 38.0);
        fill_round_rect(rt, sbox, 10.0, rgba(0x141D2E, 1.0));
        stroke_round_rect(rt, sbox, 10.0, rgba(0x38BDF8, 0.35), 1.0);

        let b_ref = rect_f(664.0, 154.0, 74.0, 34.0);
        let b_exe = rect_f(746.0, 154.0, 82.0, 34.0);
        let b_bind = rect_f(836.0, 154.0, 80.0, 34.0);
        self.hit_boxes.insert(SettingsControlId::BtnRefreshProcs, b_ref);
        self.hit_boxes.insert(SettingsControlId::BtnBrowseExe, b_exe);
        self.hit_boxes.insert(SettingsControlId::BtnBindSelected, b_bind);
        draw_button(rt, &self.d2d, b_ref, "刷新列表", rgba(0x1E293B, 1.0), None, rgba(0xF8FAFC, 1.0), self.hovered == Some(SettingsControlId::BtnRefreshProcs), 11.5, false);
        draw_button(rt, &self.d2d, b_exe, "浏览 EXE", rgba(0xC0FC49, 0.16), Some(rgba(0xC0FC49, 0.35)), rgba(0xCEF88A, 1.0), self.hovered == Some(SettingsControlId::BtnBrowseExe), 11.5, true);
        draw_button(rt, &self.d2d, b_bind, "绑定选中", rgba(0xC0FC49, 1.0), None, rgba(0x0A110C, 1.0), self.hovered == Some(SettingsControlId::BtnBindSelected), 11.5, true);

        // Running process table (scrollable 6 rows)
        let list_rect = rect_f(234.0, 202.0, 682.0, 248.0);
        fill_round_rect(rt, list_rect, 12.0, rgba(0x0F1624, 1.0));
        stroke_round_rect(rt, list_rect, 12.0, rgba(0xFFFFFF, 0.08), 1.0);
        if self.processes.is_empty() {
            draw_text(rt, &self.d2d, "刷新列表，查看正在运行的程序", list_rect, 12.5, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        } else {
            let visible_rows = 6usize;
            for i in 0..visible_rows {
                let idx = self.proc_scroll + i;
                let Some(p) = self.processes.get(idx) else { break };
                let ry = 210.0 + (i as f32) * 39.0;
                let row = rect_f(242.0, ry, 666.0, 35.0);
                self.hit_boxes.insert(SettingsControlId::ProcRow(idx), row);
                let sel = self.selected_proc_idx == Some(idx);
                let hov = self.hovered == Some(SettingsControlId::ProcRow(idx));
                if sel {
                    fill_round_rect(rt, row, 8.0, rgba(0xC0FC49, 0.15));
                    stroke_round_rect(rt, row, 8.0, rgba(0xC0FC49, 0.55), 1.0);
                } else if hov {
                    fill_round_rect(rt, row, 8.0, rgba(0xFFFFFF, 0.05));
                }
                draw_text(rt, &self.d2d, &format!("{}.exe", p.name), rect_f(254.0, ry, 210.0, 35.0), 12.5, true, if sel { rgba(0xC0FC49, 1.0) } else { rgba(0xF1F5F9, 1.0) }, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let caption = if p.is_launcher {
                    format!("[启动器-已自动隔离] {}", p.window_title)
                } else if !p.window_title.is_empty() {
                    p.window_title.clone()
                } else {
                    "后台进程".to_string()
                };
                draw_text(rt, &self.d2d, &caption, rect_f(470.0, ry, 340.0, 35.0), 11.5, false, if p.is_launcher { rgba(0xFFB020, 0.9) } else { rgba(0x94A3B8, 1.0) }, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                draw_text(rt, &self.d2d, &format!("PID {}", p.pid), rect_f(816.0, ry, 82.0, 35.0), 11.0, false, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
        }

        // Permanent bindings section
        draw_text(rt, &self.d2d, &format!("已绑定游戏 ({})", snap.bindings.len()), rect_f(234.0, 460.0, 420.0, 22.0), 12.5, true, rgba(0xC0FC49, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let bcard = rect_f(234.0, 486.0, 682.0, 96.0);
        fill_round_rect(rt, bcard, 12.0, rgba(0x101727, 1.0));
        stroke_round_rect(rt, bcard, 12.0, rgba(0xFFFFFF, 0.06), 1.0);
        if snap.bindings.is_empty() {
            draw_text(rt, &self.d2d, "暂无绑定", bcard, 11.5, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        } else {
            for (i, b) in snap.bindings.iter().take(3).enumerate() {
                let by = 492.0 + (i as f32) * 29.0;
                draw_text(rt, &self.d2d, &format!("{}  →  {}.exe", b.game_name, b.exe_name), rect_f(248.0, by, 540.0, 24.0), 12.0, false, rgba(0xE2E8F0, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let del_r = rect_f(838.0, by + 1.0, 66.0, 22.0);
                self.hit_boxes.insert(SettingsControlId::ClearBinding(i), del_r);
                draw_button(rt, &self.d2d, del_r, "移除", rgba(0xFF4D6D, 0.16), None, rgba(0xFF8CA0, 1.0), self.hovered == Some(SettingsControlId::ClearBinding(i)), 11.0, false);
            }
        }
    }

    fn paint_tab_appearance(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(
            rt,
            "悬浮窗",

        );
        self.paint_setting_toggle_row(rt, 86.0, "始终置顶", "", snap.config.overlay.always_on_top, SettingsControlId::ToggleTopmost);

        // Opacity slider card
        let ocard = rect_f(234.0, 158.0, 682.0, 74.0);
        fill_round_rect(rt, ocard, 12.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, ocard, 12.0, rgba(0xFFFFFF, 0.07), 1.0);
        draw_text(rt, &self.d2d, "悬浮窗不透明度", rect_f(252.0, 168.0, 260.0, 20.0), 13.5, true, rgba(0xF1F5F9, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &self.d2d, &format!("{}%", snap.config.overlay.opacity_percent), rect_f(840.0, 168.0, 56.0, 20.0), 14.0, true, rgba(0xC0FC49, 1.0), DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let track = rect_f(252.0, 204.0, 640.0, 8.0);
        fill_round_rect(rt, track, 4.0, rgba(0x1E293B, 1.0));
        let ratio = ((snap.config.overlay.opacity_percent as f32 - 45.0) / 55.0).clamp(0.0, 1.0);
        let fill_w = (640.0 * ratio).max(8.0);
        fill_round_rect(rt, rect_f(252.0, 204.0, fill_w, 8.0), 4.0, rgba(0xC0FC49, 1.0));
        fill_circle(rt, 252.0 + fill_w, 208.0, 9.0, rgba(0xC0FC49, 1.0));
        let slider_hit = rect_f(248.0, 192.0, 648.0, 32.0);
        self.opacity_slider_rect = Some(track);
        self.hit_boxes.insert(SettingsControlId::OpacitySlider, slider_hit);

        self.paint_setting_toggle_row(rt, 244.0, "靠近屏幕边缘时吸附", "", snap.config.overlay.edge_snap, SettingsControlId::ToggleEdgeSnap);
        self.paint_setting_toggle_row(rt, 316.0, "悬停在迷你条文字上半秒后展开", "", snap.config.overlay.hover_expand_when_collapsed, SettingsControlId::ToggleHoverExpand);

        // Fullscreen mode 3-way selector
        let fcard = rect_f(234.0, 388.0, 682.0, 92.0);
        fill_round_rect(rt, fcard, 12.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, fcard, 12.0, rgba(0xFFFFFF, 0.07), 1.0);
        draw_text(rt, &self.d2d, "全屏游戏时的悬浮窗模式", rect_f(252.0, 400.0, 340.0, 20.0), 13.5, true, rgba(0xF1F5F9, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let modes = [
            (0u8, "自动隐藏", FullscreenBehavior::AutoHide),
            (1u8, "迷你条", FullscreenBehavior::LowDistraction),
            (2u8, "保持正常显示", FullscreenBehavior::KeepVisible),
        ];
        for (i, (m, label, variant)) in modes.iter().enumerate() {
            let r = rect_f(252.0 + i as f32 * 218.0, 430.0, 206.0, 36.0);
            self.hit_boxes.insert(SettingsControlId::FsMode(*m), r);
            let active = snap.config.overlay.fullscreen_behavior == *variant;
            draw_button(
                rt,
                &self.d2d,
                r,
                label,
                if active { rgba(0xC0FC49, 0.18) } else { rgba(0x0B101B, 1.0) },
                Some(if active { rgba(0xC0FC49, 0.85) } else { rgba(0xFFFFFF, 0.1) }),
                if active { rgba(0xC0FC49, 1.0) } else { rgba(0xCBD5E1, 1.0) },
                self.hovered == Some(SettingsControlId::FsMode(*m)),
                12.0,
                active,
            );
        }

        let b_rst = rect_f(234.0, 496.0, 168.0, 34.0);
        self.hit_boxes.insert(SettingsControlId::BtnResetOverlayPos, b_rst);
        draw_button(rt, &self.d2d, b_rst, "重置悬浮窗到默认位置", rgba(0xFFFFFF, 0.08), Some(rgba(0xFFFFFF, 0.14)), rgba(0xE2E8F0, 1.0), self.hovered == Some(SettingsControlId::BtnResetOverlayPos), 12.0, false);
    }

    fn paint_tab_notifications(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(rt,"通知");
        self.paint_setting_toggle_row(rt, 88.0, "倒计时开始", "", snap.config.notifications.notify_countdown, SettingsControlId::ToggleNotifyCountdown);
        self.paint_setting_toggle_row(rt, 160.0, "已确认暂停", "", snap.config.notifications.notify_pause_success, SettingsControlId::ToggleNotifySuccess);
        self.paint_setting_toggle_row(rt, 232.0, "暂停失败或重试", "", snap.config.notifications.notify_pause_failure, SettingsControlId::ToggleNotifyFailure);
        self.paint_setting_toggle_row(rt, 304.0, "账号已停计，但本机仍在加速", "", snap.config.notifications.notify_state_mismatch, SettingsControlId::ToggleNotifyMismatch);
        self.paint_setting_toggle_row(rt, 376.0, "出现提醒时展开悬浮窗", "", snap.config.notifications.restore_overlay_on_alert, SettingsControlId::ToggleRestoreOnAlert);
    }

    fn paint_tab_history_stats(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(
            rt,
            "统计与历史",

        );

        // 4 KPI Cards
        let kpis = [
            ("今日实际加速", format_duration_short(snap.stats.today_accel_seconds), "当日累计有效加速", rgba(0xF8FAFC, 1.0)),
            ("本月实际加速", format_duration_short(snap.stats.month_accel_seconds), "当月累计有效加速", rgba(0xC0FC49, 1.0)),
            ("自动暂停次数", format!("{} 次", snap.stats.auto_pause_count), &format!("双次复核成功 {} 次", snap.stats.verified_pause_count), rgba(0xF8FAFC, 1.0)),
            ("预计节省时长", format_duration_short(snap.stats.estimated_saved_seconds), "按下方规则估算", rgba(0xC0FC49, 1.0)),
        ];
        for (i, (title, val, sub, col)) in kpis.iter().enumerate() {
            let kx = 234.0 + i as f32 * 173.0;
            let kr = rect_f(kx, 80.0, 163.0, 78.0);
            fill_round_rect(rt, kr, 12.0, rgba(0x151D2B, 1.0));
            stroke_round_rect(rt, kr, 12.0, rgba(0xFFFFFF, 0.08), 1.0);
            draw_text(rt, &self.d2d, title, rect_f(kx + 12.0, 88.0, 140.0, 16.0), 11.0, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text_ex(rt, &self.d2d, "Bahnschrift", val, rect_f(kx + 12.0, 106.0, 140.0, 28.0), 22.0, DWRITE_FONT_WEIGHT_BOLD, false, *col, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, false);
            draw_text(rt, &self.d2d, sub, rect_f(kx + 12.0, 136.0, 140.0, 16.0), 10.0, false, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        // Transparent savings calculation basis line
        draw_text(
            rt,
            &self.d2d,
            &format!("计算依据：{}", snap.stats.savings_methodology),
            rect_f(234.0, 164.0, 682.0, 18.0),
            10.5,
            false,
            rgba(0x94A3B8, 0.9),
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        // Top games ranking chart
        let rcard = rect_f(234.0, 188.0, 682.0, 114.0);
        fill_round_rect(rt, rcard, 12.0, rgba(0x101727, 1.0));
        stroke_round_rect(rt, rcard, 12.0, rgba(0xFFFFFF, 0.07), 1.0);
        draw_text(rt, &self.d2d, "本月各游戏加速时长排行", rect_f(248.0, 195.0, 260.0, 18.0), 12.0, true, rgba(0xC0FC49, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if snap.stats.top_games.is_empty() {
            draw_text(rt, &self.d2d, "暂无本月加速排行数据，开启游戏加速后自动统计。", rect_f(248.0, 224.0, 640.0, 60.0), 12.0, false, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        } else {
            let max_s = snap.stats.top_games.first().map(|g| g.total_seconds.max(1)).unwrap_or(1) as f32;
            for (i, g) in snap.stats.top_games.iter().take(3).enumerate() {
                let gy = 220.0 + i as f32 * 26.0;
                draw_text(rt, &self.d2d, &g.game_name, rect_f(248.0, gy, 130.0, 20.0), 11.5, false, rgba(0xE2E8F0, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let bw = 420.0;
                fill_round_rect(rt, rect_f(386.0, gy + 6.0, bw, 8.0), 4.0, rgba(0x1E293B, 1.0));
                let fg_w = (bw * (g.total_seconds as f32 / max_s)).max(6.0);
                fill_round_rect(rt, rect_f(386.0, gy + 6.0, fg_w, 8.0), 4.0, if i == 0 { rgba(0xC0FC49, 1.0) } else { rgba(0xC0FC49, 1.0) });
                draw_text(rt, &self.d2d, &format_duration_short(g.total_seconds), rect_f(814.0, gy, 88.0, 20.0), 11.5, true, rgba(0xCBD5E1, 1.0), DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
        }

        // Toolbar: retention days + export + clear
        let ty = 312.0;
        draw_text(rt, &self.d2d, "日志保留：", rect_f(234.0, ty, 66.0, 28.0), 11.5, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        for (i, &days) in [7u32, 30, 90, 365].iter().enumerate() {
            let dr = rect_f(300.0 + i as f32 * 56.0, ty, 50.0, 28.0);
            self.hit_boxes.insert(SettingsControlId::RetentionDays(days), dr);
            let act = snap.config.history_retention_days == days;
            draw_button(rt, &self.d2d, dr, &format!("{}天", days), if act { rgba(0xC0FC49, 0.2) } else { rgba(0x151D2B, 1.0) }, Some(if act { rgba(0xC0FC49, 0.8) } else { rgba(0xFFFFFF, 0.1) }), if act { rgba(0xCEF88A, 1.0) } else { rgba(0x94A3B8, 1.0) }, self.hovered == Some(SettingsControlId::RetentionDays(days)), 11.0, act);
        }

        let b_csv = rect_f(662.0, ty, 80.0, 28.0);
        let b_json = rect_f(748.0, ty, 82.0, 28.0);
        let b_clr = rect_f(836.0, ty, 80.0, 28.0);
        self.hit_boxes.insert(SettingsControlId::BtnExportCsv, b_csv);
        self.hit_boxes.insert(SettingsControlId::BtnExportJson, b_json);
        self.hit_boxes.insert(SettingsControlId::BtnAskClearHistory, b_clr);
        draw_button(rt, &self.d2d, b_csv, "导出 CSV", rgba(0x1E293B, 1.0), None, rgba(0xE2E8F0, 1.0), self.hovered == Some(SettingsControlId::BtnExportCsv), 11.0, false);
        draw_button(rt, &self.d2d, b_json, "导出 JSON", rgba(0x1E293B, 1.0), None, rgba(0xE2E8F0, 1.0), self.hovered == Some(SettingsControlId::BtnExportJson), 11.0, false);
        draw_button(rt, &self.d2d, b_clr, "清空记录", rgba(0xFF4D6D, 0.16), Some(rgba(0xFF4D6D, 0.4)), rgba(0xFF8CA0, 1.0), self.hovered == Some(SettingsControlId::BtnAskClearHistory), 11.0, true);

        // History list table
        let hcard = rect_f(234.0, 350.0, 682.0, 230.0);
        fill_round_rect(rt, hcard, 12.0, rgba(0x0F1624, 1.0));
        stroke_round_rect(rt, hcard, 12.0, rgba(0xFFFFFF, 0.08), 1.0);
        draw_text(rt, &self.d2d, "游戏名称", rect_f(246.0, 356.0, 130.0, 20.0), 11.0, true, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &self.d2d, "时间线 (开始 / 暂停)", rect_f(380.0, 356.0, 175.0, 20.0), 11.0, true, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &self.d2d, "触发原因", rect_f(560.0, 356.0, 155.0, 20.0), 11.0, true, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt, &self.d2d, "结果 / 备注", rect_f(720.0, 356.0, 186.0, 20.0), 11.0, true, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        fill_round_rect(rt, rect_f(242.0, 380.0, 666.0, 1.0), 0.0, rgba(0xFFFFFF, 0.07));

        if self.history.is_empty() {
            draw_text(rt, &self.d2d, "暂无自动暂停操作历史记录", rect_f(242.0, 410.0, 666.0, 120.0), 12.5, false, rgba(0x64748B, 1.0), DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        } else {
            for i in 0..5usize {
                let idx = self.history_scroll + i;
                let Some(item) = self.history.get(idx) else { break };
                let ry = 388.0 + i as f32 * 37.0;
                draw_text(rt, &self.d2d, &item.game_name, rect_f(246.0, ry, 130.0, 32.0), 12.0, true, rgba(0xF1F5F9, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let timeline = format!(
                    "{} → {}",
                    item.accel_start_time.get(5..16).unwrap_or(&item.accel_start_time),
                    item.pause_time.as_deref().and_then(|s| s.get(11..16)).unwrap_or("--")
                );
                draw_text(rt, &self.d2d, &timeline, rect_f(380.0, ry, 175.0, 32.0), 11.0, false, rgba(0xCBD5E1, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                draw_text(rt, &self.d2d, &item.trigger_reason, rect_f(560.0, ry, 155.0, 32.0), 11.0, false, rgba(0x94A3B8, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let (res_txt, res_col) = if item.pause_success && item.local_stopped {
                    ("已确认暂停".to_string(), rgba(0xC0FC49, 1.0))
                } else if item.pause_success {
                    ("账号停计/本机延迟".to_string(), rgba(0xFFB020, 1.0))
                } else {
                    (
                        item.error_reason.clone().unwrap_or_else(|| "未确认暂停".to_string()),
                        rgba(0xFF4D6D, 1.0),
                    )
                };
                draw_text(rt, &self.d2d, &res_txt, rect_f(720.0, ry, 186.0, 32.0), 11.0, true, res_col, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
        }
    }

    fn paint_tab_privacy(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
    ) {
        self.paint_page_header(rt,"隐私与数据");
        for (i,(title,desc)) in [
            ("本地数据","设置、游戏绑定和历史记录保存在这台电脑上。可在「统计与历史」清空记录。"),
            ("账号与时长","助手从雷神日志读取登录凭据，向雷神查询余额或请求暂停。"),
            ("暂停结果","助手使用雷神非公开接口。若暂停未确认，请打开雷神检查剩余时长。")
        ].iter().enumerate(){
            let y=86.0+i as f32*88.0;
            fill_round_rect(rt,rect_f(234.0,y,682.0,76.0),12.0,rgba(0x151D2B,1.0));
            draw_text(rt,&self.d2d,title,rect_f(252.0,y+12.0,640.0,24.0),14.0,true,rgba(0xF8FAFC,1.0),DWRITE_TEXT_ALIGNMENT_LEADING,DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            draw_text(rt,&self.d2d,desc,rect_f(252.0,y+39.0,640.0,22.0),13.0,false,rgba(0xBBC7D8,1.0),DWRITE_TEXT_ALIGNMENT_LEADING,DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        let b_dir=rect_f(234.0,354.0,154.0,36.0);
        self.hit_boxes.insert(SettingsControlId::BtnOpenDataDir, b_dir);
        draw_button(rt, &self.d2d, b_dir, "打开本地数据目录 ↗", rgba(0xC0FC49, 0.16), Some(rgba(0xC0FC49, 0.35)), rgba(0xCEF88A, 1.0), self.hovered == Some(SettingsControlId::BtnOpenDataDir), 12.0, true);
    }

    fn paint_tab_about(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        snap: &StateSnapshot,
    ) {
        self.paint_page_header(rt,"关于");
        let card = rect_f(234.0, 88.0, 682.0, 106.0);
        fill_round_rect(rt, card, 14.0, rgba(0x151D2B, 1.0));
        stroke_round_rect(rt, card, 14.0, rgba(0xFFFFFF, 0.08), 1.0);
        draw_esports_bolt(rt, 260.0, 114.0, 1.9, rgba(0xC0FC49, 1.0));
        draw_text(rt, &self.d2d, "雷神时长助手", rect_f(312.0, 110.0, 340.0, 28.0), 20.0, true, rgba(0xF8FAFC, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text(rt,&self.d2d,&format!("版本 {}   ·   非官方工具",snap.version),rect_f(312.0,142.0,380.0,20.0),13.0,false,rgba(0xBDC8DA,1.0),DWRITE_TEXT_ALIGNMENT_LEADING,DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let b_quit=rect_f(234.0,220.0,138.0,36.0);
        self.hit_boxes.insert(SettingsControlId::BtnAskQuitAll, b_quit);
        draw_button(rt, &self.d2d, b_quit, "退出助手", rgba(0xFF4D6D, 0.16), Some(rgba(0xFF4D6D, 0.45)), rgba(0xFF8CA0, 1.0), self.hovered == Some(SettingsControlId::BtnAskQuitAll), 12.5, true);
    }

    fn paint_modal(
        &mut self,
        rt: &windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget,
        kind: ConfirmModalKind,
    ) {
        fill_round_rect(rt, rect_f(0.0, 0.0, SETTINGS_W_DIP, SETTINGS_H_DIP), 0.0, rgba(0x03060C, 0.72));
        let mr = rect_f(280.0, 210.0, 380.0, 200.0);
        fill_round_rect(rt, mr, 16.0, rgba(0x111828, 1.0));
        stroke_round_rect(rt, mr, 16.0, rgba(0xFF4D6D, 0.55), 1.2);
        let (title, desc, ok_txt) = match kind {
            ConfirmModalKind::ClearHistory => (
                "清空全部历史与统计？",
                "将永久删除本机的历史与统计记录，无法撤销。",
                "确认清空",
            ),
            ConfirmModalKind::QuitAll => (
                "完全退出雷神时长助手？",
                "退出后，自动暂停和关机暂停都会停止。",
                "确认退出",
            ),
            ConfirmModalKind::MigrateV32 => (
                "确认从 V3.2 迁移并恢复快捷方式？",
                "将备份设置和快捷方式，关闭旧版助手，恢复雷神快捷方式并导入设置和游戏绑定。",
                "确认迁移",
            ),
            ConfirmModalKind::RollbackV32 => (
                "回滚上次 V3.2 迁移？",
                "将从本地备份还原迁移前的桌面/开始菜单快捷方式、V3.2 自启项以及迁移前的 V4.1 配置与游戏绑定。",
                "确认回滚",
            ),
        };
        draw_text(rt, &self.d2d, title, rect_f(306.0, 232.0, 328.0, 26.0), 17.0, true, rgba(0xF8FAFC, 1.0), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        draw_text_ex(rt, &self.d2d, "Microsoft YaHei UI", desc, rect_f(306.0, 268.0, 328.0, 64.0), 12.5, DWRITE_FONT_WEIGHT_NORMAL, false, rgba(0xCBD5E1, 0.95), DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, true);

        let b_cancel = rect_f(306.0, 350.0, 156.0, 38.0);
        let b_ok = rect_f(478.0, 350.0, 156.0, 38.0);
        self.hit_boxes.insert(SettingsControlId::ModalCancel, b_cancel);
        self.hit_boxes.insert(SettingsControlId::ModalConfirm, b_ok);
        draw_button(rt, &self.d2d, b_cancel, "取消", rgba(0x1E293B, 1.0), None, rgba(0xE2E8F0, 1.0), self.hovered == Some(SettingsControlId::ModalCancel), 12.5, false);
        draw_button(rt, &self.d2d, b_ok, ok_txt, rgba(0xFF4D6D, 1.0), None, rgba(0xFFFFFF, 1.0), self.hovered == Some(SettingsControlId::ModalConfirm), 12.5, true);
        let _ = DWRITE_FONT_WEIGHT_SEMI_BOLD;
    }
}

fn pick_open_file(owner: HWND, title: &str, filter: &str) -> Option<String> {
    let mut file_buf = vec![0u16; 520];
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let filter_w: Vec<u16> = filter.encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            Some(String::from_utf16_lossy(&file_buf[..end]))
        } else {
            None
        }
    }
}

fn pick_save_file(owner: HWND, title: &str, filter: &str, default_name: &str) -> Option<String> {
    let mut file_buf = vec![0u16; 520];
    for (i, u) in default_name.encode_utf16().enumerate() {
        if i + 1 < file_buf.len() {
            file_buf[i] = u;
        }
    }
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let filter_w: Vec<u16> = filter.encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        lpstrFile: windows::core::PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    unsafe {
        if GetSaveFileNameW(&mut ofn).as_bool() {
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            Some(String::from_utf16_lossy(&file_buf[..end]))
        } else {
            None
        }
    }
}
