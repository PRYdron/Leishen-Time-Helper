use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenBehavior {
    AutoHide,
    LowDistraction,
    KeepVisible,
}

impl Default for FullscreenBehavior {
    fn default() -> Self {
        Self::LowDistraction
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PauseRulesConfig {
    /// Master auto-pause switch
    pub master_enabled: bool,
    /// Rule 1: Accelerated but game not started -> wait N minutes then pause
    pub wait_for_start_enabled: bool,
    pub wait_for_start_minutes: u32,
    /// Rule 2: Game exited -> wait N minutes then pause
    pub exit_wait_enabled: bool,
    pub exit_wait_minutes: u32,
    /// Rule 3: Leishen completely exited -> attempt immediate pause
    pub pause_on_client_exit: bool,
    /// Rule 4: Windows shutdown or reboot -> skip countdown and attempt immediate pause
    pub pause_on_shutdown: bool,
    /// Max automatic retry attempts when pause verification fails
    pub max_retry_attempts: u32,
    /// Seconds between retry attempts
    pub retry_interval_seconds: u32,
    /// Conservative baseline minutes credited per verified auto-pause for estimated savings
    pub savings_baseline_minutes: u32,
}

impl Default for PauseRulesConfig {
    fn default() -> Self {
        Self {
            master_enabled: true,
            wait_for_start_enabled: true,
            wait_for_start_minutes: 5,
            exit_wait_enabled: true,
            exit_wait_minutes: 1,
            pause_on_client_exit: true,
            pause_on_shutdown: true,
            max_retry_attempts: 3,
            retry_interval_seconds: 15,
            savings_baseline_minutes: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayAppearanceConfig {
    pub always_on_top: bool,
    /// 50..=100 percent
    pub opacity_percent: u8,
    pub edge_snap: bool,
    pub hover_expand_when_collapsed: bool,
    pub collapsed: bool,
    pub fullscreen_behavior: FullscreenBehavior,
    pub pos_x: Option<i32>,
    pub pos_y: Option<i32>,
}

impl Default for OverlayAppearanceConfig {
    fn default() -> Self {
        Self {
            always_on_top: true,
            opacity_percent: 94,
            edge_snap: true,
            hover_expand_when_collapsed: false,
            collapsed: false,
            fullscreen_behavior: FullscreenBehavior::LowDistraction,
            pos_x: None,
            pos_y: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    pub notify_countdown: bool,
    pub notify_pause_success: bool,
    pub notify_pause_failure: bool,
    pub notify_state_mismatch: bool,
    pub restore_overlay_on_alert: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            notify_countdown: true,
            notify_pause_success: true,
            notify_pause_failure: true,
            notify_state_mismatch: true,
            restore_overlay_on_alert: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub autostart_enabled: bool,
    pub leishen_path_override: Option<String>,
    pub rules: PauseRulesConfig,
    pub overlay: OverlayAppearanceConfig,
    pub notifications: NotificationConfig,
    /// Log & history retention in days (7, 30, 90, 365)
    pub history_retention_days: u32,
    /// Track whether V3.2 registry settings have been migrated
    pub migrated_from_v32: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            autostart_enabled: false,
            leishen_path_override: None,
            rules: PauseRulesConfig::default(),
            overlay: OverlayAppearanceConfig::default(),
            notifications: NotificationConfig::default(),
            history_retention_days: 90,
            migrated_from_v32: false,
        }
    }
}

impl AppConfig {
    pub fn sanitize(&mut self) {
        self.rules.wait_for_start_minutes = self.rules.wait_for_start_minutes.clamp(1, 60);
        self.rules.exit_wait_minutes = self.rules.exit_wait_minutes.clamp(1, 60);
        self.rules.max_retry_attempts = self.rules.max_retry_attempts.clamp(1, 5);
        self.rules.retry_interval_seconds = self.rules.retry_interval_seconds.clamp(5, 60);
        self.rules.savings_baseline_minutes = self.rules.savings_baseline_minutes.clamp(5, 120);
        self.overlay.opacity_percent = self.overlay.opacity_percent.clamp(45, 100);
        self.history_retention_days = self.history_retention_days.clamp(7, 365);
    }
}
