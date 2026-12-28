use crate::billing::PauseVerificationResult;
use crate::log_watcher::LogEvent;
use crate::storage::{compute_conservative_saved_seconds, NewHistoryInput, Store};
use chrono::Local;
use leishen_shared::config::AppConfig;
use leishen_shared::games::{detect_platform, find_game_cover, find_rule, match_game_process};
use leishen_shared::protocol::{
    ActiveGameView, BalanceTrend, CountdownReason, CountdownView, LocalAccelState,
    NotificationEvent, ServerBillingState, StateSnapshot, V32ConflictStatus, VerificationView,
};
use leishen_shared::security::SecretToken;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct TrackedGame {
    pub game_id: i64,
    pub game_name: String,
    pub leigod_pid: u32,
    pub is_free: bool,
    pub is_starting: bool,
    pub seen_running: bool,
    pub matched_process: Option<String>,
    pub matched_pid: Option<u32>,
    pub bound_exe: Option<String>,
    pub accel_started_ts: i64,
    pub game_started_ts: Option<i64>,
    pub game_exited_ts: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ActiveCountdown {
    pub reason: CountdownReason,
    pub due: Instant,
    pub total_seconds: u32,
    pub retry_attempt: u32,
}

#[derive(Debug, Clone)]
pub struct PauseTriggerRequest {
    pub revision: u64,
    pub token: SecretToken,
    pub reason: CountdownReason,
    pub trigger_label: String,
    pub game_id: i64,
    pub game_name: String,
    pub accel_start_ts: i64,
    pub game_start_ts: Option<i64>,
    pub game_exit_ts: Option<i64>,
    pub after_client_exit: bool,
}

pub struct MonitorEngine {
    pub config: AppConfig,
    pub leishen_path: Option<String>,
    pub leishen_pids: HashSet<u32>,
    pub live_games: BTreeMap<i64, TrackedGame>,
    pub bindings: HashMap<i64, String>,
    pub session_token: SecretToken,
    pub power_token: SecretToken,
    pub owner_pid: Option<u32>,
    pub armed: bool,
    pub blocked_reason: Option<String>,
    pub round_skipped: bool,
    pub manual_override: bool,
    pub last_game_id: i64,
    pub last_game_name: String,
    pub last_accel_start_ts: i64,
    pub last_game_start_ts: Option<i64>,
    pub last_game_exit_ts: Option<i64>,
    pub countdown: Option<ActiveCountdown>,
    pub revision: u64,
    pub is_verifying: bool,
    pub verification: VerificationView,
    pub last_shutdown_result: Option<String>,
    pub replay_mode: bool,
    pub sim_mode: bool,
    pub pending_notifications: Vec<NotificationEvent>,
    pub v32_conflict: V32ConflictStatus,
}

impl MonitorEngine {
    pub fn new(config: AppConfig, bindings: HashMap<i64, String>, last_shutdown: Option<String>) -> Self {
        Self {
            config,
            leishen_path: None,
            leishen_pids: HashSet::new(),
            live_games: BTreeMap::new(),
            bindings,
            session_token: SecretToken::default(),
            power_token: SecretToken::default(),
            owner_pid: None,
            armed: false,
            blocked_reason: None,
            round_skipped: false,
            manual_override: false,
            last_game_id: 0,
            last_game_name: String::new(),
            last_accel_start_ts: 0,
            last_game_start_ts: None,
            last_game_exit_ts: None,
            countdown: None,
            revision: 1,
            is_verifying: false,
            verification: VerificationView::default(),
            last_shutdown_result: last_shutdown,
            replay_mode: false,
            sim_mode: false,
            pending_notifications: Vec::new(),
            v32_conflict: V32ConflictStatus::default(),
        }
    }

    pub fn tracked_leigod_pids(&self) -> HashSet<u32> {
        let mut s: HashSet<u32> = self.live_games.values().map(|g| g.leigod_pid).collect();
        if let Some(op) = self.owner_pid {
            s.insert(op);
        }
        s
    }

    pub fn local_accel_state(&self) -> LocalAccelState {
        if self.leishen_pids.is_empty() {
            return LocalAccelState::ClientOffline;
        }
        if self.live_games.is_empty() {
            return if self.verification.server_state == ServerBillingState::PausedConfirmed {
                LocalAccelState::Stopped
            } else {
                LocalAccelState::Idle
            };
        }
        if self.live_games.values().any(|g| !g.is_free && !g.is_starting) {
            LocalAccelState::Accelerating
        } else if self.live_games.values().any(|g| g.is_starting) {
            LocalAccelState::Starting
        } else {
            LocalAccelState::FreeAccelerating
        }
    }

    fn push_note(&mut self, level: &str, title: &str, message: impl Into<String>) {
        if self.replay_mode {
            return;
        }
        self.pending_notifications.push(NotificationEvent {
            level: level.to_string(),
            title: title.to_string(),
            message: message.into(),
        });
    }

    pub fn cancel_arming(&mut self, clear_power: bool) {
        if clear_power {
            self.power_token.clear();
        }
        self.armed = false;
        self.countdown = None;
        self.session_token.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn reset_all(&mut self, store: Option<&Store>) {
        let now_ts = Local::now().timestamp();
        if let Some(st) = store {
            for g in self.live_games.values() {
                if !g.is_starting {
                    st.record_accel_session(g.game_id, &g.game_name, g.accel_started_ts, now_ts);
                }
            }
        }
        self.live_games.clear();
        self.blocked_reason = None;
        self.round_skipped = false;
        self.manual_override = false;
        self.cancel_arming(true);
    }

    pub fn apply_log_event(&mut self, ev: LogEvent, store: Option<&Store>) {
        let now_ts = Local::now().timestamp();
        match ev {
            LogEvent::LogTruncated => {
                self.reset_all(store);
            }
            LogEvent::LoginOrLogout { .. } => {
                self.reset_all(store);
                self.verification = VerificationView::default();
            }
            LogEvent::ManualTimeOp { is_pause, .. } => {
                self.manual_override = true;
                self.round_skipped = false;
                self.cancel_arming(true);
                if is_pause {
                    self.verification.summary = "检测到雷神手动暂停操作，本轮不再重复提交".to_string();
                } else {
                    self.verification.summary = "检测到雷神手动恢复时长操作".to_string();
                }
            }
            LogEvent::AllTasksDone { .. } => {
                if let Some(st) = store {
                    for g in self.live_games.values() {
                        if !g.is_starting {
                            st.record_accel_session(g.game_id, &g.game_name, g.accel_started_ts, now_ts);
                        }
                    }
                }
                self.live_games.clear();
                self.blocked_reason = None;
                self.revision = self.revision.wrapping_add(1);
                self.sync_verification_local_state();
            }
            LogEvent::ParseError { detail, .. } => {
                self.blocked_reason = Some(detail);
                self.cancel_arming(true);
            }
            LogEvent::AccelStatusChange {
                pid,
                status,
                game_id,
                game_name,
                is_free,
                token,
            } => {
                if status == "normal" {
                    if let Some(old) = self.live_games.get(&game_id) {
                        if old.leigod_pid == pid {
                            let removed = self.live_games.remove(&game_id).unwrap();
                            if !removed.is_starting {
                                self.last_game_id = removed.game_id;
                                self.last_game_name = removed.game_name.clone();
                                self.last_accel_start_ts = removed.accel_started_ts;
                                self.last_game_start_ts = removed.game_started_ts;
                                self.last_game_exit_ts = removed.game_exited_ts.or(Some(now_ts));
                                if let Some(st) = store {
                                    st.record_accel_session(
                                        removed.game_id,
                                        &removed.game_name,
                                        removed.accel_started_ts,
                                        now_ts,
                                    );
                                }
                            }
                            self.countdown = None;
                            self.revision = self.revision.wrapping_add(1);
                            self.sync_verification_local_state();
                        }
                    }
                    return;
                }

                if status != "before-start" && status != "running" {
                    self.blocked_reason = Some(format!("未知加速状态: {}", status));
                    self.cancel_arming(true);
                    return;
                }

                let is_starting = status != "running";
                let bound_exe = self.bindings.get(&game_id).cloned();
                let game = TrackedGame {
                    game_id,
                    game_name: game_name.clone(),
                    leigod_pid: pid,
                    is_free,
                    is_starting,
                    seen_running: false,
                    matched_process: None,
                    matched_pid: None,
                    bound_exe,
                    accel_started_ts: now_ts,
                    game_started_ts: None,
                    game_exited_ts: None,
                };
                self.live_games.insert(game_id, game);
                self.last_game_id = game_id;
                self.last_game_name = game_name.clone();
                self.last_accel_start_ts = now_ts;
                self.last_game_start_ts = None;
                self.last_game_exit_ts = None;
                self.countdown = None;
                self.round_skipped = false;
                self.manual_override = false;
                self.blocked_reason = None;
                self.revision = self.revision.wrapping_add(1);

                if !is_starting {
                    if !is_free && self.config.rules.master_enabled {
                        let tok = if self.sim_mode {
                            SecretToken::new("sim_token")
                        } else {
                            token.unwrap_or_default()
                        };
                        if tok.is_empty() || (self.armed && self.session_token != tok) {
                            self.blocked_reason =
                                Some("无法确认本轮登录会话，请在雷神中手动核对时长".to_string());
                            self.cancel_arming(true);
                            return;
                        }
                        self.owner_pid = Some(pid);
                        self.armed = true;
                        self.session_token = tok.clone();
                        self.power_token = tok;
                        // Reset stale confirmed state on new paid acceleration
                        if self.verification.server_state == ServerBillingState::PausedConfirmed {
                            self.verification.server_state = ServerBillingState::ActiveBilling;
                            self.verification.balance_trend = BalanceTrend::Unknown;
                            self.verification.server_paused_but_local_active = false;
                            self.verification.summary = "已开启新一轮付费加速监控".to_string();
                        }
                    }
                    if !self.replay_mode {
                        let msg = if is_free {
                            format!("{} · 免费加速项目，不单独触发自动暂停", game_name)
                        } else {
                            format!("{} · 已纳入自动暂停监控", game_name)
                        };
                        self.push_note("info", "识别加速项目", msg);
                    }
                }
                self.sync_verification_local_state();
            }
        }
    }

    pub fn end_replay(&mut self) {
        self.replay_mode = false;
        let has_paid_running = self
            .live_games
            .values()
            .any(|g| !g.is_starting && !g.is_free);
        if !has_paid_running {
            self.cancel_arming(false);
        }
    }

    pub fn sync_client_pids(&mut self, pids: HashSet<u32>, store: Option<&Store>) {
        self.leishen_pids = pids.clone();
        let now_ts = Local::now().timestamp();
        let dead_ids: Vec<i64> = self
            .live_games
            .values()
            .filter(|g| !pids.contains(&g.leigod_pid))
            .map(|g| g.game_id)
            .collect();
        for id in dead_ids {
            if let Some(removed) = self.live_games.remove(&id) {
                if !removed.is_starting {
                    self.last_game_id = removed.game_id;
                    self.last_game_name = removed.game_name.clone();
                    self.last_accel_start_ts = removed.accel_started_ts;
                    self.last_game_start_ts = removed.game_started_ts;
                    self.last_game_exit_ts = removed.game_exited_ts.or(Some(now_ts));
                    if let Some(st) = store {
                        st.record_accel_session(
                            removed.game_id,
                            &removed.game_name,
                            removed.accel_started_ts,
                            now_ts,
                        );
                    }
                }
                self.revision = self.revision.wrapping_add(1);
            }
        }
        self.sync_verification_local_state();
    }

    pub fn sync_verification_local_state(&mut self) {
        let local = self.local_accel_state();
        self.verification.local_state = local;
        let local_active = matches!(local, LocalAccelState::Accelerating | LocalAccelState::Starting);
        let mismatch = self.verification.server_state == ServerBillingState::PausedConfirmed && local_active;
        let was_mismatch = self.verification.server_paused_but_local_active;
        self.verification.server_paused_but_local_active = mismatch;
        if mismatch && !was_mismatch && self.config.notifications.notify_state_mismatch {
            self.verification.summary =
                "账号已停计，但本机雷神客户端仍在加速！请在雷神中断开加速".to_string();
            self.push_note(
                "warn",
                "状态差异提醒",
                "服务端账号已停止计费，但本机雷神客户端仍显示加速中，建议手动停止加速。",
            );
        } else if !mismatch
            && self.verification.server_state == ServerBillingState::PausedConfirmed
        {
            self.verification.summary = "服务端已确认停计，且本机加速已结束".to_string();
        }
    }

    /// Evaluates active games against currently running processes and determines whether a pause trigger is due.
    pub fn evaluate_step(
        &mut self,
        now: Instant,
        running_procs: Option<&HashSet<String>>,
        proc_pids: Option<&HashMap<String, u32>>,
    ) -> Option<PauseTriggerRequest> {
        let now_ts = Local::now().timestamp();
        let mut hold = false;
        let mut pending_start = false;
        let allow_steam_reg = !self.sim_mode;

        if let Some(procs) = running_procs {
            for g in self.live_games.values_mut() {
                if g.is_starting || g.is_free {
                    hold = true;
                    continue;
                }
                let hit = match_game_process(
                    &g.game_name,
                    g.bound_exe.as_deref(),
                    procs,
                    allow_steam_reg,
                );
                if let Some(proc_name) = hit {
                    if !g.seen_running {
                        g.game_started_ts = Some(now_ts);
                    }
                    g.seen_running = true;
                    g.game_exited_ts = None;
                    g.matched_pid = proc_pids
                        .and_then(|m| m.get(&proc_name.to_ascii_lowercase()).copied());
                    g.matched_process = Some(proc_name);
                    hold = true;
                } else {
                    if g.matched_process.is_some() {
                        g.game_exited_ts = Some(now_ts);
                        self.last_game_exit_ts = Some(now_ts);
                    }
                    g.matched_process = None;
                    g.matched_pid = None;
                    if !g.seen_running {
                        let identifiable =
                            g.bound_exe.is_some() || find_rule(&g.game_name).is_some();
                        if !self.config.rules.wait_for_start_enabled || !identifiable {
                            hold = true;
                        } else {
                            pending_start = true;
                        }
                    } else if !self.config.rules.exit_wait_enabled {
                        hold = true;
                    }
                }
            }
        } else if !self.live_games.is_empty() {
            hold = true;
        }

        // If a game re-entered during countdown, immediately cancel countdown
        if self.blocked_reason.is_some()
            || !self.config.rules.master_enabled
            || !self.armed
            || self.round_skipped
            || self.manual_override
            || hold
        {
            if let Some(cd) = &self.countdown {
                if cd.reason != CountdownReason::ClientExited
                    && cd.reason != CountdownReason::ManualImmediate
                {
                    self.countdown = None;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            if hold || !self.armed || !self.config.rules.master_enabled {
                return None;
            }
        }

        // Determine desired countdown reason when not held
        if self.countdown.is_none() {
            if pending_start {
                if !self.config.rules.wait_for_start_enabled {
                    return None;
                }
                let secs = self.config.rules.wait_for_start_minutes * 60;
                self.countdown = Some(ActiveCountdown {
                    reason: CountdownReason::WaitForGameStart,
                    due: now + Duration::from_secs(secs as u64),
                    total_seconds: secs,
                    retry_attempt: 0,
                });
                self.revision = self.revision.wrapping_add(1);
                if self.config.notifications.notify_countdown {
                    self.push_note(
                        "info",
                        "等待游戏启动",
                        format!(
                            "已开启加速但未检测到游戏运行，{} 分钟后将自动暂停时长。",
                            self.config.rules.wait_for_start_minutes
                        ),
                    );
                }
            } else {
                if !self.config.rules.exit_wait_enabled {
                    return None;
                }
                let secs = self.config.rules.exit_wait_minutes * 60;
                self.countdown = Some(ActiveCountdown {
                    reason: CountdownReason::GameExited,
                    due: now + Duration::from_secs(secs as u64),
                    total_seconds: secs,
                    retry_attempt: 0,
                });
                self.revision = self.revision.wrapping_add(1);
                if self.config.notifications.notify_countdown {
                    let prefix = if self.live_games.is_empty() {
                        "加速已结束"
                    } else {
                        "游戏已退出"
                    };
                    self.push_note(
                        "info",
                        "暂停倒计时已开始",
                        format!(
                            "{}，{} 分钟后将自动暂停时长。重新进入游戏可自动取消。",
                            prefix, self.config.rules.exit_wait_minutes
                        ),
                    );
                }
            }
        } else if let Some(cd) = &self.countdown {
            // Switch countdown type if transitioning between WaitForGameStart and GameExited
            let desired = if pending_start {
                CountdownReason::WaitForGameStart
            } else {
                CountdownReason::GameExited
            };
            if cd.reason == CountdownReason::WaitForGameStart
                && desired == CountdownReason::GameExited
            {
                let secs = self.config.rules.exit_wait_minutes * 60;
                self.countdown = Some(ActiveCountdown {
                    reason: CountdownReason::GameExited,
                    due: now + Duration::from_secs(secs as u64),
                    total_seconds: secs,
                    retry_attempt: 0,
                });
                self.revision = self.revision.wrapping_add(1);
            }
        }

        if self.is_verifying {
            return None;
        }

        if let Some(cd) = &self.countdown {
            if now >= cd.due {
                return self.build_trigger_request(cd.reason, cd.reason == CountdownReason::ClientExited);
            }
        }
        None
    }

    pub fn trigger_client_exit_pause(&mut self, now: Instant) -> Option<PauseTriggerRequest> {
        if !self.config.rules.master_enabled
            || !self.config.rules.pause_on_client_exit
            || !self.armed
            || self.round_skipped
            || self.session_token.is_empty()
            || self.is_verifying
        {
            return None;
        }
        self.countdown = Some(ActiveCountdown {
            reason: CountdownReason::ClientExited,
            due: now,
            total_seconds: 1,
            retry_attempt: 0,
        });
        self.revision = self.revision.wrapping_add(1);
        self.build_trigger_request(CountdownReason::ClientExited, true)
    }

    pub fn trigger_immediate_pause(&mut self, now: Instant) -> Option<PauseTriggerRequest> {
        let token = if !self.session_token.is_empty() {
            self.session_token.clone()
        } else if !self.power_token.is_empty() {
            self.power_token.clone()
        } else {
            return None;
        };
        if self.is_verifying {
            return None;
        }
        self.countdown = Some(ActiveCountdown {
            reason: CountdownReason::ManualImmediate,
            due: now,
            total_seconds: 1,
            retry_attempt: 0,
        });
        self.revision = self.revision.wrapping_add(1);
        let (gid, gname, astart, gstart, gexit) = self.primary_game_metadata();
        Some(PauseTriggerRequest {
            revision: self.revision,
            token,
            reason: CountdownReason::ManualImmediate,
            trigger_label: "用户手动立即暂停".to_string(),
            game_id: gid,
            game_name: gname,
            accel_start_ts: astart,
            game_start_ts: gstart,
            game_exit_ts: gexit,
            after_client_exit: false,
        })
    }

    pub fn skip_round(&mut self) {
        if self.is_verifying {
            return;
        }
        self.round_skipped = true;
        self.armed = false;
        self.countdown = None;
        self.session_token.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn extend_countdown(&mut self, extra_seconds: u32, now: Instant) {
        if let Some(cd) = &mut self.countdown {
            let base = if cd.due > now { cd.due } else { now };
            cd.due = base + Duration::from_secs(extra_seconds as u64);
            cd.total_seconds = cd.total_seconds.saturating_add(extra_seconds);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn cancel_countdown(&mut self) {
        if self.countdown.is_some() {
            self.countdown = None;
            self.round_skipped = true;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn on_verification_finished(
        &mut self,
        req: &PauseTriggerRequest,
        result: PauseVerificationResult,
        now: Instant,
        store: Option<&Store>,
    ) {
        self.is_verifying = false;
        if req.revision != self.revision {
            return;
        }
        let local_state = self.local_accel_state();
        let view = result.to_view(local_state);
        self.verification = view.clone();
        let now_ts = Local::now().timestamp();

        if result.confirmed {
            let (saved_secs, basis) = if req.reason == CountdownReason::ManualImmediate {
                (0, "手动立即暂停不计入自动节省基线".to_string())
            } else {
                compute_conservative_saved_seconds(
                    &req.trigger_label,
                    now_ts,
                    self.config.rules.savings_baseline_minutes,
                )
            };
            let active_secs = if req.accel_start_ts > 0 {
                (now_ts - req.accel_start_ts).max(0)
            } else {
                0
            };
            if let Some(st) = store {
                let _ = st.insert_history(&NewHistoryInput {
                    game_id: req.game_id,
                    game_name: req.game_name.clone(),
                    accel_start_ts: if req.accel_start_ts > 0 { req.accel_start_ts } else { now_ts },
                    game_start_ts: req.game_start_ts,
                    game_exit_ts: req.game_exit_ts,
                    pause_ts: Some(now_ts),
                    trigger_reason: req.trigger_label.clone(),
                    pause_success: true,
                    server_verified: true,
                    local_stopped: !view.server_paused_but_local_active,
                    error_reason: if view.server_paused_but_local_active {
                        Some("账号已停计，但本地客户端仍显示加速中".to_string())
                    } else {
                        None
                    },
                    active_accel_seconds: active_secs,
                    saved_seconds_est: saved_secs,
                    saved_basis: basis,
                });
            }

            self.cancel_arming(true);
            if view.server_paused_but_local_active {
                if self.config.notifications.notify_state_mismatch {
                    self.push_note(
                        "warn",
                        "账号已停计，但本机仍在加速",
                        format!("余额 {} 已确认停止扣费，但本机雷神仍显示加速，请手动停止。", view.balance_text),
                    );
                }
            } else if self.config.notifications.notify_pause_success {
                self.push_note(
                    "success",
                    "时长已确认暂停",
                    format!("{} · 剩余时长 {}", req.game_name, view.balance_text),
                );
            }
            return;
        }

        // Auth expiration must NOT silently retry or masquerade as success: immediately stop & alert!
        if result.auth_expired {
            if let Some(st) = store {
                let _ = st.insert_history(&NewHistoryInput {
                    game_id: req.game_id,
                    game_name: req.game_name.clone(),
                    accel_start_ts: if req.accel_start_ts > 0 { req.accel_start_ts } else { now_ts },
                    game_start_ts: req.game_start_ts,
                    game_exit_ts: req.game_exit_ts,
                    pause_ts: Some(now_ts),
                    trigger_reason: req.trigger_label.clone(),
                    pause_success: false,
                    server_verified: false,
                    local_stopped: !matches!(local_state, LocalAccelState::Accelerating),
                    error_reason: result.error_detail.clone(),
                    active_accel_seconds: 0,
                    saved_seconds_est: 0,
                    saved_basis: "登录凭证失效，未确认暂停".to_string(),
                });
            }
            self.blocked_reason = Some(
                result
                    .error_detail
                    .clone()
                    .unwrap_or_else(|| "雷神登录凭证已失效，请重新登录后手动核对时长".to_string()),
            );
            self.cancel_arming(true);
            if self.config.notifications.notify_pause_failure {
                self.push_note(
                    "error",
                    "登录凭证失效 — 请立即核对雷神时长",
                    result
                        .error_detail
                        .unwrap_or_else(|| "雷神会话令牌已过期，自动暂停无法继续。".to_string()),
                );
            }
            return;
        }

        // Verification failed -> automatic retry up to max_retry_attempts
        let max_retries = self.config.rules.max_retry_attempts;
        let next_attempt = self
            .countdown
            .as_ref()
            .map(|c| c.retry_attempt + 1)
            .unwrap_or(1);

        if next_attempt < max_retries && req.reason != CountdownReason::ManualImmediate {
            let backoff = if req.after_client_exit {
                3
            } else {
                self.config.rules.retry_interval_seconds
            };
            self.countdown = Some(ActiveCountdown {
                reason: CountdownReason::RetryPause,
                due: now + Duration::from_secs(backoff as u64),
                total_seconds: backoff,
                retry_attempt: next_attempt,
            });
            self.revision = self.revision.wrapping_add(1);
            if self.config.notifications.notify_pause_failure {
                self.push_note(
                    "warn",
                    "暂停复核未通过，准备重试",
                    format!(
                        "第 {}/{} 次复核未确认（{}），将在 {} 秒后自动重试。",
                        next_attempt,
                        max_retries,
                        result.error_detail.as_deref().unwrap_or("状态未同步"),
                        backoff
                    ),
                );
            }
        } else {
            // Exhausted retries -> record failure and alert user prominently
            if let Some(st) = store {
                let _ = st.insert_history(&NewHistoryInput {
                    game_id: req.game_id,
                    game_name: req.game_name.clone(),
                    accel_start_ts: if req.accel_start_ts > 0 { req.accel_start_ts } else { now_ts },
                    game_start_ts: req.game_start_ts,
                    game_exit_ts: req.game_exit_ts,
                    pause_ts: Some(now_ts),
                    trigger_reason: req.trigger_label.clone(),
                    pause_success: false,
                    server_verified: false,
                    local_stopped: !matches!(local_state, LocalAccelState::Accelerating),
                    error_reason: result.error_detail.clone(),
                    active_accel_seconds: 0,
                    saved_seconds_est: 0,
                    saved_basis: "暂停未确认，未计入节省时长".to_string(),
                });
            }
            self.countdown = None;
            self.armed = false;
            self.revision = self.revision.wrapping_add(1);
            if self.config.notifications.notify_pause_failure {
                self.push_note(
                    "error",
                    "暂停未确认 — 请立即检查雷神",
                    result
                        .error_detail
                        .unwrap_or_else(|| "多次重试后仍无法确认暂停，请打开雷神手动暂停！".to_string()),
                );
            }
        }
    }

    fn primary_game_metadata(&self) -> (i64, String, i64, Option<i64>, Option<i64>) {
        if let Some(g) = self.primary_game() {
            (
                g.game_id,
                g.game_name.clone(),
                g.accel_started_ts,
                g.game_started_ts,
                g.game_exited_ts,
            )
        } else {
            (
                self.last_game_id,
                if self.last_game_name.is_empty() {
                    "雷神加速会话".to_string()
                } else {
                    self.last_game_name.clone()
                },
                self.last_accel_start_ts,
                self.last_game_start_ts,
                self.last_game_exit_ts,
            )
        }
    }

    fn build_trigger_request(
        &self,
        reason: CountdownReason,
        after_client_exit: bool,
    ) -> Option<PauseTriggerRequest> {
        if self.session_token.is_empty() {
            return None;
        }
        let (gid, gname, astart, gstart, gexit) = self.primary_game_metadata();
        let label = match reason {
            CountdownReason::WaitForGameStart => {
                format!("未启动游戏超时 ({} 分钟)", self.config.rules.wait_for_start_minutes)
            }
            CountdownReason::GameExited => {
                format!("游戏退出超时 ({} 分钟)", self.config.rules.exit_wait_minutes)
            }
            CountdownReason::ClientExited => "雷神客户端完全退出立即暂停".to_string(),
            CountdownReason::RetryPause => "暂停失败自动重试".to_string(),
            CountdownReason::ManualImmediate => "用户手动立即暂停".to_string(),
        };
        Some(PauseTriggerRequest {
            revision: self.revision,
            token: self.session_token.clone(),
            reason,
            trigger_label: label,
            game_id: gid,
            game_name: gname,
            accel_start_ts: astart,
            game_start_ts: gstart,
            game_exit_ts: gexit,
            after_client_exit,
        })
    }

    pub fn primary_game(&self) -> Option<&TrackedGame> {
        self.live_games
            .values()
            .min_by_key(|g| (g.is_free, g.is_starting, g.game_id))
    }

    pub fn bind_game(&mut self, game_id: i64, exe_name: Option<String>) {
        if let Some(exe) = exe_name.filter(|s| !s.trim().is_empty()) {
            let clean = exe.trim().trim_end_matches(".exe").trim_end_matches(".EXE").to_string();
            self.bindings.insert(game_id, clean.clone());
            if let Some(g) = self.live_games.get_mut(&game_id) {
                g.bound_exe = Some(clean);
                g.seen_running = false;
                g.matched_process = None;
                g.matched_pid = None;
            }
        } else {
            self.bindings.remove(&game_id);
            if let Some(g) = self.live_games.get_mut(&game_id) {
                g.bound_exe = None;
                g.seen_running = false;
                g.matched_process = None;
                g.matched_pid = None;
            }
        }
        self.countdown = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn snapshot(&self, now: Instant, store: Option<&Store>) -> StateSnapshot {
        let primary = self.primary_game();
        let active_games: Vec<ActiveGameView> = self
            .live_games
            .values()
            .map(|g| ActiveGameView {
                game_id: g.game_id,
                game_name: g.game_name.clone(),
                platform: detect_platform(&g.game_name).to_string(),
                is_free: g.is_free,
                is_starting: g.is_starting,
                seen_running: g.seen_running,
                matched_process: g.matched_process.clone(),
                matched_pid: g.matched_pid,
                bound_exe: g.bound_exe.clone(),
                cover_path: find_game_cover(&g.game_name),
                has_builtin_rule: find_rule(&g.game_name).is_some(),
                accel_started_ts: g.accel_started_ts,
            })
            .collect();

        let countdown_view = self.countdown.as_ref().map(|c| {
            let rem = if c.due > now {
                (c.due - now).as_secs_f64().ceil() as u32
            } else {
                0
            };
            CountdownView {
                reason: c.reason,
                remaining_seconds: rem,
                total_seconds: c.total_seconds.max(1),
                retry_attempt: c.retry_attempt,
                max_retries: self.config.rules.max_retry_attempts,
            }
        });

        let (tag, headline, detail, accent) = self.compute_display_state(primary, countdown_view.as_ref());

        let stats = store
            .map(|s| s.compute_stats(self.config.rules.savings_baseline_minutes))
            .unwrap_or_default();
        let bindings = store.map(|s| s.list_bindings()).unwrap_or_default();

        StateSnapshot {
            version: env!("CARGO_PKG_VERSION").to_string(),
            daemon_pid: std::process::id(),
            leishen_running: !self.leishen_pids.is_empty(),
            leishen_path: self.leishen_path.clone(),
            leishen_pids: self.leishen_pids.iter().copied().collect(),
            auto_pause_enabled: self.config.rules.master_enabled,
            is_verifying: self.is_verifying,
            round_skipped: self.round_skipped,
            manual_override: self.manual_override,
            last_game_name: self.last_game_name.clone(),
            status_tag: tag,
            status_headline: headline,
            status_detail: detail,
            accent_kind: accent,
            active_games,
            countdown: countdown_view,
            verification: self.verification.clone(),
            last_shutdown_result: self.last_shutdown_result.clone(),
            config: self.config.clone(),
            stats,
            bindings,
            has_session_token: !self.session_token.is_empty() || !self.power_token.is_empty(),
            v32_conflict: self.v32_conflict.clone(),
        }
    }

    fn compute_display_state(
        &self,
        primary: Option<&TrackedGame>,
        cd: Option<&CountdownView>,
    ) -> (String, String, String, String) {
        if !self.config.rules.master_enabled {
            return (
                "自动暂停已关".into(),
                "监控已暂停".into(),
                "已关闭自动暂停开关，如需暂停请在雷神中手动操作".into(),
                "muted".into(),
            );
        }
        if self.is_verifying {
            return (
                "双次复核中".into(),
                "正在核对雷神时长".into(),
                "正在比对服务端暂停状态与两次剩余时长是否停止扣减".into(),
                "cyan".into(),
            );
        }
        if self.verification.server_paused_but_local_active {
            return (
                "状态差异告警".into(),
                "账号已停计 · 本机仍在加速".into(),
                format!(
                    "服务端余额 {} 已停止计费，但本机雷神仍显示加速，请手动停止",
                    self.verification.balance_text
                ),
                "amber".into(),
            );
        }
        if let Some(ref reason) = self.blocked_reason {
            return (
                "需要手动确认".into(),
                "请检查雷神时长".into(),
                reason.clone(),
                "danger".into(),
            );
        }
        if self.verification.server_state == ServerBillingState::CheckFailed && cd.is_none() {
            return (
                "暂停未确认".into(),
                "请立即检查雷神".into(),
                self.verification
                    .error_detail
                    .clone()
                    .unwrap_or_else(|| "多次重试未能确认暂停，请打开雷神核对".into()),
                "danger".into(),
            );
        }
        if let Some(c) = cd {
            let (tag, detail, accent) = match c.reason {
                CountdownReason::WaitForGameStart => (
                    "等待游戏启动",
                    "启动游戏即可自动取消暂停倒计时",
                    "volt",
                ),
                CountdownReason::GameExited => (
                    "退出暂停倒计时",
                    "重新进入游戏将自动取消暂停",
                    "volt",
                ),
                CountdownReason::ClientExited => (
                    "客户端退出暂停",
                    "雷神已退出，正在执行自动暂停",
                    "amber",
                ),
                CountdownReason::RetryPause => (
                    "自动重试倒计时",
                    "上次复核未通过，即将重新提交并核对",
                    "amber",
                ),
                CountdownReason::ManualImmediate => (
                    "立即暂停",
                    "正在提交暂停并复核余额",
                    "cyan",
                ),
            };
            let title = if !self.last_game_name.is_empty() {
                self.last_game_name.clone()
            } else {
                "雷神加速会话".to_string()
            };
            return (tag.into(), title, detail.into(), accent.into());
        }
        if self.round_skipped {
            return (
                "本轮已跳过".into(),
                primary
                    .map(|g| g.game_name.clone())
                    .unwrap_or_else(|| "已跳过本轮自动暂停".into()),
                "下一轮开启加速时将自动恢复监控".into(),
                "muted".into(),
            );
        }
        if self.manual_override {
            return (
                "已手动操作".into(),
                primary
                    .map(|g| g.game_name.clone())
                    .unwrap_or_else(|| "已收到雷神手动操作".into()),
                "本轮由雷神客户端手动控制，不重复提交暂停".into(),
                "cyan".into(),
            );
        }
        if self.verification.server_state == ServerBillingState::PausedConfirmed
            && primary.is_none()
        {
            return (
                "账号已停计".into(),
                "时长已安全暂停".into(),
                format!(
                    "余额 {} · {} 双次复核稳定",
                    self.verification.balance_text,
                    self.verification.checked_at.as_deref().unwrap_or("--")
                ),
                "volt".into(),
            );
        }
        if let Some(g) = primary {
            let multi = if self.live_games.len() > 1 {
                format!(" +{}", self.live_games.len() - 1)
            } else {
                String::new()
            };
            let title = format!("{}{}", g.game_name, multi);
            if g.is_starting {
                return (
                    "正在连接节点".into(),
                    title,
                    "等待雷神完成加速通道建立".into(),
                    "cyan".into(),
                );
            }
            if g.is_free {
                return (
                    "免费加速中".into(),
                    title,
                    "免费加速项目不消耗会员时长，不单独触发暂停".into(),
                    "cyan".into(),
                );
            }
            if let Some(ref proc_name) = g.matched_process {
                return (
                    "游戏运行中".into(),
                    title,
                    format!(
                        "已锁定进程 {} · 退出后 {} 分钟自动暂停",
                        proc_name, self.config.rules.exit_wait_minutes
                    ),
                    "volt".into(),
                );
            }
            if g.seen_running {
                return (
                    "已退出游戏".into(),
                    title,
                    "当前仍有其他加速项目保持运行".into(),
                    "cyan".into(),
                );
            }
            return (
                "加速中 · 未识别进程".into(),
                title,
                "未匹配到已知游戏规则，可在设置 → 游戏进程管理中手动指定".into(),
                "amber".into(),
            );
        }

        if self.leishen_pids.is_empty() {
            (
                "待机监听中".into(),
                "等待雷神客户端启动".into(),
                "后台事件监听运行中，打开雷神后自动接管时长监控".into(),
                "cyan".into(),
            )
        } else {
            (
                "实时监控中".into(),
                "等待选择游戏加速".into(),
                "雷神客户端已运行，开启加速后自动识别游戏并守护时长".into(),
                "volt".into(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_lifecycle_start_wait_reenter_exit_pause() {
        let mut cfg = AppConfig::default();
        cfg.rules.wait_for_start_minutes = 5;
        cfg.rules.exit_wait_minutes = 1;

        let mut engine = MonitorEngine::new(cfg, HashMap::new(), None);
        engine.sim_mode = true;
        engine.leishen_pids.insert(1000);

        // 1. Start paid acceleration for Stardew Valley
        engine.apply_log_event(
            LogEvent::AccelStatusChange {
                pid: 1000,
                status: "running".into(),
                game_id: 259,
                game_name: "星露谷物语".into(),
                is_free: false,
                token: Some(SecretToken::new("tok")),
            },
            None,
        );
        assert!(engine.armed);

        // 2. Game NOT running -> enters 5-min WaitForGameStart countdown
        let t0 = Instant::now();
        let empty = HashSet::new();
        assert!(engine.evaluate_step(t0, Some(&empty), None).is_none());
        assert_eq!(engine.countdown.as_ref().unwrap().reason, CountdownReason::WaitForGameStart);
        assert_eq!(engine.countdown.as_ref().unwrap().total_seconds, 300);

        // 3. Game launches during countdown -> cancels countdown!
        let mut with_game = HashSet::new();
        with_game.insert("Stardew Valley".to_string());
        assert!(engine.evaluate_step(t0 + Duration::from_secs(30), Some(&with_game), None).is_none());
        assert!(engine.countdown.is_none());

        // 4. Game exits -> enters 1-min GameExited countdown
        assert!(engine.evaluate_step(t0 + Duration::from_secs(100), Some(&empty), None).is_none());
        assert_eq!(engine.countdown.as_ref().unwrap().reason, CountdownReason::GameExited);
        assert_eq!(engine.countdown.as_ref().unwrap().total_seconds, 60);

        // 5. Re-enter game during exit countdown -> cancels countdown!
        assert!(engine.evaluate_step(t0 + Duration::from_secs(120), Some(&with_game), None).is_none());
        assert!(engine.countdown.is_none());

        // 6. Game exits again and 61s elapse -> triggers pause request!
        assert!(engine.evaluate_step(t0 + Duration::from_secs(150), Some(&empty), None).is_none());
        let trigger = engine.evaluate_step(t0 + Duration::from_secs(212), Some(&empty), None);
        assert!(trigger.is_some());
        assert_eq!(trigger.unwrap().reason, CountdownReason::GameExited);
    }

    #[test]
    fn free_game_never_triggers_pause_alone() {
        let mut engine = MonitorEngine::new(AppConfig::default(), HashMap::new(), None);
        engine.sim_mode = true;
        engine.leishen_pids.insert(1000);
        engine.apply_log_event(
            LogEvent::AccelStatusChange {
                pid: 1000,
                status: "running".into(),
                game_id: 999,
                game_name: "星露谷物语".into(),
                is_free: true,
                token: None,
            },
            None,
        );
        assert!(!engine.armed);
        let empty = HashSet::new();
        assert!(engine.evaluate_step(Instant::now(), Some(&empty), None).is_none());
        assert!(engine.countdown.is_none());
    }

    #[test]
    fn scenario_client_exit_and_network_retry_recovery_and_auth_expiry() {
        use crate::billing::PauseVerificationResult;
        let mut cfg = AppConfig::default();
        cfg.rules.max_retry_attempts = 3;
        cfg.rules.retry_interval_seconds = 10;

        let mut engine = MonitorEngine::new(cfg, HashMap::new(), None);
        engine.sim_mode = true;
        engine.leishen_pids.insert(2000);
        engine.apply_log_event(
            LogEvent::AccelStatusChange {
                pid: 2000,
                status: "running".into(),
                game_id: 2106,
                game_name: "鹅鸭杀".into(),
                is_free: false,
                token: Some(SecretToken::new("tok_live")),
            },
            None,
        );

        // Scenario 4: Complete client exit -> immediate pause request
        let t0 = Instant::now();
        engine.sync_client_pids(HashSet::new(), None);
        let req = engine.trigger_client_exit_pause(t0).expect("must trigger immediate pause on client exit");
        assert_eq!(req.reason, CountdownReason::ClientExited);
        assert!(req.after_client_exit);

        // Scenario 6: Network disconnect on attempt 1 -> enters automatic retry countdown
        engine.is_verifying = true;
        engine.on_verification_finished(
            &req,
            PauseVerificationResult {
                confirmed: false,
                auth_expired: false,
                server_state: ServerBillingState::CheckFailed,
                balance_trend: BalanceTrend::Unverified,
                remaining_seconds: None,
                checked_at: "23:00:01".into(),
                error_detail: Some("模拟断网超时".into()),
            },
            t0 + Duration::from_secs(1),
            None,
        );
        assert_eq!(engine.countdown.as_ref().unwrap().reason, CountdownReason::RetryPause);
        assert_eq!(engine.countdown.as_ref().unwrap().retry_attempt, 1);

        // Network recovers on retry attempt -> confirmed pause!
        let req2 = engine
            .evaluate_step(t0 + Duration::from_secs(6), None, None)
            .expect("retry countdown must fire");
        engine.is_verifying = true;
        engine.on_verification_finished(
            &req2,
            PauseVerificationResult {
                confirmed: true,
                auth_expired: false,
                server_state: ServerBillingState::PausedConfirmed,
                balance_trend: BalanceTrend::Stable,
                remaining_seconds: Some(36000),
                checked_at: "23:00:08".into(),
                error_detail: None,
            },
            t0 + Duration::from_secs(8),
            None,
        );
        assert_eq!(engine.verification.server_state, ServerBillingState::PausedConfirmed);
        assert!(!engine.armed);

        // Scenario 7: Auth credential expired -> blocks without false success or retry loop
        engine.leishen_pids.insert(2001);
        engine.apply_log_event(
            LogEvent::AccelStatusChange {
                pid: 2001,
                status: "running".into(),
                game_id: 2106,
                game_name: "鹅鸭杀".into(),
                is_free: false,
                token: Some(SecretToken::new("expired_tok")),
            },
            None,
        );
        let req_auth = engine.trigger_immediate_pause(t0 + Duration::from_secs(20)).unwrap();
        engine.is_verifying = true;
        engine.on_verification_finished(
            &req_auth,
            PauseVerificationResult {
                confirmed: false,
                auth_expired: true,
                server_state: ServerBillingState::CheckFailed,
                balance_trend: BalanceTrend::Unverified,
                remaining_seconds: None,
                checked_at: "23:00:21".into(),
                error_detail: Some("登录凭证失效 (code=400006)".into()),
            },
            t0 + Duration::from_secs(21),
            None,
        );
        assert!(engine.blocked_reason.is_some());
        assert!(!engine.armed);
        assert!(engine.countdown.is_none());
    }
}
