#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod d2d;
mod fullscreen;
mod ipc_client;
mod overlay;
mod settings;
mod tray;

use crate::fullscreen::is_fullscreen_game_active;
use crate::ipc_client::{IpcBridge, WM_IPC_EVENT};
use crate::overlay::{OverlayAction, OverlayWindow};
use crate::settings::{SettingsAction, SettingsTab, SettingsWindow, SEARCH_EDIT_ID};
use crate::tray::{
    TrayController, TRAY_CMD_OPEN_LEISHEN, TRAY_CMD_OPEN_SETTINGS, TRAY_CMD_PAUSE_NOW,
    TRAY_CMD_QUIT_ALL, TRAY_CMD_TOGGLE_AUTO, TRAY_CMD_TOGGLE_OVERLAY, WM_TRAY_ICON,
};
use leishen_shared::config::AppConfig;
use leishen_shared::protocol::{
    ActiveGameView, BalanceTrend, CountdownReason, CountdownView, DaemonEvent, GameBindingItem,
    GameRankItem, HistoryRecord, LocalAccelState, RunningProcessItem, ServerBillingState,
    StateSnapshot, StatsSummary, UiCommand, V32ConflictStatus, VerificationView,
};
use std::cell::RefCell;
use std::sync::atomic::AtomicIsize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, COLORREF, GetLastError, HWND, LPARAM, LRESULT, WPARAM, ERROR_ALREADY_EXISTS};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, SetBkColor, SetTextColor, HDC, PAINTSTRUCT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
const WM_MOUSELEAVE: u32 = 0x02A3;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DispatchMessageW, GetMessageW, LoadCursorW, PostQuitMessage, SetCursor,
    SetTimer, TranslateMessage, EN_CHANGE, IDC_ARROW, IDC_HAND, KillTimer, MA_NOACTIVATE, MSG,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE, WM_TIMER,
};

const TIMER_ANIM_ID: usize = 1;
const TIMER_FS_CHECK_ID: usize = 2;

struct UiApp {
    overlay: OverlayWindow,
    settings: SettingsWindow,
    tray: TrayController,
    ipc: Option<IpcBridge>,
    snapshot: StateSnapshot,
    first_snap_applied: bool,
    own_pid: u32,
}

thread_local! {
    static APP: RefCell<Option<UiApp>> = const { RefCell::new(None) };
}

fn default_snapshot() -> StateSnapshot {
    StateSnapshot {
        version: env!("CARGO_PKG_VERSION").to_string(),
        daemon_pid: 0,
        leishen_running: false,
        leishen_path: None,
        leishen_pids: vec![],
        auto_pause_enabled: true,
        is_verifying: false,
        round_skipped: false,
        manual_override: false,
        last_game_name: String::new(),
        status_tag: "连接后台服务".to_string(),
        status_headline: "正在连接".to_string(),
        status_detail: "正在同步雷神状态…".to_string(),
        accent_kind: "cyan".to_string(),
        active_games: vec![],
        countdown: None,
        verification: VerificationView::default(),
        last_shutdown_result: None,
        config: AppConfig::default(),
        stats: StatsSummary::default(),
        bindings: vec![],
        has_session_token: false,
        v32_conflict: V32ConflictStatus::default(),
    }
}

fn demo_snapshot(mode: &str) -> StateSnapshot {
    let mut s = default_snapshot();
    s.daemon_pid = std::process::id();
    s.leishen_running = true;
    s.leishen_path = Some(r"D:\Program Files (x86)\LeiGod_Acc".to_string());
    s.leishen_pids = vec![18420];
    s.has_session_token = true;
    s.last_game_name = "星露谷物语".to_string();
    s.verification.balance_text = "1498时42分15秒".to_string();
    s.verification.remaining_seconds = Some(5395335);
    s.verification.checked_at = Some("22:55:10".to_string());
    s.stats = StatsSummary {
        today_accel_seconds: 8280,
        month_accel_seconds: 167700,
        auto_pause_count: 24,
        verified_pause_count: 24,
        estimated_saved_seconds: 43200,
        savings_methodology: "仅统计双次复核成功的自动暂停，按保守遗忘基线(上限 30 分钟/次，且不超当日余量与下次加速间隔)累加，绝无伪造。".to_string(),
        top_games: vec![
            GameRankItem { game_name: "无畏契约".into(), total_seconds: 66000, session_count: 14 },
            GameRankItem { game_name: "星露谷物语".into(), total_seconds: 45900, session_count: 9 },
            GameRankItem { game_name: "绝地求生 PUBG".into(), total_seconds: 29400, session_count: 7 },
        ],
    };
    s.bindings = vec![
        GameBindingItem {
            game_id: 259,
            game_name: "星露谷物语".into(),
            exe_name: "StardewModdingAPI".into(),
            updated_at: "2026-12-27 21:30:00".into(),
        },
    ];
    let game = ActiveGameView {
        game_id: 259,
        game_name: "星露谷物语".into(),
        platform: "Steam".into(),
        is_free: false,
        is_starting: false,
        seen_running: mode != "countdown",
        matched_process: if mode == "playing" { Some("Stardew Valley".into()) } else { None },
        matched_pid: if mode == "playing" { Some(14820) } else { None },
        bound_exe: None,
        cover_path: leishen_shared::games::find_game_cover("星露谷物语"),
        has_builtin_rule: true,
        accel_started_ts: chrono::Local::now().timestamp() - 3600,
    };
    s.active_games = vec![game];

    match mode {
        "conflict" => {
            s.active_games.clear(); s.v32_conflict.has_conflict=true;
            s.status_tag="实时监控中".into();
        }
        "idle" | "compact" => {
            s.config.overlay.collapsed=mode=="compact";
            s.active_games.clear();
            s.status_tag="实时监控中".into();
            s.accent_kind="volt".into();
        }
        "countdown" => {
            s.status_tag = "退出暂停倒计时".into();
            s.status_headline = "星露谷物语".into();
            s.status_detail = "重新进入游戏将自动取消暂停".into();
            s.accent_kind = "volt".into();
            s.countdown = Some(CountdownView {
                reason: CountdownReason::GameExited,
                remaining_seconds: 48,
                total_seconds: 60,
                retry_attempt: 0,
                max_retries: 3,
            });
        }
        "mismatch" => {
            s.status_tag = "状态差异告警".into();
            s.status_headline = "账号已停计 · 本机仍在加速".into();
            s.status_detail = "服务端余额已停扣，请在雷神手动断开加速".into();
            s.accent_kind = "amber".into();
            s.has_session_token = false;
            s.verification.server_state = ServerBillingState::PausedConfirmed;
            s.verification.local_state = LocalAccelState::Accelerating;
            s.verification.balance_trend = BalanceTrend::Stable;
            s.verification.server_paused_but_local_active = true;
        }
        "mini" => {
            s.config.overlay.collapsed = true;
            s.status_tag = "退出暂停倒计时".into();
            s.status_headline = "星露谷物语".into();
            s.accent_kind = "volt".into();
            s.countdown = Some(CountdownView {
                reason: CountdownReason::GameExited,
                remaining_seconds: 42,
                total_seconds: 60,
                retry_attempt: 0,
                max_retries: 3,
            });
        }
        _ => {
            s.status_tag = "游戏运行中".into();
            s.status_headline = "星露谷物语".into();
            s.status_detail = "已锁定进程 Stardew Valley · 退出后 1 分钟自动暂停".into();
            s.accent_kind = "volt".into();
        }
    }
    s
}

fn demo_history() -> Vec<HistoryRecord> {
    vec![
        HistoryRecord {
            id: 1,
            game_id: 259,
            game_name: "无畏契约".into(),
            accel_start_time: "2026-12-27 21:10:00".into(),
            game_start_time: Some("2026-12-27 21:10:18".into()),
            game_exit_time: Some("2026-12-27 22:31:00".into()),
            pause_time: Some("2026-12-27 22:32:04".into()),
            trigger_reason: "游戏退出超时 (1 分钟)".into(),
            pause_success: true,
            server_verified: true,
            local_stopped: true,
            error_reason: None,
            active_accel_seconds: 4920,
            saved_seconds_est: 1800,
            saved_basis: "保守基线30分钟".into(),
        },
        HistoryRecord {
            id: 2,
            game_id: 2106,
            game_name: "鹅鸭杀".into(),
            accel_start_time: "2026-12-27 19:40:00".into(),
            game_start_time: None,
            game_exit_time: None,
            pause_time: Some("2026-12-27 19:45:05".into()),
            trigger_reason: "未启动游戏超时 (5 分钟)".into(),
            pause_success: true,
            server_verified: true,
            local_stopped: true,
            error_reason: None,
            active_accel_seconds: 300,
            saved_seconds_est: 1800,
            saved_basis: "保守基线30分钟".into(),
        },
        HistoryRecord {
            id: 3,
            game_id: 259,
            game_name: "星露谷物语".into(),
            accel_start_time: "2026-12-27 16:02:00".into(),
            game_start_time: Some("2026-12-27 16:02:30".into()),
            game_exit_time: Some("2026-12-27 17:14:00".into()),
            pause_time: Some("2026-12-27 17:15:06".into()),
            trigger_reason: "客户端退出立即暂停".into(),
            pause_success: true,
            server_verified: true,
            local_stopped: false,
            error_reason: Some("账号已停计但本机延迟".into()),
            active_accel_seconds: 4380,
            saved_seconds_est: 3600,
            saved_basis: "保守基线60分钟".into(),
        },
    ]
}

fn offscreen_preview() -> bool {
    std::env::args().any(|a|a=="--demo") && std::env::args().any(|a|a=="--offscreen")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let open_settings_immediately = args.iter().any(|a| a == "--settings");
    let demo_mode = args
        .iter()
        .position(|a| a == "--demo")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let demo_tab = args
        .iter()
        .position(|a| a == "--tab")
        .and_then(|i| args.get(i + 1))
        .cloned();

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // Single-instance Mutex for UI (bypassed only in demo mode)
    let mutex_guard = if demo_mode.is_none() {
        let name: Vec<u16> = "Local\\LeishenHelperV4_UI_Mutex\0".encode_utf16().collect();
        let Ok(h) = (unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())) }) else {
            return;
        };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(h);
            }
            return;
        }
        Some(h)
    } else {
        None
    };

    let overlay = match OverlayWindow::create(overlay_wnd_proc) {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut settings = match SettingsWindow::create(settings_wnd_proc) {
        Ok(w) => w,
        Err(_) => return,
    };
    let tray = TrayController::new(overlay.hwnd);

    let (snapshot, ipc) = if let Some(ref mode) = demo_mode {
        settings.history = demo_history();
        settings.processes = vec![
            RunningProcessItem { pid: 14820, name: "Stardew Valley".into(), exe_path: "".into(), window_title: "星露谷物语".into(), is_launcher: false, rank: 1 },
            RunningProcessItem { pid: 18420, name: "leigod".into(), exe_path: "".into(), window_title: "雷神加速器".into(), is_launcher: true, rank: 4 },
            RunningProcessItem { pid: 8920, name: "steam".into(), exe_path: "".into(), window_title: "Steam".into(), is_launcher: true, rank: 4 },
        ];
        (demo_snapshot(mode), None)
    } else {
        let notify_hwnd = Arc::new(AtomicIsize::new(overlay.hwnd.0 as isize));
        let bridge = IpcBridge::start(notify_hwnd);
        (default_snapshot(), Some(bridge))
    };

    if let Some(ref t) = demo_tab {
        settings.active_tab = match t.as_str() {
            "rules" => SettingsTab::Rules,
            "processes" => SettingsTab::Processes,
            "appearance" => SettingsTab::Appearance,
            "notifications" => SettingsTab::Notifications,
            "history" => SettingsTab::HistoryStats,
            "privacy" => SettingsTab::PrivacySecurity,
            "about" => SettingsTab::About,
            _ => SettingsTab::General,
        };
    }

    let own_pid = unsafe { GetCurrentProcessId() };
    let overlay_hwnd = overlay.hwnd;

    APP.with(|cell| {
        let mut app = UiApp {
            overlay,
            settings,
            tray,
            ipc,
            snapshot,
            first_snap_applied: demo_mode.is_some(),
            own_pid,
        };
        app.overlay.sync_window_metrics(&app.snapshot, true);
        app.overlay.invalidate();
        if open_settings_immediately || demo_tab.is_some() {
            app.settings.show();
        }
        *cell.borrow_mut() = Some(app);
    });

    unsafe {
        // 120ms gentle animation / hover-collapse timer (0% CPU when idle)
        let _ = SetTimer(overlay_hwnd, TIMER_ANIM_ID, 120, None);
        // 1.5s fullscreen game detector timer
        let _ = SetTimer(overlay_hwnd, TIMER_FS_CHECK_ID, 1500, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = KillTimer(overlay_hwnd, TIMER_ANIM_ID);
        let _ = KillTimer(overlay_hwnd, TIMER_FS_CHECK_ID);
    }

    APP.with(|cell| {
        if let Some(app) = cell.borrow_mut().take() {
            if let Some(ref ipc) = app.ipc {
                ipc.stop();
            }
        }
    });

    if let Some(h) = mutex_guard {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
    unsafe {
        CoUninitialize();
    }
}

fn send_cmd(app: &UiApp, cmd: UiCommand) {
    if let Some(ref ipc) = app.ipc {
        ipc.send(cmd);
    }
}

fn drain_ipc_events(app: &mut UiApp) {
    let mut events = Vec::new();
    if let Some(ref ipc) = app.ipc {
        while let Ok(ev) = ipc.event_rx.try_recv() {
            events.push(ev);
        }
    }
    for ev in events {
        match ev {
            DaemonEvent::Snapshot { data } => {
                let first = !app.first_snap_applied;
                app.first_snap_applied = true;
                    app.snapshot = *data;
                    if !app.snapshot.active_games.iter().any(|g|g.matched_pid.is_some()) {app.overlay.fullscreen_active=false;app.overlay.pin_expanded=false;}
                    if !app.snapshot.config.overlay.collapsed {app.overlay.hover_expanded=false;app.overlay.hover_since=None;}
                app.overlay.sync_window_metrics(&app.snapshot, first);
                app.overlay.invalidate();
                if app.settings.visible {
                    app.settings.invalidate();
                }
            }
            DaemonEvent::Notification { data } => {
                app.tray.notify(&data.level, &data.title, &data.message);
                if app.snapshot.config.notifications.restore_overlay_on_alert
                    && (data.level == "warn" || data.level == "error")
                {
                    app.overlay.visible = true;
                    app.overlay.hover_expanded = true;
                    app.overlay.sync_window_metrics(&app.snapshot, false);
                    app.overlay.invalidate();
                }
            }
            DaemonEvent::ProcessList { items } => {
                app.settings.processes = items;
                app.settings.proc_scroll = 0;
                app.settings.selected_proc_idx = None;
                app.settings.invalidate();
            }
            DaemonEvent::HistoryList { items } => {
                app.settings.history = items;
                app.settings.history_scroll = 0;
                app.settings.invalidate();
            }
            DaemonEvent::ExportDone { ok, message } | DaemonEvent::ActionAck { ok, message } => {
                app.settings.toast_banner = Some((ok, message));
                if app.settings.visible {
                    app.settings.invalidate();
                }
            }
            DaemonEvent::ShutdownUi { reason: _ } => unsafe {
                PostQuitMessage(0);
            },
        }
    }
}

fn signed_lo_hi(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            let hit_code = (lparam.0 & 0xFFFF) as u32;
            if hit_code == 1 {
                // HTCLIENT: show hand cursor on interactive controls, crisp arrow elsewhere (never spinning wait cursor!)
                let mut is_btn = false;
                APP.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(app) = guard.as_ref() {
                            is_btn = app.overlay.hovered_ctrl.is_some();
                        }
                    }
                });
                let cur_id = if is_btn { IDC_HAND } else { IDC_ARROW };
                if let Ok(cur) = LoadCursorW(None, cur_id) {
                    SetCursor(cur);
                }
                return LRESULT(1);
            }
        }
        WM_MOUSEACTIVATE => {
            // CRITICAL: Floating overlay NEVER steals focus from active games!
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_IPC_EVENT => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        drain_ipc_events(app);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if wparam.0 == TIMER_ANIM_ID {
                            if app.overlay.hover_since.is_some_and(|t| t.elapsed()>=Duration::from_millis(480)){
                                app.overlay.hover_since=None;
                                if app.overlay.mouse_inside && !app.overlay.dragging && app.overlay.can_expand_in_place()
                                    && app.snapshot.config.overlay.collapsed && app.snapshot.config.overlay.hover_expand_when_collapsed {
                                    app.overlay.hover_expanded=true;
                                    app.overlay.sync_window_metrics(&app.snapshot,false);
                                    app.overlay.invalidate();
                                }
                            }
                            if let Some(left) = app.overlay.leave_at {
                                if !app.overlay.mouse_inside
                                    && Instant::now().duration_since(left)
                                        >= Duration::from_millis(320)
                                {
                                    app.overlay.hover_expanded = false;
                                    app.overlay.leave_at = None;
                                    app.overlay.sync_window_metrics(&app.snapshot, false);
                                    app.overlay.invalidate();
                                }
                            }
                            // Only animate pulse when visible & actively monitoring/counting down
                            if app.overlay.visible
                                && (app.snapshot.countdown.is_some()
                                    || !app.snapshot.active_games.is_empty()
                                    || app.snapshot.verification.server_paused_but_local_active)
                            {
                                app.overlay.pulse_phase =
                                    (app.overlay.pulse_phase + 0.28) % 6.28318;
                                app.overlay.invalidate();
                            }
                        } else if wparam.0 == TIMER_FS_CHECK_ID {
                            let fs = is_fullscreen_game_active(app.own_pid,&app.snapshot.active_games);
                            if fs != app.overlay.fullscreen_active {
                                app.overlay.fullscreen_active = fs;
                                app.overlay.pin_expanded=false;
                                app.overlay.sync_window_metrics(&app.snapshot, false);
                                app.overlay.invalidate();
                            }
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONDBLCLK {
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(app) = guard.as_mut() {
                            app.overlay.visible = true;
                            app.overlay.sync_window_metrics(&app.snapshot, false);
                            app.overlay.invalidate();
                        }
                    }
                });
            } else if ev == WM_RBUTTONUP {
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(app) = guard.as_mut() {
                            let cmd = app
                                .tray
                                .show_menu(app.overlay.visible, app.snapshot.auto_pause_enabled);
                            match cmd {
                                TRAY_CMD_TOGGLE_OVERLAY => {
                                    app.overlay.visible = !app.overlay.visible;
                                    app.overlay.sync_window_metrics(&app.snapshot, false);
                                }
                                TRAY_CMD_OPEN_SETTINGS => {
                                    app.settings.show();
                                    send_cmd(app, UiCommand::QueryHistory { limit: 120 });
                                }
                                TRAY_CMD_PAUSE_NOW => send_cmd(app, UiCommand::PauseNow),
                                TRAY_CMD_TOGGLE_AUTO => send_cmd(
                                    app,
                                    UiCommand::SetAutoPause {
                                        enabled: !app.snapshot.auto_pause_enabled,
                                    },
                                ),
                                TRAY_CMD_OPEN_LEISHEN => send_cmd(app, UiCommand::OpenLeishen),
                                TRAY_CMD_QUIT_ALL => {
                                    send_cmd(app, UiCommand::QuitAll);
                                    PostQuitMessage(0);
                                }
                                _ => {}
                            }
                        }
                    }
                });
            }
            return LRESULT(0);
        }
        0x0215 | 0x001F => { // WM_CAPTURECHANGED / WM_CANCELMODE
            APP.with(|cell|if let Ok(mut a)=cell.try_borrow_mut(){if let Some(app)=a.as_mut(){app.overlay.dragging=false;}});
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let (x, y) = signed_lo_hi(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if wparam.0 & 1 == 0 { app.overlay.dragging=false; }
                        app.overlay.on_mouse_move(x, y, &app.snapshot);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.overlay.on_mouse_leave();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let (x, y) = signed_lo_hi(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if let Some(action) = app.overlay.on_left_click(x, y, &app.snapshot) {
                            match action {
                                OverlayAction::Command(c) => send_cmd(app, c),
                                OverlayAction::OpenSettings => {
                                    app.settings.show();
                                    send_cmd(app, UiCommand::QueryHistory { limit: 120 });
                                }
        OverlayAction::AskExit => {
            app.settings.modal=Some(settings::ConfirmModalKind::QuitAll);
            app.settings.show();
        }
        OverlayAction::HideToTray => {
                                    app.overlay.visible = false;
                                    app.overlay.sync_window_metrics(&app.snapshot, false);
                                }
                                OverlayAction::SavePosition(px, py) => {
                                    let mut cfg = app.snapshot.config.clone();
                                    cfg.overlay.pos_x = Some(px);
                                    cfg.overlay.pos_y = Some(py);
                                    send_cmd(app, UiCommand::UpdateConfig { config: cfg });
                                }
                                OverlayAction::ToggleCollapsed(next) => {
                                    let mut cfg = app.snapshot.config.clone();
                                    cfg.overlay.collapsed = next;
                                    app.snapshot.config.overlay.collapsed = next;
                                    app.overlay.sync_window_metrics(&app.snapshot, false);
                                    app.overlay.invalidate();
                                    send_cmd(app, UiCommand::UpdateConfig { config: cfg });
                                }
                            }
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if let Some((px, py)) =
                            app.overlay.end_drag(app.snapshot.config.overlay.edge_snap)
                        {
                            let mut cfg = app.snapshot.config.clone();
                            cfg.overlay.pos_x = Some(px);
                            cfg.overlay.pos_y = Some(py);
                            app.snapshot.config.overlay.pos_x = Some(px);
                            app.snapshot.config.overlay.pos_y = Some(py);
                            send_cmd(app, UiCommand::UpdateConfig { config: cfg });
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        let next = !app.snapshot.config.overlay.collapsed;
                        app.snapshot.config.overlay.collapsed = next;
                        app.overlay.hover_expanded = false;
                        app.overlay.sync_window_metrics(&app.snapshot, false);
                        app.overlay.invalidate();
                        let mut cfg = app.snapshot.config.clone();
                        cfg.overlay.collapsed = next;
                        send_cmd(app, UiCommand::UpdateConfig { config: cfg });
                    }
                }
            });
            return LRESULT(0);
        }
        WM_DPICHANGED | WM_SIZE => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if msg == WM_SIZE {
                            let w = (lparam.0 & 0xFFFF) as u32;
                            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                            app.overlay.d2d.resize(w, h);
                        } else {
                            app.overlay.sync_window_metrics(&app.snapshot, false);
                        }
                        app.overlay.invalidate();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.overlay.paint(&app.snapshot);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_CLOSE => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.overlay.visible = false;
                        app.overlay.sync_window_metrics(&app.snapshot, false);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            let hit_code = (lparam.0 & 0xFFFF) as u32;
            if hit_code == 1 {
                let mut is_btn = false;
                APP.with(|cell| {
                    if let Ok(guard) = cell.try_borrow() {
                        if let Some(app) = guard.as_ref() {
                            is_btn = app.settings.hovered.is_some();
                        }
                    }
                });
                let cur_id = if is_btn { IDC_HAND } else { IDC_ARROW };
                if let Ok(cur) = LoadCursorW(None, cur_id) {
                    SetCursor(cur);
                }
                return LRESULT(1);
            }
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, COLORREF(0x00FC_F7_F4)); // #F4F7FC
            SetBkColor(hdc, COLORREF(0x002E_1D_14)); // #141D2E
            let mut br = LRESULT(0);
            APP.with(|cell| {
                if let Ok(guard) = cell.try_borrow() {
                    if let Some(app) = guard.as_ref() {
                        br = LRESULT(app.settings.search_brush.0 as isize);
                    }
                }
            });
            if br.0 != 0 {
                return br;
            }
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == SEARCH_EDIT_ID && code == EN_CHANGE {
                APP.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(app) = guard.as_mut() {
                            let q = app.settings.read_search_query();
                            let g = app.snapshot.active_games.first();
                            send_cmd(
                                app,
                                UiCommand::ListRunningProcesses {
                                    game_name: g.map(|x| x.game_name.clone()).unwrap_or_default(),
                                    bound_exe: g.and_then(|x| x.bound_exe.clone()).unwrap_or_default(),
                                    query: q,
                                },
                            );
                        }
                    }
                });
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.settings.on_scroll(delta);
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let (x, y) = signed_lo_hi(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if let Some(cmd) = app.settings.on_mouse_move(x, y, &app.snapshot) {
                            if let UiCommand::UpdateConfig { ref config } = cmd {
                                app.snapshot.config = config.clone();
                                app.overlay.sync_window_metrics(&app.snapshot, false);
                                app.settings.invalidate();
                            }
                            send_cmd(app, cmd);
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let (x, y) = signed_lo_hi(lparam);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if let Some(action) = app.settings.on_left_click(x, y, &app.snapshot) {
                            match action {
                                SettingsAction::HideWindow => app.settings.hide(),
                                SettingsAction::ResetOverlayPosition => {
                                    let mut cfg = app.snapshot.config.clone();
                                    cfg.overlay.pos_x = None;
                                    cfg.overlay.pos_y = None;
                                    app.snapshot.config = cfg.clone();
                                    app.overlay.sync_window_metrics(&app.snapshot, true);
                                    send_cmd(app, UiCommand::UpdateConfig { config: cfg });
                                    app.settings.toast_banner =
                                        Some((true, "已将悬浮窗重置回屏幕右上角默认位置".into()));
                                    app.settings.invalidate();
                                }
                                SettingsAction::Command(cmd) => {
                                    if let UiCommand::UpdateConfig { ref config } = cmd {
                                        app.snapshot.config = config.clone();
                                        app.overlay.sync_window_metrics(&app.snapshot, false);
                                        app.settings.invalidate();
                                    } else if let UiCommand::SetAutoPause { enabled } = cmd {
                                        app.snapshot.auto_pause_enabled = enabled;
                                        app.snapshot.config.rules.master_enabled = enabled;
                                        app.overlay.invalidate();
                                        app.settings.invalidate();
                                    }
                                    let quit = matches!(cmd, UiCommand::QuitAll);
                                    send_cmd(app, cmd);
                                    if quit {
                                        PostQuitMessage(0);
                                    }
                                }
                            }
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.settings.on_mouse_up();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_SIZE | WM_DPICHANGED => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        if msg == WM_SIZE {
                            let w = (lparam.0 & 0xFFFF) as u32;
                            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                            app.settings.d2d.resize(w, h);
                        } else {
                            app.settings.center_and_size();
                        }
                        app.settings.invalidate();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.settings.paint(&app.snapshot);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_CLOSE => {
            APP.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(app) = guard.as_mut() {
                        app.settings.hide();
                    }
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
