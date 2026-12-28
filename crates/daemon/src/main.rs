#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod billing;
mod engine;
mod log_watcher;
mod process;
mod shutdown;
mod storage;

use crate::billing::{BillingVerifier, LeigodWinHttpProvider, PauseVerificationResult};
use crate::engine::{MonitorEngine, PauseTriggerRequest};
use crate::log_watcher::{spawn_dir_watcher, LogFeed};
use crate::process::{
    is_leishen_launcher_running, is_pid_alive, leishen_client_pids, list_running_processes,
    open_or_focus_leishen, snapshot_process_names_and_pids, watch_pid_exit,
};
use crate::shutdown::{HiddenEventHost, WindowWakeSignal};
use crate::storage::Store;
use chrono::Local;
use leishen_shared::ipc::{
    accept_pipe_client, connect_pipe_client, create_secure_pipe_instance, pipe_name, PipeStream,
};
use leishen_shared::paths::{
    auto_locate_leishen, data_dir, is_autostart_enabled, is_valid_leishen_dir, set_autostart,
};
use leishen_shared::protocol::{DaemonEvent, StateSnapshot, UiCommand};
use leishen_shared::v32_migration::{
    detect_v32_conflicts, execute_confirmed_v32_migration, rollback_v32_migration,
};
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;

#[allow(dead_code)]
enum DaemonMsg {
    LogDirChanged,
    WindowWake(WindowWakeSignal),
    WatchedPidExited(u32),
    UiCommand {
        client_id: u64,
        cmd: UiCommand,
    },
    UiConnected(u64),
    UiDisconnected(u64),
    VerificationDone {
        req: PauseTriggerRequest,
        res: PauseVerificationResult,
    },
    ReadOnlyCheckDone {
        rev: u64,
        res: PauseVerificationResult,
    },
}

struct ConnectedClient {
    id: u64,
    out_tx: Sender<DaemonEvent>,
}

struct ClientLifecycle {
    seen_running: bool,
    missing_since: Option<Instant>,
    ui_spawned_for_session: bool,
    last_ui_spawn_attempt: Option<Instant>,
}

impl ClientLifecycle {
    fn new() -> Self {
        Self {
            seen_running: false,
            missing_since: None,
            ui_spawned_for_session: false,
            last_ui_spawn_attempt: None,
        }
    }

    /// Returns true once Leishen has cleanly exited past the grace window (2.5s, or 30s if launcher is updating).
    fn check_exited(&mut self, now: Instant, running: bool, launcher_running: bool) -> bool {
        if running {
            self.seen_running = true;
            self.missing_since = None;
            return false;
        }
        if !self.seen_running {
            return false;
        }
        let since = *self.missing_since.get_or_insert(now);
        let grace = if launcher_running { 30.0 } else { 2.5 };
        now.duration_since(since).as_secs_f64() >= grace
    }
}

fn spawn_ui_process(extra_args: &[&str]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let ui_exe = dir.join("leishen-ui.exe");
    if !ui_exe.is_file() {
        return false;
    }
    Command::new(ui_exe).args(extra_args).spawn().is_ok()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Graceful IPC shutdown helper used by installer/uninstaller (never kills other users' sessions!)
    if args.iter().any(|a| a == "--stop-running") {
        let name = pipe_name();
        if let Ok(mut pipe) = connect_pipe_client(&name, 1200) {
            let _ = pipe.write_json_line(&UiCommand::QuitAll);
            drop(pipe);
            // Wait up to 2.2s for daemon to release its mutex and exit cleanly
            let mutex_name: Vec<u16> = "Local\\LeishenHelperV4_Daemon_Mutex\0".encode_utf16().collect();
            for _ in 0..22 {
                thread::sleep(Duration::from_millis(100));
                if let Ok(h) = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) } {
                    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
                    unsafe {
                        let _ = CloseHandle(h);
                    }
                    if !existed {
                        break;
                    }
                }
            }
        }
        return;
    }

    let autostart_mode = args.iter().any(|a| a == "--autostart");
    let show_ui_flag = args.iter().any(|a| a == "--show-ui");
    let open_settings_flag = args.iter().any(|a| a == "--settings");

    // 1. Single-instance Mutex for daemon
    let mutex_name: Vec<u16> = "Local\\LeishenHelperV4_Daemon_Mutex\0".encode_utf16().collect();
    let mutex_handle = unsafe { CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) };
    let Ok(mutex) = mutex_handle else {
        return;
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(mutex);
        }
        // If user launched daemon manually while already running, open UI directly
        if !autostart_mode {
            if open_settings_flag {
                let _ = spawn_ui_process(&["--settings"]);
            } else {
                let _ = spawn_ui_process(&[]);
            }
        }
        return;
    }

    run_daemon(autostart_mode, show_ui_flag, open_settings_flag);

    unsafe {
        let _ = CloseHandle(mutex);
    }
}

fn run_daemon(autostart_mode: bool, show_ui_flag: bool, open_settings_flag: bool) {
    let store = match Store::open_default() {
        Ok(s) => s,
        Err(_) => return,
    };

    let mut cfg = store.load_or_migrate_config();
    cfg.autostart_enabled = is_autostart_enabled();
    store.prune_old_records(cfg.history_retention_days);

    let last_shutdown = store.get_kv("last_shutdown_result");
    let bindings = store.load_bindings_map();
    let mut engine = MonitorEngine::new(cfg, bindings, last_shutdown);

    // Auto-discover Leishen installation directory
    let mut leishen_dir = auto_locate_leishen(engine.config.leishen_path_override.as_deref());
    engine.leishen_path = leishen_dir.as_ref().map(|p| p.to_string_lossy().to_string());
    engine.v32_conflict = detect_v32_conflicts(leishen_dir.as_deref());

    let mut log_feed = leishen_dir.as_deref().map(LogFeed::new);

    let provider = Arc::new(LeigodWinHttpProvider::new());
    let verifier = Arc::new(BillingVerifier::new(provider));

    let stop_flag = Arc::new(AtomicBool::new(false));
    let (msg_tx, msg_rx): (Sender<DaemonMsg>, Receiver<DaemonMsg>) = mpsc::channel();

    // Shared snapshot of shutdown token for zero-block WM_ENDSESSION handler
    let shutdown_token_slot = Arc::new(Mutex::new((
        true,
        leishen_shared::security::SecretToken::default(),
    )));

    // 2. Start kernel-event directory watcher for Leishen logs
    let mut dir_watcher_stop = Arc::new(AtomicBool::new(false));
    if let Some(ref feed) = log_feed {
        let tx = msg_tx.clone();
        let (w_tx, w_rx) = mpsc::channel();
        spawn_dir_watcher(feed.folder().to_path_buf(), dir_watcher_stop.clone(), w_tx);
        thread::spawn(move || {
            while w_rx.recv().is_ok() {
                if tx.send(DaemonMsg::LogDirChanged).is_err() {
                    break;
                }
            }
        });
    }

    // 3. Start Win32 hidden event window (WM_ENDSESSION + SetWinEventHook for Leishen/game launch)
    let (win_tx, win_rx) = mpsc::channel();
    {
        let tx = msg_tx.clone();
        thread::spawn(move || {
            while let Ok(sig) = win_rx.recv() {
                if tx.send(DaemonMsg::WindowWake(sig)).is_err() {
                    break;
                }
            }
        });
    }

    let shutdown_verifier = verifier.clone();
    let shutdown_slot_cb = shutdown_token_slot.clone();
    let event_host = HiddenEventHost::start(win_tx, move || {
        let (enabled, token) = {
            let g = shutdown_slot_cb.lock().unwrap_or_else(|e| e.into_inner());
            (g.0, g.1.clone())
        };
        if !enabled || token.is_empty() {
            return;
        }
        let stamp = Local::now().format("%m-%d %H:%M").to_string();
        let pre_msg = format!("{}  关机触发，正在 3.2 秒预算内提交暂停...", stamp);
        persist_shutdown_result(&pre_msg);
        // Strictly capped at 3.2s global deadline (never blocks Windows shutdown!)
        let outcome = shutdown_verifier.pause_fast_for_shutdown(&token);
        let final_msg = outcome.format_record(&stamp);
        persist_shutdown_result(&final_msg);
    });

    // 4. Start secure Named Pipe IPC server
    let clients: Arc<Mutex<Vec<ConnectedClient>>> = Arc::new(Mutex::new(Vec::new()));
    start_ipc_server(stop_flag.clone(), clients.clone(), msg_tx.clone());

    // Initial state hydration
    let initial_pids = leishen_client_pids();
    let mut watched_pids: HashSet<u32> = HashSet::new();
    for &pid in &initial_pids {
        watch_pid_once(pid, &mut watched_pids, msg_tx.clone());
    }
    engine.sync_client_pids(initial_pids.clone(), Some(&store));
    if let Some(ref mut feed) = log_feed {
        engine.replay_mode = true;
        if let Ok(events) = feed.read_new_events(&initial_pids, &engine.tracked_leigod_pids()) {
            for ev in events {
                engine.apply_log_event(ev, Some(&store));
            }
        }
        engine.end_replay();
    }

    let mut lifecycle = ClientLifecycle::new();
    if !initial_pids.is_empty() {
        lifecycle.seen_running = true;
    }

    // Launch UI immediately if Leishen is running OR user started manually (never when autostart & Leishen closed!)
    if open_settings_flag {
        let _ = spawn_ui_process(&["--settings"]);
    } else if !initial_pids.is_empty() || show_ui_flag || !autostart_mode {
        if spawn_ui_process(&[]) {
            lifecycle.ui_spawned_for_session = !initial_pids.is_empty();
            lifecycle.last_ui_spawn_attempt = Some(Instant::now());
        }
    }

    let mut last_safety_scan = Instant::now();
    let mut last_proc_scan = Instant::now() - Duration::from_secs(10);
    let mut last_broadcast = Instant::now() - Duration::from_secs(5);
    let mut last_broadcast_sig = String::new();

    // 5. Event-driven main loop (zero busy-wait!)
    while !stop_flag.load(Ordering::Relaxed) {
        let now = Instant::now();
        // Adaptive sleep timeout:
        // - Countdown active -> 250ms for crisp UI countdown sync
        // - Active paid game without matched PID (waiting for start) -> 2000ms
        // - Active paid game with matched PID (being waited on by OS handle!) -> 5000ms
        // - Leishen offline (pure standby) -> 8000ms (instant wake on SetWinEventHook / ReadDirectoryChangesW!)
        let wait_timeout = if engine.countdown.is_some() || engine.is_verifying {
            Duration::from_millis(250)
        } else if engine
            .live_games
            .values()
            .any(|g| !g.is_free && !g.is_starting && g.matched_pid.is_none())
        {
            Duration::from_millis(2000)
        } else if !engine.leishen_pids.is_empty() {
            Duration::from_millis(4000)
        } else {
            Duration::from_millis(8000)
        };

        let mut need_process_check = false;
        let mut need_log_read = false;
        let mut need_leishen_check = false;
        let mut force_broadcast = false;

        match msg_rx.recv_timeout(wait_timeout) {
            Ok(first_msg) => {
                let mut batch = vec![first_msg];
                while let Ok(more) = msg_rx.try_recv() {
                    batch.push(more);
                }
                for m in batch {
                    match m {
                        DaemonMsg::LogDirChanged => {
                            need_log_read = true;
                            need_leishen_check = true;
                        }
                        DaemonMsg::WindowWake(sig) => match sig {
                            WindowWakeSignal::LeishenWindowDetected(pid) => {
                                watch_pid_once(pid, &mut watched_pids, msg_tx.clone());
                                need_leishen_check = true;
                                need_log_read = true;
                            }
                            WindowWakeSignal::ForegroundWindowChanged { pid: _, exe_stem: _ } => {
                                if !engine.live_games.is_empty() {
                                    // Trigger an on-demand match check without spawning wait threads for non-game windows!
                                    need_process_check = true;
                                }
                            }
                            WindowWakeSignal::SystemShutdownCommit => {
                                stop_flag.store(true, Ordering::SeqCst);
                            }
                        },
                        DaemonMsg::WatchedPidExited(pid) => {
                            watched_pids.remove(&pid);
                            if engine.leishen_pids.contains(&pid) {
                                need_leishen_check = true;
                            }
                            if engine.live_games.values().any(|g| g.matched_pid == Some(pid)) {
                                need_process_check = true;
                            }
                        }
                        DaemonMsg::UiConnected(cid) => {
                            let snap = engine.snapshot(Instant::now(), Some(&store));
                            send_to_client(&clients, cid, DaemonEvent::Snapshot { data: Box::new(snap) });
                        }
                        DaemonMsg::UiDisconnected(_) => {}
                        DaemonMsg::VerificationDone { req, res } => {
                            engine.on_verification_finished(&req, res, Instant::now(), Some(&store));
                            force_broadcast = true;
                        }
                        DaemonMsg::ReadOnlyCheckDone { rev, res } => {
                            engine.is_verifying = false;
                            if rev == engine.revision {
                                let local = engine.local_accel_state();
                                engine.verification = res.to_view(local);
                                force_broadcast = true;
                            }
                        }
                        DaemonMsg::UiCommand { client_id, cmd } => {
                            handle_ui_command(
                                client_id,
                                cmd,
                                &mut engine,
                                &store,
                                &clients,
                                &verifier,
                                &msg_tx,
                                &stop_flag,
                                &mut leishen_dir,
                                &mut log_feed,
                                &mut dir_watcher_stop,
                            );
                            force_broadcast = true;
                            need_process_check = !engine.live_games.is_empty();
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !engine.live_games.is_empty() {
                    need_process_check = true;
                }
                if now.duration_since(last_safety_scan) >= Duration::from_secs(8) {
                    need_leishen_check = true;
                    last_safety_scan = now;
                }
                if !engine.leishen_pids.is_empty() {
                    need_log_read = true;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if stop_flag.load(Ordering::Relaxed) {
            break;
        }

        // 1) Check Leishen client presence
        if need_leishen_check || lifecycle.missing_since.is_some() {
            let pids = leishen_client_pids();
            for &pid in &pids {
                watch_pid_once(pid, &mut watched_pids, msg_tx.clone());
            }
            let was_empty = engine.leishen_pids.is_empty();
            engine.sync_client_pids(pids.clone(), Some(&store));

            // Auto-discover Leishen path if it wasn't found previously
            if !pids.is_empty() && leishen_dir.is_none() {
                if let Some(found) = auto_locate_leishen(engine.config.leishen_path_override.as_deref()) {
                    engine.leishen_path = Some(found.to_string_lossy().to_string());
                    let feed = LogFeed::new(&found);
                    let folder = feed.folder().to_path_buf();
                    leishen_dir = Some(found);
                    log_feed = Some(feed);
                    restart_dir_watcher(folder, &mut dir_watcher_stop, msg_tx.clone());
                }
            }

            // Leishen just launched -> auto-spawn overlay UI if not already connected!
            if !pids.is_empty() && (was_empty || !lifecycle.ui_spawned_for_session) {
                lifecycle.seen_running = true;
                lifecycle.missing_since = None;
                let has_ui = !clients.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                let cool_ok = lifecycle
                    .last_ui_spawn_attempt
                    .map_or(true, |t| Instant::now().duration_since(t) > Duration::from_secs(4));
                if !has_ui && cool_ok {
                    if spawn_ui_process(&[]) {
                        lifecycle.ui_spawned_for_session = true;
                        lifecycle.last_ui_spawn_attempt = Some(Instant::now());
                    }
                } else if has_ui {
                    lifecycle.ui_spawned_for_session = true;
                }
                need_log_read = true;
                force_broadcast = true;
            }

            // Check if Leishen completely exited
            let running = !pids.is_empty();
            let launcher = !running && is_leishen_launcher_running();
            if lifecycle.check_exited(Instant::now(), running, launcher) {
                if let Some(req) = engine.trigger_client_exit_pause(Instant::now()) {
                    spawn_pause_verification(req, &mut engine, verifier.clone(), msg_tx.clone());
                    force_broadcast = true;
                } else if !engine.is_verifying {
                    // Close UI cleanly to release memory when Leishen has fully exited
                    broadcast_event(
                        &clients,
                        DaemonEvent::ShutdownUi {
                            reason: "雷神加速器已完全退出，自动释放悬浮窗资源".to_string(),
                        },
                    );
                    lifecycle.seen_running = false;
                    lifecycle.missing_since = None;
                    lifecycle.ui_spawned_for_session = false;
                }
            }
        }

        // 2) Incremental log read
        if need_log_read {
            if let Some(ref mut feed) = log_feed {
                let tracked = engine.tracked_leigod_pids();
                if let Ok(events) = feed.read_new_events(&engine.leishen_pids, &tracked) {
                    if !events.is_empty() {
                        for ev in events {
                            engine.apply_log_event(ev, Some(&store));
                        }
                        need_process_check = !engine.live_games.is_empty();
                        force_broadcast = true;
                    }
                }
            }
        }

        // 3) Evaluate game processes (O(1) PID handle check first, full snapshot ONLY when needed!)
        let now_eval = Instant::now();
        let all_paid_have_alive_pid = !engine.live_games.is_empty()
            && engine
                .live_games
                .values()
                .filter(|g| !g.is_free && !g.is_starting)
                .all(|g| g.matched_pid.map_or(false, is_pid_alive));

        let trigger_req = if engine.live_games.is_empty() {
            engine.evaluate_step(now_eval, None, None)
        } else if all_paid_have_alive_pid && !need_process_check {
            None
        } else if need_process_check || now_eval.duration_since(last_proc_scan) >= Duration::from_secs(2) {
            last_proc_scan = now_eval;
            let (names, pid_map) = snapshot_process_names_and_pids();
            let req = engine.evaluate_step(now_eval, Some(&names), Some(&pid_map));
            // Attach zero-CPU kernel exit wait to every newly matched game PID!
            for g in engine.live_games.values() {
                if let Some(gpid) = g.matched_pid {
                    watch_pid_once(gpid, &mut watched_pids, msg_tx.clone());
                }
            }
            req
        } else {
            // Even without rescanning processes, check if an existing countdown expired
            if let Some(cd) = &engine.countdown {
                if now_eval >= cd.due && !engine.is_verifying {
                    let (names, pid_map) = snapshot_process_names_and_pids();
                    engine.evaluate_step(now_eval, Some(&names), Some(&pid_map))
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(req) = trigger_req {
            spawn_pause_verification(req, &mut engine, verifier.clone(), msg_tx.clone());
            force_broadcast = true;
        }

        // 4) Keep shutdown hook token slot updated
        {
            let mut slot = shutdown_token_slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.0 = engine.config.rules.master_enabled && engine.config.rules.pause_on_shutdown;
            slot.1 = engine.power_token.clone();
        }

        // 5) Flush pending notifications to connected UI clients
        if !engine.pending_notifications.is_empty() {
            let notes: Vec<_> = engine.pending_notifications.drain(..).collect();
            for n in notes {
                broadcast_event(&clients, DaemonEvent::Notification { data: n });
            }
        }

        // 6) Broadcast state snapshot to connected UI clients when changed or during countdown
        let has_clients = !clients.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        if has_clients
            && (force_broadcast
                || (engine.countdown.is_some()
                    && Instant::now().duration_since(last_broadcast) >= Duration::from_millis(240)))
        {
            let snap = engine.snapshot(Instant::now(), Some(&store));
            let sig = snapshot_signature(&snap);
            if force_broadcast || sig != last_broadcast_sig {
                last_broadcast_sig = sig;
                last_broadcast = Instant::now();
                broadcast_event(&clients, DaemonEvent::Snapshot { data: Box::new(snap) });
            }
        }
    }

    broadcast_event(
        &clients,
        DaemonEvent::ShutdownUi {
            reason: "后台监控服务已退出".to_string(),
        },
    );
    dir_watcher_stop.store(true, Ordering::SeqCst);
    event_host.stop();
}

fn snapshot_signature(s: &StateSnapshot) -> String {
    let cd = s
        .countdown
        .as_ref()
        .map(|c| format!("{:?}:{}", c.reason, c.remaining_seconds))
        .unwrap_or_default();
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        s.leishen_running,
        s.auto_pause_enabled,
        s.is_verifying,
        s.status_tag,
        s.status_headline,
        cd,
        s.active_games.len(),
        s.verification.balance_text,
        s.verification.server_paused_but_local_active
    )
}

fn watch_pid_once(pid: u32, watched: &mut HashSet<u32>, tx: Sender<DaemonMsg>) {
    if pid < 5 || !watched.insert(pid) {
        return;
    }
    watch_pid_exit(pid, move |dead_pid| {
        let _ = tx.send(DaemonMsg::WatchedPidExited(dead_pid));
    });
}

fn restart_dir_watcher(
    folder: PathBuf,
    old_stop: &mut Arc<AtomicBool>,
    msg_tx: Sender<DaemonMsg>,
) {
    old_stop.store(true, Ordering::SeqCst);
    let new_stop = Arc::new(AtomicBool::new(false));
    *old_stop = new_stop.clone();
    let (w_tx, w_rx) = mpsc::channel();
    spawn_dir_watcher(folder, new_stop, w_tx);
    thread::spawn(move || {
        while w_rx.recv().is_ok() {
            if msg_tx.send(DaemonMsg::LogDirChanged).is_err() {
                break;
            }
        }
    });
}

fn spawn_pause_verification(
    req: PauseTriggerRequest,
    engine: &mut MonitorEngine,
    verifier: Arc<BillingVerifier>,
    msg_tx: Sender<DaemonMsg>,
) {
    engine.is_verifying = true;
    let tok = req.token.clone();
    let _ = thread::Builder::new()
        .name("billing-verifier".into())
        .spawn(move || {
            let res = verifier.pause_and_verify(&tok, || true);
            let _ = msg_tx.send(DaemonMsg::VerificationDone { req, res });
        });
}

#[allow(clippy::too_many_arguments)]
fn handle_ui_command(
    client_id: u64,
    cmd: UiCommand,
    engine: &mut MonitorEngine,
    store: &Store,
    clients: &Arc<Mutex<Vec<ConnectedClient>>>,
    verifier: &Arc<BillingVerifier>,
    msg_tx: &Sender<DaemonMsg>,
    stop_flag: &Arc<AtomicBool>,
    leishen_dir: &mut Option<PathBuf>,
    log_feed: &mut Option<LogFeed>,
    dir_watcher_stop: &mut Arc<AtomicBool>,
) {
    match cmd {
        UiCommand::GetSnapshot => {
            let snap = engine.snapshot(Instant::now(), Some(store));
            send_to_client(clients, client_id, DaemonEvent::Snapshot { data: Box::new(snap) });
        }
        UiCommand::PauseNow => {
            if let Some(req) = engine.trigger_immediate_pause(Instant::now()) {
                spawn_pause_verification(req, engine, verifier.clone(), msg_tx.clone());
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: true,
                        message: "正在提交立即暂停并进行双次复核...".to_string(),
                    },
                );
            } else {
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: false,
                        message: "当前没有可暂停的活跃付费加速会话".to_string(),
                    },
                );
            }
        }
        UiCommand::VerifyNow => {
            let tok = if !engine.session_token.is_empty() {
                engine.session_token.clone()
            } else {
                engine.power_token.clone()
            };
            if tok.is_empty() || engine.is_verifying {
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: false,
                        message: "当前无可复核的会话令牌".to_string(),
                    },
                );
            } else {
                engine.is_verifying = true;
                let rev = engine.revision;
                let v = verifier.clone();
                let tx = msg_tx.clone();
                thread::spawn(move || {
                    let res = v.verify_status_only(&tok);
                    let _ = tx.send(DaemonMsg::ReadOnlyCheckDone { rev, res });
                });
            }
        }
        UiCommand::SkipRound => {
            engine.skip_round();
            send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok: true,
                    message: "已跳过本轮自动暂停，下次加速自动恢复".to_string(),
                },
            );
        }
        UiCommand::ExtendCountdown { seconds } => {
            engine.extend_countdown(seconds.clamp(30, 3600), Instant::now());
            send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok: true,
                    message: format!("倒计时已延长 {} 分钟", seconds / 60),
                },
            );
        }
        UiCommand::CancelCountdown => {
            engine.cancel_countdown();
        }
        UiCommand::SetAutoPause { enabled } => {
            engine.config.rules.master_enabled = enabled;
            let _ = store.save_config(&engine.config);
            if !enabled {
                engine.countdown = None;
                engine.revision = engine.revision.wrapping_add(1);
            } else if let Some(ref mut feed) = log_feed {
                // Re-read current session logs when re-enabling
                engine.reset_all(None);
                engine.replay_mode = true;
                feed.rewind();
                let pids = leishen_client_pids();
                engine.sync_client_pids(pids.clone(), None);
                if let Ok(events) = feed.read_new_events(&pids, &engine.tracked_leigod_pids()) {
                    for ev in events {
                        engine.apply_log_event(ev, None);
                    }
                }
                engine.end_replay();
            }
        }
        UiCommand::UpdateConfig { mut config } => {
            config.sanitize();
            if config.autostart_enabled != engine.config.autostart_enabled {
                if let Ok(exe) = std::env::current_exe() {
                    if let Err(e) = set_autostart(config.autostart_enabled, &exe) {
                        config.autostart_enabled = engine.config.autostart_enabled;
                        send_to_client(
                            clients,
                            client_id,
                            DaemonEvent::ActionAck { ok: false, message: e },
                        );
                    }
                }
            }
            if config.history_retention_days != engine.config.history_retention_days {
                store.prune_old_records(config.history_retention_days);
            }
            engine.config = config;
            let _ = store.save_config(&engine.config);
            engine.revision = engine.revision.wrapping_add(1);
        }
        UiCommand::BindGameProcess {
            game_id,
            game_name,
            exe_name,
        } => {
            let res = store.upsert_binding(game_id, &game_name, &exe_name);
            engine.bind_game(game_id, Some(exe_name.clone()));
            send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok: res.is_ok(),
                    message: if res.is_ok() {
                        format!("已永久记忆「{}」→ {}.exe", game_name, exe_name.trim_end_matches(".exe"))
                    } else {
                        "保存绑定失败".to_string()
                    },
                },
            );
        }
        UiCommand::ClearGameBinding { game_id } => {
            let _ = store.delete_binding(game_id);
            engine.bind_game(game_id, None);
            send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok: true,
                    message: "已清除手动进程绑定，恢复自动识别".to_string(),
                },
            );
        }
        UiCommand::ListRunningProcesses {
            game_name,
            bound_exe,
            query,
        } => {
            let clients_c = clients.clone();
            thread::spawn(move || {
                let items = list_running_processes(&game_name, &bound_exe, &query);
                send_to_client(&clients_c, client_id, DaemonEvent::ProcessList { items });
            });
        }
        UiCommand::QueryHistory { limit } => {
            let items = store.query_history(limit);
            send_to_client(clients, client_id, DaemonEvent::HistoryList { items });
        }
        UiCommand::ClearHistory => {
            let ok = store.clear_history().is_ok();
            send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok,
                    message: if ok {
                        "已清空全部历史记录与统计数据".to_string()
                    } else {
                        "清空历史记录失败".to_string()
                    },
                },
            );
            send_to_client(clients, client_id, DaemonEvent::HistoryList { items: vec![] });
        }
        UiCommand::ExportHistory { path, format } => {
            let p = PathBuf::from(&path);
            match store.export_history(&p, &format) {
                Ok(n) => send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ExportDone {
                        ok: true,
                        message: format!("成功导出 {} 条记录至 {}", n, path),
                    },
                ),
                Err(e) => send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ExportDone {
                        ok: false,
                        message: format!("导出失败: {}", e),
                    },
                ),
            }
        }
        UiCommand::RedetectLeishen => {
            if let Some(found) = auto_locate_leishen(None) {
                engine.leishen_path = Some(found.to_string_lossy().to_string());
                engine.config.leishen_path_override = engine.leishen_path.clone();
                let _ = store.save_config(&engine.config);
                let feed = LogFeed::new(&found);
                let folder = feed.folder().to_path_buf();
                *leishen_dir = Some(found);
                *log_feed = Some(feed);
                restart_dir_watcher(folder, dir_watcher_stop, msg_tx.clone());
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: true,
                        message: format!(
                            "已自动检测到雷神目录：{}",
                            engine.leishen_path.as_deref().unwrap_or("")
                        ),
                    },
                );
            } else {
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: false,
                        message: "未能自动检测到雷神安装目录，请手动指定".to_string(),
                    },
                );
            }
        }
        UiCommand::SetLeishenPath { path } => {
            let p = PathBuf::from(&path);
            let dir = if p.is_file() {
                p.parent().map(PathBuf::from).unwrap_or(p)
            } else {
                p
            };
            if is_valid_leishen_dir(&dir) {
                let s = dir.to_string_lossy().to_string();
                engine.leishen_path = Some(s.clone());
                engine.config.leishen_path_override = Some(s.clone());
                let _ = store.save_config(&engine.config);
                let feed = LogFeed::new(&dir);
                let folder = feed.folder().to_path_buf();
                *leishen_dir = Some(dir);
                *log_feed = Some(feed);
                restart_dir_watcher(folder, dir_watcher_stop, msg_tx.clone());
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: true,
                        message: format!("雷神目录已更新：{}", s),
                    },
                );
            } else {
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: false,
                        message: "所选目录无效（未包含 leigod.exe）".to_string(),
                    },
                );
            }
        }
        UiCommand::OpenLeishen => {
            if let Some(ref dir) = leishen_dir {
                match open_or_focus_leishen(dir) {
                    Ok(()) => send_to_client(
                        clients,
                        client_id,
                        DaemonEvent::ActionAck {
                            ok: true,
                            message: "已唤起雷神加速器".to_string(),
                        },
                    ),
                    Err(e) => send_to_client(
                        clients,
                        client_id,
                        DaemonEvent::ActionAck { ok: false, message: e },
                    ),
                }
            } else {
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: false,
                        message: "未配置有效的雷神安装目录".to_string(),
                    },
                );
            }
        }
        UiCommand::MigrateFromV32 { restore_shortcuts } => {
            let cur_bindings = store.list_bindings();
            match execute_confirmed_v32_migration(
                leishen_dir.as_deref(),
                &engine.config,
                &cur_bindings,
                restore_shortcuts,
            ) {
                Ok((_backup, v32_raw, restored_cnt)) => {
                    let mut migrated_games = 0usize;
                    if let Some(ref raw) = v32_raw {
                        migrated_games = raw.game_bindings.len();
                        store.apply_v32_settings_to_db(&mut engine.config, raw);
                        engine.bindings = store.load_bindings_map();
                        if let Some(ref pr) = raw.power_result {
                            engine.last_shutdown_result = Some(pr.clone());
                        }
                    }
                    engine.v32_conflict = detect_v32_conflicts(leishen_dir.as_deref());
                    engine.revision = engine.revision.wrapping_add(1);
                    send_to_client(
                        clients,
                        client_id,
                        DaemonEvent::ActionAck {
                            ok: true,
                            message: format!(
                                "迁移完成：恢复 {} 个官方快捷方式，迁移 {} 项游戏绑定（已生成备份支持随时回滚）",
                                restored_cnt, migrated_games
                            ),
                        },
                    );
                }
                Err(e) => send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: false,
                        message: format!("迁移失败: {}", e),
                    },
                ),
            }
        }
        UiCommand::RollbackV32Migration => match rollback_v32_migration() {
            Ok(backup) => {
                if let Ok(restored_cfg) = store.restore_from_v32_backup(&backup) {
                    engine.config = restored_cfg;
                    engine.bindings = store.load_bindings_map();
                }
                engine.v32_conflict = detect_v32_conflicts(leishen_dir.as_deref());
                engine.revision = engine.revision.wrapping_add(1);
                send_to_client(
                    clients,
                    client_id,
                    DaemonEvent::ActionAck {
                        ok: true,
                        message: format!(
                            "已成功回滚至迁移前备份 ({})，快捷方式与配置已还原",
                            backup.created_at
                        ),
                    },
                );
            }
            Err(e) => send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok: false,
                    message: e,
                },
            ),
        },
        UiCommand::RescanV32Conflict => {
            engine.v32_conflict = detect_v32_conflicts(leishen_dir.as_deref());
            send_to_client(
                clients,
                client_id,
                DaemonEvent::ActionAck {
                    ok: true,
                    message: engine.v32_conflict.summary.clone(),
                },
            );
        }
        UiCommand::QuitAll => {
            stop_flag.store(true, Ordering::SeqCst);
        }
    }
}

fn persist_shutdown_result(msg: &str) {
    if let Ok(st) = Store::open_default() {
        st.set_kv("last_shutdown_result", msg);
    }
    let fallback = data_dir().join("last_shutdown.txt");
    let _ = std::fs::write(fallback, msg);
}

fn start_ipc_server(
    stop_flag: Arc<AtomicBool>,
    clients: Arc<Mutex<Vec<ConnectedClient>>>,
    msg_tx: Sender<DaemonMsg>,
) {
    let name = pipe_name();
    let _ = thread::Builder::new()
        .name("ipc-accept-loop".into())
        .spawn(move || {
            let mut next_id = 1u64;
            while !stop_flag.load(Ordering::Relaxed) {
                let Ok(pipe) = create_secure_pipe_instance(&name) else {
                    thread::sleep(Duration::from_millis(500));
                    continue;
                };
                if accept_pipe_client(&pipe).is_err() {
                    continue;
                }
                let client_id = next_id;
                next_id += 1;
                spawn_client_handler(client_id, pipe, clients.clone(), msg_tx.clone());
            }
        });
}

fn spawn_client_handler(
    client_id: u64,
    pipe: PipeStream,
    clients: Arc<Mutex<Vec<ConnectedClient>>>,
    msg_tx: Sender<DaemonMsg>,
) {
    let (out_tx, out_rx) = mpsc::channel::<DaemonEvent>();
    {
        let mut guard = clients.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(ConnectedClient {
            id: client_id,
            out_tx,
        });
    }
    let _ = msg_tx.send(DaemonMsg::UiConnected(client_id));

    let pipe_arc = Arc::new(Mutex::new(pipe));
    let raw_handle_addr = {
        let g = pipe_arc.lock().unwrap_or_else(|e| e.into_inner());
        g.try_clone_raw().0 as usize
    };

    // Writer thread (overlapped full-duplex — never deadlocks with reader!)
    let writer_clients = clients.clone();
    let _ = thread::Builder::new()
        .name(format!("ipc-writer-{}", client_id))
        .spawn(move || {
            use leishen_shared::ipc::overlapped_write_all;
            use windows::Win32::Foundation::HANDLE;
            let raw_handle = HANDLE(raw_handle_addr as *mut _);
            while let Ok(ev) = out_rx.recv() {
                let Ok(mut bytes) = serde_json::to_vec(&ev) else {
                    continue;
                };
                bytes.push(b'\n');
                if overlapped_write_all(raw_handle, &bytes).is_err() {
                    break;
                }
            }
            let mut g = writer_clients.lock().unwrap_or_else(|e| e.into_inner());
            g.retain(|c| c.id != client_id);
        });

    // Reader thread owns `pipe_arc` so closing happens once reader exits
    let reader_clients = clients;
    let _ = thread::Builder::new()
        .name(format!("ipc-reader-{}", client_id))
        .spawn(move || {
            let raw_handle = windows::Win32::Foundation::HANDLE(raw_handle_addr as *mut _);
            struct RawPipeReader(windows::Win32::Foundation::HANDLE);
            impl std::io::Read for RawPipeReader {
                fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                    leishen_shared::ipc::overlapped_read(self.0, buf)
                }
            }
            let mut reader = BufReader::new(RawPipeReader(raw_handle));
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Ok(cmd) = serde_json::from_str::<UiCommand>(trimmed) {
                            if msg_tx
                                .send(DaemonMsg::UiCommand { client_id, cmd })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            }
            {
                let mut g = reader_clients.lock().unwrap_or_else(|e| e.into_inner());
                g.retain(|c| c.id != client_id);
            }
            let _ = msg_tx.send(DaemonMsg::UiDisconnected(client_id));
            drop(pipe_arc);
        });
}

fn send_to_client(
    clients: &Arc<Mutex<Vec<ConnectedClient>>>,
    client_id: u64,
    event: DaemonEvent,
) {
    let g = clients.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.iter().find(|c| c.id == client_id) {
        let _ = c.out_tx.send(event);
    }
}

fn broadcast_event(clients: &Arc<Mutex<Vec<ConnectedClient>>>, event: DaemonEvent) {
    let g = clients.lock().unwrap_or_else(|e| e.into_inner());
    for c in g.iter() {
        let _ = c.out_tx.send(event.clone());
    }
}
