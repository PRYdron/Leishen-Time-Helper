use crate::config::AppConfig;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerBillingState {
    Unknown,
    ActiveBilling,
    PausedConfirmed,
    CheckFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalAccelState {
    ClientOffline,
    Idle,
    Starting,
    Accelerating,
    FreeAccelerating,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalanceTrend {
    Unknown,
    Stable,
    Decreasing,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountdownReason {
    WaitForGameStart,
    GameExited,
    ClientExited,
    RetryPause,
    ManualImmediate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveGameView {
    pub game_id: i64,
    pub game_name: String,
    pub platform: String,
    pub is_free: bool,
    pub is_starting: bool,
    pub seen_running: bool,
    pub matched_process: Option<String>,
    pub matched_pid: Option<u32>,
    pub bound_exe: Option<String>,
    pub cover_path: Option<String>,
    pub has_builtin_rule: bool,
    pub accel_started_ts: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CountdownView {
    pub reason: CountdownReason,
    pub remaining_seconds: u32,
    pub total_seconds: u32,
    pub retry_attempt: u32,
    pub max_retries: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationView {
    pub server_state: ServerBillingState,
    pub local_state: LocalAccelState,
    pub balance_trend: BalanceTrend,
    pub remaining_seconds: Option<i64>,
    pub balance_text: String,
    pub checked_at: Option<String>,
    pub server_paused_but_local_active: bool,
    pub summary: String,
    pub error_detail: Option<String>,
}

impl Default for VerificationView {
    fn default() -> Self {
        Self {
            server_state: ServerBillingState::Unknown,
            local_state: LocalAccelState::ClientOffline,
            balance_trend: BalanceTrend::Unknown,
            remaining_seconds: None,
            balance_text: "--".to_string(),
            checked_at: None,
            server_paused_but_local_active: false,
            summary: "等待雷神加速会话".to_string(),
            error_detail: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameBindingItem {
    pub game_id: i64,
    pub game_name: String,
    pub exe_name: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningProcessItem {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
    pub window_title: String,
    pub is_launcher: bool,
    pub rank: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub id: i64,
    pub game_id: i64,
    pub game_name: String,
    pub accel_start_time: String,
    pub game_start_time: Option<String>,
    pub game_exit_time: Option<String>,
    pub pause_time: Option<String>,
    pub trigger_reason: String,
    pub pause_success: bool,
    pub server_verified: bool,
    pub local_stopped: bool,
    pub error_reason: Option<String>,
    pub active_accel_seconds: i64,
    pub saved_seconds_est: i64,
    pub saved_basis: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameRankItem {
    pub game_name: String,
    pub total_seconds: i64,
    pub session_count: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatsSummary {
    pub today_accel_seconds: i64,
    pub month_accel_seconds: i64,
    pub auto_pause_count: i64,
    pub verified_pause_count: i64,
    pub estimated_saved_seconds: i64,
    pub savings_methodology: String,
    pub top_games: Vec<GameRankItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModifiedShortcutInfo {
    pub location: String,
    pub shortcut_path: String,
    pub current_target: String,
    pub official_target: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct V32ConflictStatus {
    pub has_conflict: bool,
    pub v32_running: bool,
    pub v32_pids: Vec<u32>,
    pub v32_autostart_enabled: bool,
    pub modified_shortcuts: Vec<ModifiedShortcutInfo>,
    pub v32_backup_folder: Option<String>,
    pub rollback_available: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub version: String,
    pub daemon_pid: u32,
    pub leishen_running: bool,
    pub leishen_path: Option<String>,
    pub leishen_pids: Vec<u32>,
    pub auto_pause_enabled: bool,
    pub is_verifying: bool,
    pub round_skipped: bool,
    pub manual_override: bool,
    pub last_game_name: String,
    pub status_tag: String,
    pub status_headline: String,
    pub status_detail: String,
    pub accent_kind: String, // "volt" | "cyan" | "amber" | "danger" | "muted"
    pub active_games: Vec<ActiveGameView>,
    pub countdown: Option<CountdownView>,
    pub verification: VerificationView,
    pub last_shutdown_result: Option<String>,
    pub config: AppConfig,
    pub stats: StatsSummary,
    pub bindings: Vec<GameBindingItem>,
    pub has_session_token: bool,
    pub v32_conflict: V32ConflictStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationEvent {
    pub level: String, // "info" | "success" | "warn" | "error"
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum UiCommand {
    GetSnapshot,
    PauseNow,
    SkipRound,
    ExtendCountdown { seconds: u32 },
    CancelCountdown,
    SetAutoPause { enabled: bool },
    UpdateConfig { config: AppConfig },
    BindGameProcess { game_id: i64, game_name: String, exe_name: String },
    ClearGameBinding { game_id: i64 },
    ListRunningProcesses { game_name: String, bound_exe: String, query: String },
    QueryHistory { limit: u32 },
    ClearHistory,
    ExportHistory { path: String, format: String },
    RedetectLeishen,
    SetLeishenPath { path: String },
    OpenLeishen,
    VerifyNow,
    MigrateFromV32 { restore_shortcuts: bool },
    RollbackV32Migration,
    RescanV32Conflict,
    QuitAll,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DaemonEvent {
    Snapshot { data: Box<StateSnapshot> },
    Notification { data: NotificationEvent },
    ProcessList { items: Vec<RunningProcessItem> },
    HistoryList { items: Vec<HistoryRecord> },
    ExportDone { ok: bool, message: String },
    ActionAck { ok: bool, message: String },
    ShutdownUi { reason: String },
}

pub fn format_duration_hms(total_seconds: i64) -> String {
    let s = total_seconds.max(0);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    format!("{}时{:02}分{:02}秒", h, m, sec)
}

pub fn format_duration_short(total_seconds: i64) -> String {
    let s = total_seconds.max(0);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    if h > 0 {
        format!("{}h {:02}m", h, m)
    } else if m > 0 {
        format!("{}m {:02}s", m, s % 60)
    } else {
        format!("{}s", s)
    }
}
