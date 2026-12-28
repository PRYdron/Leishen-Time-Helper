use chrono::Local;
use leishen_shared::protocol::{
    format_duration_hms, BalanceTrend, LocalAccelState, ServerBillingState, VerificationView,
};
use leishen_shared::security::SecretToken;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

pub const DEFAULT_SHUTDOWN_BUDGET: Duration = Duration::from_millis(3200);
pub const DEFAULT_API_TIMEOUT: Duration = Duration::from_millis(8000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BillingError {
    AuthExpired(String),
    Timeout(String),
    Network(String),
    Protocol(String),
}

impl BillingError {
    pub fn message(&self) -> &str {
        match self {
            Self::AuthExpired(s) | Self::Timeout(s) | Self::Network(s) | Self::Protocol(s) => s,
        }
    }

    pub fn is_auth_expired(&self) -> bool {
        matches!(self, Self::AuthExpired(_))
    }
}

impl std::fmt::Display for BillingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ServerBillingInfo {
    pub status_id: i64,
    pub status_label: String,
    pub paused: bool,
    pub remaining_seconds: i64,
}

#[derive(Debug, Clone)]
pub struct PauseVerificationResult {
    pub confirmed: bool,
    pub auth_expired: bool,
    pub server_state: ServerBillingState,
    pub balance_trend: BalanceTrend,
    pub remaining_seconds: Option<i64>,
    pub checked_at: String,
    pub error_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShutdownPauseOutcome {
    Confirmed {
        elapsed_ms: u64,
        remaining_seconds: Option<i64>,
    },
    SubmittedUnconfirmed {
        elapsed_ms: u64,
        detail: String,
    },
    TimedOut {
        elapsed_ms: u64,
        stage: String,
    },
    AuthExpired {
        elapsed_ms: u64,
        detail: String,
    },
    NetworkError {
        elapsed_ms: u64,
        detail: String,
    },
}

impl ShutdownPauseOutcome {
    #[allow(dead_code)]
    pub fn is_confirmed(&self) -> bool {
        matches!(self, Self::Confirmed { .. })
    }

    pub fn format_record(&self, stamp: &str) -> String {
        match self {
            Self::Confirmed { elapsed_ms, .. } => {
                format!("{}  关机时已确认暂停（耗时 {} ms）", stamp, elapsed_ms)
            }
            Self::SubmittedUnconfirmed { elapsed_ms, detail } => {
                format!(
                    "{}  关机已提交暂停但未完成复核（{} ms，{}），请核对时长",
                    stamp, elapsed_ms, detail
                )
            }
            Self::TimedOut { elapsed_ms, stage } => {
                format!(
                    "{}  关机暂停触达 3.2 秒预算上限（{} ms，阶段：{}），已主动中止以防阻塞关机",
                    stamp, elapsed_ms, stage
                )
            }
            Self::AuthExpired { elapsed_ms, detail } => {
                format!(
                    "{}  关机暂停失败：登录凭证失效（{} ms，{}）",
                    stamp, elapsed_ms, detail
                )
            }
            Self::NetworkError { elapsed_ms, detail } => {
                format!(
                    "{}  关机暂停网络失败（{} ms，{}），请核对时长",
                    stamp, elapsed_ms, detail
                )
            }
        }
    }
}

impl PauseVerificationResult {
    pub fn to_view(&self, local_state: LocalAccelState) -> VerificationView {
        let local_active = matches!(
            local_state,
            LocalAccelState::Accelerating | LocalAccelState::Starting
        );
        let mismatch = self.server_state == ServerBillingState::PausedConfirmed && local_active;
        let balance_text = self
            .remaining_seconds
            .map(format_duration_hms)
            .unwrap_or_else(|| "--".to_string());
        let summary = if self.auth_expired {
            "登录凭证已失效，请在雷神客户端重新登录后手动核对时长".to_string()
        } else {
            match (self.server_state, self.balance_trend, mismatch) {
                (ServerBillingState::PausedConfirmed, BalanceTrend::Stable, true) => {
                    "账号已停计，但本机雷神客户端仍显示加速中，请在雷神内手动断开加速".to_string()
                }
                (ServerBillingState::PausedConfirmed, BalanceTrend::Stable, false) => {
                    "服务端双次复核已暂停，剩余时长稳定不变".to_string()
                }
                (ServerBillingState::ActiveBilling, BalanceTrend::Decreasing, _) => {
                    "警告：服务端仍处于计费状态，且剩余时长仍在减少！".to_string()
                }
                (ServerBillingState::ActiveBilling, _, _) => {
                    "服务端仍处于计费状态，未确认暂停".to_string()
                }
                (ServerBillingState::CheckFailed, _, _) => self
                    .error_detail
                    .clone()
                    .unwrap_or_else(|| "服务端状态核对失败，请在雷神客户端检查".to_string()),
                _ => "等待状态核对".to_string(),
            }
        };
        VerificationView {
            server_state: self.server_state,
            local_state,
            balance_trend: self.balance_trend,
            remaining_seconds: self.remaining_seconds,
            balance_text,
            checked_at: Some(self.checked_at.clone()),
            server_paused_but_local_active: mismatch,
            summary,
            error_detail: self.error_detail.clone(),
        }
    }
}

/// Abstract billing provider with explicit per-request timeout support.
pub trait BillingProvider: Send + Sync {
    fn fetch_info_with_timeout(
        &self,
        token: &SecretToken,
        timeout: Duration,
    ) -> Result<ServerBillingInfo, BillingError>;

    fn send_pause_with_timeout(
        &self,
        token: &SecretToken,
        timeout: Duration,
    ) -> Result<(), BillingError>;

    fn fetch_info(&self, token: &SecretToken) -> Result<ServerBillingInfo, BillingError> {
        self.fetch_info_with_timeout(token, DEFAULT_API_TIMEOUT)
    }

    fn send_pause(&self, token: &SecretToken) -> Result<(), BillingError> {
        self.send_pause_with_timeout(token, DEFAULT_API_TIMEOUT)
    }
}

pub struct LeigodWinHttpProvider {
    in_flight_lock: Mutex<()>,
}

impl LeigodWinHttpProvider {
    pub fn new() -> Self {
        Self {
            in_flight_lock: Mutex::new(()),
        }
    }

    fn post_json_or_form(
        &self,
        path_and_query: &str,
        content_type: &str,
        body: &[u8],
        timeout: Duration,
    ) -> Result<serde_json::Value, BillingError> {
        let total_ms = (timeout.as_millis() as i32).clamp(150, 10000);
        // Split phase budgets so resolve + connect + send + receive cannot multiply past total_ms
        let resolve_ms = (total_ms / 3).max(120);
        let connect_ms = (total_ms / 2).max(150);
        let io_ms = total_ms.max(150);

        unsafe {
            let ua: Vec<u16> = "LeishenHelper/4.1\0".encode_utf16().collect();
            let session = WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if session.is_null() {
                return Err(BillingError::Network("WinHTTP 初始化失败".to_string()));
            }

            let _ = WinHttpSetTimeouts(session, resolve_ms, connect_ms, io_ms, io_ms);

            let host: Vec<u16> = "webapi.leigod.com\0".encode_utf16().collect();
            let conn = WinHttpConnect(session, PCWSTR(host.as_ptr()), 443, 0);
            if conn.is_null() {
                let _ = WinHttpCloseHandle(session);
                return Err(BillingError::Network("无法连接雷神服务端".to_string()));
            }

            let verb: Vec<u16> = "POST\0".encode_utf16().collect();
            let path_w: Vec<u16> = path_and_query
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            let req = WinHttpOpenRequest(
                conn,
                PCWSTR(verb.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null_mut(),
                WINHTTP_FLAG_SECURE,
            );
            if req.is_null() {
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err(BillingError::Network("创建 HTTPS 请求失败".to_string()));
            }

            let headers_str = format!("Content-Type: {}\r\n", content_type);
            let headers_w: Vec<u16> = headers_str
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            let send_ok = WinHttpSendRequest(
                req,
                Some(&headers_w[..headers_w.len() - 1]),
                Some(body.as_ptr() as *const _),
                body.len() as u32,
                body.len() as u32,
                0,
            )
            .is_ok();

            let resp = if send_ok && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok() {
                let mut status_code = 0u32;
                let mut status_size = std::mem::size_of::<u32>() as u32;
                let _ = WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status_code as *mut u32 as *mut _),
                    &mut status_size,
                    std::ptr::null_mut(),
                );
                if status_code == 401 || status_code == 403 {
                    Err(BillingError::AuthExpired(format!(
                        "登录凭证失效 (HTTP {})",
                        status_code
                    )))
                } else if status_code < 200 || status_code >= 300 {
                    Err(BillingError::Network(format!(
                        "服务端 HTTP 异常 ({})",
                        status_code
                    )))
                } else {
                    let mut raw = Vec::new();
                    loop {
                        let mut avail = 0u32;
                        if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                            break;
                        }
                        let mut chunk = vec![0u8; avail as usize];
                        let mut read = 0u32;
                        if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read)
                            .is_err()
                            || read == 0
                        {
                            break;
                        }
                        raw.extend_from_slice(&chunk[..read as usize]);
                        if raw.len() > 2 * 1024 * 1024 {
                            break;
                        }
                    }
                    serde_json::from_slice::<serde_json::Value>(&raw)
                        .map_err(|_| BillingError::Protocol("服务端返回 JSON 解析失败".to_string()))
                }
            } else {
                Err(BillingError::Timeout(
                    "网络请求超时或无法访问雷神服务器".to_string(),
                ))
            };

            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);

            let json = resp?;
            let code = json
                .get("code")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| BillingError::Protocol("服务端响应缺少 code 字段".to_string()))?;

            if code == 400006 || code == 400005 || code == 401 {
                let msg = json
                    .get("msg")
                    .and_then(|v| v.as_str())
                    .unwrap_or("登录凭证已过期或在其他设备退出");
                return Err(BillingError::AuthExpired(format!(
                    "雷神登录凭证失效 (code={}): {}",
                    code, msg
                )));
            }
            if code != 0 && code != 400803 {
                let msg = json
                    .get("msg")
                    .and_then(|v| v.as_str())
                    .unwrap_or("接口返回错误");
                if msg.contains("登录") || msg.to_ascii_lowercase().contains("token") {
                    return Err(BillingError::AuthExpired(format!(
                        "登录凭证失效 (code={}): {}",
                        code, msg
                    )));
                }
                return Err(BillingError::Protocol(format!(
                    "雷神接口返回异常 (code={}): {}",
                    code, msg
                )));
            }
            Ok(json)
        }
    }
}

impl BillingProvider for LeigodWinHttpProvider {
    fn fetch_info_with_timeout(
        &self,
        token: &SecretToken,
        timeout: Duration,
    ) -> Result<ServerBillingInfo, BillingError> {
        let encoded = url_encode(token.expose());
        let path = format!(
            "/api/user/info?os_type=4&region_code=1&src_channel=guanwang&lang=zh_CN&account_token={}",
            encoded
        );
        let json = self.post_json_or_form(&path, "application/json", b"{}", timeout)?;
        let data = json
            .get("data")
            .and_then(|v| v.as_object())
            .ok_or_else(|| BillingError::Protocol("服务端 info 缺少 data 字段".to_string()))?;

        let status_id = data
            .get("pause_status_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .ok_or_else(|| BillingError::Protocol("缺少 pause_status_id".to_string()))?;
        if status_id != 0 && status_id != 1 && status_id != 2 {
            return Err(BillingError::Protocol(format!(
                "未知的 pause_status_id: {}",
                status_id
            )));
        }

        let status_label = data
            .get("pause_status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let paused = status_label == "已暂停";
        if paused != (status_id == 1) {
            return Err(BillingError::Protocol(
                "服务端 pause_status 与 pause_status_id 不一致".to_string(),
            ));
        }

        let remaining_seconds = data
            .get("expiry_time_samp")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(-1);
        if paused && remaining_seconds < 0 {
            return Err(BillingError::Protocol("服务端返回无效剩余时长".to_string()));
        }

        Ok(ServerBillingInfo {
            status_id,
            status_label,
            paused,
            remaining_seconds: remaining_seconds.max(0),
        })
    }

    fn send_pause_with_timeout(
        &self,
        token: &SecretToken,
        timeout: Duration,
    ) -> Result<(), BillingError> {
        let _guard = self.in_flight_lock.lock().unwrap_or_else(|e| e.into_inner());
        let body = format!(
            "account_token={}&lang=zh_CN&os_type=4",
            url_encode(token.expose())
        );
        let _ = self.post_json_or_form(
            "/api/user/pause",
            "application/x-www-form-urlencoded",
            body.as_bytes(),
            timeout,
        )?;
        Ok(())
    }
}

pub struct BillingVerifier {
    provider: Arc<dyn BillingProvider>,
    pub post_pause_wait: Duration,
    pub confirm_interval: Duration,
}

impl BillingVerifier {
    pub fn new(provider: Arc<dyn BillingProvider>) -> Self {
        Self {
            provider,
            post_pause_wait: Duration::from_millis(1200),
            confirm_interval: Duration::from_millis(3500),
        }
    }

    pub fn verify_status_only(&self, token: &SecretToken) -> PauseVerificationResult {
        let now_str = || Local::now().format("%H:%M:%S").to_string();
        let first = match self.provider.fetch_info(token) {
            Ok(i) => i,
            Err(e) => {
                return PauseVerificationResult {
                    confirmed: false,
                    auth_expired: e.is_auth_expired(),
                    server_state: ServerBillingState::CheckFailed,
                    balance_trend: BalanceTrend::Unverified,
                    remaining_seconds: None,
                    checked_at: now_str(),
                    error_detail: Some(e.message().to_string()),
                };
            }
        };
        if !first.paused {
            thread::sleep(self.confirm_interval.min(Duration::from_millis(2000)));
            let trend = match self.provider.fetch_info(token) {
                Ok(second) if second.remaining_seconds < first.remaining_seconds => {
                    BalanceTrend::Decreasing
                }
                _ => BalanceTrend::Unverified,
            };
            return PauseVerificationResult {
                confirmed: false,
                auth_expired: false,
                server_state: ServerBillingState::ActiveBilling,
                balance_trend: trend,
                remaining_seconds: Some(first.remaining_seconds),
                checked_at: now_str(),
                error_detail: None,
            };
        }

        thread::sleep(self.confirm_interval);
        match self.provider.fetch_info(token) {
            Ok(second) if second.paused && second.remaining_seconds == first.remaining_seconds => {
                PauseVerificationResult {
                    confirmed: true,
                    auth_expired: false,
                    server_state: ServerBillingState::PausedConfirmed,
                    balance_trend: BalanceTrend::Stable,
                    remaining_seconds: Some(second.remaining_seconds),
                    checked_at: now_str(),
                    error_detail: None,
                }
            }
            Ok(second) => {
                let trend = if second.remaining_seconds < first.remaining_seconds {
                    BalanceTrend::Decreasing
                } else {
                    BalanceTrend::Unverified
                };
                PauseVerificationResult {
                    confirmed: false,
                    auth_expired: false,
                    server_state: if second.paused {
                        ServerBillingState::CheckFailed
                    } else {
                        ServerBillingState::ActiveBilling
                    },
                    balance_trend: trend,
                    remaining_seconds: Some(second.remaining_seconds),
                    checked_at: now_str(),
                    error_detail: Some("二次复核发现剩余时长仍在变化或状态已恢复计费".to_string()),
                }
            }
            Err(e) => PauseVerificationResult {
                confirmed: false,
                auth_expired: e.is_auth_expired(),
                server_state: ServerBillingState::CheckFailed,
                balance_trend: BalanceTrend::Unverified,
                remaining_seconds: Some(first.remaining_seconds),
                checked_at: now_str(),
                error_detail: Some(e.message().to_string()),
            },
        }
    }

    pub fn pause_and_verify<F>(&self, token: &SecretToken, still_due: F) -> PauseVerificationResult
    where
        F: Fn() -> bool,
    {
        let now_str = || Local::now().format("%H:%M:%S").to_string();
        let initial = match self.provider.fetch_info(token) {
            Ok(i) => i,
            Err(e) => {
                return PauseVerificationResult {
                    confirmed: false,
                    auth_expired: e.is_auth_expired(),
                    server_state: ServerBillingState::CheckFailed,
                    balance_trend: BalanceTrend::Unverified,
                    remaining_seconds: None,
                    checked_at: now_str(),
                    error_detail: Some(e.message().to_string()),
                };
            }
        };

        let first = if initial.paused {
            initial.clone()
        } else {
            if !still_due() {
                return PauseVerificationResult {
                    confirmed: false,
                    auth_expired: false,
                    server_state: ServerBillingState::ActiveBilling,
                    balance_trend: BalanceTrend::Unknown,
                    remaining_seconds: Some(initial.remaining_seconds),
                    checked_at: now_str(),
                    error_detail: Some("倒计时已取消，中止暂停提交".to_string()),
                };
            }
            if let Err(e) = self.provider.send_pause(token) {
                return PauseVerificationResult {
                    confirmed: false,
                    auth_expired: e.is_auth_expired(),
                    server_state: ServerBillingState::CheckFailed,
                    balance_trend: BalanceTrend::Unverified,
                    remaining_seconds: Some(initial.remaining_seconds),
                    checked_at: now_str(),
                    error_detail: Some(format!("提交暂停请求失败: {}", e)),
                };
            }
            thread::sleep(self.post_pause_wait);
            match self.provider.fetch_info(token) {
                Ok(i) => i,
                Err(e) => {
                    return PauseVerificationResult {
                        confirmed: false,
                        auth_expired: e.is_auth_expired(),
                        server_state: ServerBillingState::CheckFailed,
                        balance_trend: BalanceTrend::Unverified,
                        remaining_seconds: Some(initial.remaining_seconds),
                        checked_at: now_str(),
                        error_detail: Some(format!("暂停后首次查询失败: {}", e)),
                    };
                }
            }
        };

        if !first.paused {
            let trend = if first.remaining_seconds < initial.remaining_seconds {
                BalanceTrend::Decreasing
            } else {
                BalanceTrend::Unverified
            };
            return PauseVerificationResult {
                confirmed: false,
                auth_expired: false,
                server_state: ServerBillingState::ActiveBilling,
                balance_trend: trend,
                remaining_seconds: Some(first.remaining_seconds),
                checked_at: now_str(),
                error_detail: Some("接口提交成功但服务端仍处于计费状态".to_string()),
            };
        }

        thread::sleep(self.confirm_interval);
        match self.provider.fetch_info(token) {
            Ok(second) if second.paused && second.remaining_seconds == first.remaining_seconds => {
                PauseVerificationResult {
                    confirmed: true,
                    auth_expired: false,
                    server_state: ServerBillingState::PausedConfirmed,
                    balance_trend: BalanceTrend::Stable,
                    remaining_seconds: Some(second.remaining_seconds),
                    checked_at: now_str(),
                    error_detail: None,
                }
            }
            Ok(second) => {
                let trend = if second.remaining_seconds < first.remaining_seconds {
                    BalanceTrend::Decreasing
                } else {
                    BalanceTrend::Unverified
                };
                PauseVerificationResult {
                    confirmed: false,
                    auth_expired: false,
                    server_state: if second.paused {
                        ServerBillingState::CheckFailed
                    } else {
                        ServerBillingState::ActiveBilling
                    },
                    balance_trend: trend,
                    remaining_seconds: Some(second.remaining_seconds),
                    checked_at: now_str(),
                    error_detail: Some("二次复核失败：剩余时长仍在减少或未保持暂停".to_string()),
                }
            }
            Err(e) => PauseVerificationResult {
                confirmed: false,
                auth_expired: e.is_auth_expired(),
                server_state: ServerBillingState::CheckFailed,
                balance_trend: BalanceTrend::Unverified,
                remaining_seconds: Some(first.remaining_seconds),
                checked_at: now_str(),
                error_detail: Some(format!("二次复核网络失败: {}", e)),
            },
        }
    }

    /// Strict global-deadline shutdown pause (`budget` = 3200 ms by default).
    /// - Dynamically slices remaining time across serial requests so no individual call uses 8000ms.
    /// - Enforces a hard wall-clock watchdog so hung TCP/DNS calls can NEVER block Windows shutdown.
    pub fn pause_fast_for_shutdown_budgeted(
        &self,
        token: &SecretToken,
        budget: Duration,
    ) -> ShutdownPauseOutcome {
        let start = Instant::now();
        let deadline = start + budget;
        let provider = self.provider.clone();
        let tok = token.clone();
        let (tx, rx) = mpsc::channel();

        let _ = thread::Builder::new()
            .name("shutdown-pause-worker".into())
            .spawn(move || {
                let outcome = run_shutdown_steps(provider.as_ref(), &tok, start, deadline);
                let _ = tx.send(outcome);
            });

        let wait_left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait_left) {
            Ok(outcome) => outcome,
            Err(_) => ShutdownPauseOutcome::TimedOut {
                elapsed_ms: start.elapsed().as_millis() as u64,
                stage: "全局截止时间强制取消".to_string(),
            },
        }
    }

    pub fn pause_fast_for_shutdown(&self, token: &SecretToken) -> ShutdownPauseOutcome {
        self.pause_fast_for_shutdown_budgeted(token, DEFAULT_SHUTDOWN_BUDGET)
    }
}

fn run_shutdown_steps(
    provider: &dyn BillingProvider,
    token: &SecretToken,
    start: Instant,
    deadline: Instant,
) -> ShutdownPauseOutcome {
    let elapsed = || start.elapsed().as_millis() as u64;
    let remaining = || deadline.saturating_duration_since(Instant::now());

    // Step 1: Pre-check info ONLY if enough time remains to still submit pause afterwards.
    if remaining() >= Duration::from_millis(1800) {
        let step1_budget = remaining()
            .saturating_sub(Duration::from_millis(1500))
            .min(Duration::from_millis(800))
            .max(Duration::from_millis(250));
        match provider.fetch_info_with_timeout(token, step1_budget) {
            Ok(info) if info.paused => {
                return ShutdownPauseOutcome::Confirmed {
                    elapsed_ms: elapsed(),
                    remaining_seconds: Some(info.remaining_seconds),
                };
            }
            Err(BillingError::AuthExpired(msg)) => {
                return ShutdownPauseOutcome::AuthExpired {
                    elapsed_ms: elapsed(),
                    detail: msg,
                };
            }
            _ => {}
        }
    }

    // Step 2: Submit pause using dynamically allocated remaining budget (reserve >=450ms for verify when possible).
    let rem2 = remaining();
    if rem2 < Duration::from_millis(200) {
        return ShutdownPauseOutcome::TimedOut {
            elapsed_ms: elapsed(),
            stage: "提交暂停前预算耗尽".to_string(),
        };
    }
    let pause_budget = if rem2 > Duration::from_millis(1000) {
        rem2.saturating_sub(Duration::from_millis(550))
            .min(Duration::from_millis(1400))
    } else {
        rem2
    };
    match provider.send_pause_with_timeout(token, pause_budget) {
        Ok(()) => {}
        Err(BillingError::AuthExpired(msg)) => {
            return ShutdownPauseOutcome::AuthExpired {
                elapsed_ms: elapsed(),
                detail: msg,
            };
        }
        Err(BillingError::Timeout(_)) => {
            return ShutdownPauseOutcome::TimedOut {
                elapsed_ms: elapsed(),
                stage: "提交暂停请求超时".to_string(),
            };
        }
        Err(e) => {
            return ShutdownPauseOutcome::NetworkError {
                elapsed_ms: elapsed(),
                detail: e.message().to_string(),
            };
        }
    }

    // Step 3: Fast confirmation #1 with remaining budget
    let rem3 = remaining();
    if rem3 < Duration::from_millis(200) {
        return ShutdownPauseOutcome::SubmittedUnconfirmed {
            elapsed_ms: elapsed(),
            detail: "剩余预算不足以完成复核".to_string(),
        };
    }
    let check1_budget = rem3.min(Duration::from_millis(750));
    match provider.fetch_info_with_timeout(token, check1_budget) {
        Ok(info) if info.paused => {
            return ShutdownPauseOutcome::Confirmed {
                elapsed_ms: elapsed(),
                remaining_seconds: Some(info.remaining_seconds),
            };
        }
        Err(BillingError::AuthExpired(msg)) => {
            return ShutdownPauseOutcome::AuthExpired {
                elapsed_ms: elapsed(),
                detail: msg,
            };
        }
        _ => {}
    }

    // Step 4: Optional single quick retry check ONLY if >= 450ms remains
    let rem4 = remaining();
    if rem4 >= Duration::from_millis(450) {
        thread::sleep(Duration::from_millis(160));
        let check2_budget = remaining();
        if check2_budget >= Duration::from_millis(200) {
            if let Ok(info) = provider.fetch_info_with_timeout(token, check2_budget) {
                if info.paused {
                    return ShutdownPauseOutcome::Confirmed {
                        elapsed_ms: elapsed(),
                        remaining_seconds: Some(info.remaining_seconds),
                    };
                }
            }
        }
    }

    ShutdownPauseOutcome::SubmittedUnconfirmed {
        elapsed_ms: elapsed(),
        detail: "已发送暂停但窗口期内服务端尚未刷新为已暂停".to_string(),
    }
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockProvider {
        calls: AtomicUsize,
        mode: &'static str,
    }

    impl BillingProvider for MockProvider {
        fn fetch_info_with_timeout(
            &self,
            _token: &SecretToken,
            timeout: Duration,
        ) -> Result<ServerBillingInfo, BillingError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            match self.mode {
                "ok" => {
                    if n == 0 {
                        Ok(ServerBillingInfo { status_id: 0, status_label: "加速中".into(), paused: false, remaining_seconds: 5000 })
                    } else {
                        Ok(ServerBillingInfo { status_id: 1, status_label: "已暂停".into(), paused: true, remaining_seconds: 4998 })
                    }
                }
                "still_decreasing" => Ok(ServerBillingInfo {
                    status_id: 1,
                    status_label: "已暂停".into(),
                    paused: true,
                    remaining_seconds: 5000 - (n as i64) * 3,
                }),
                "auth_expired" => Err(BillingError::AuthExpired("token 已过期".into())),
                "hang_forever" => {
                    // Simulate a hung socket that even ignores per-request timeout!
                    thread::sleep(Duration::from_secs(10));
                    Err(BillingError::Timeout(format!("timeout {:?}", timeout)))
                }
                "flaky_then_recover" => {
                    if n == 0 {
                        Err(BillingError::Network("模拟断网".into()))
                    } else if n == 1 {
                        Ok(ServerBillingInfo { status_id: 0, status_label: "加速中".into(), paused: false, remaining_seconds: 4800 })
                    } else {
                        Ok(ServerBillingInfo { status_id: 1, status_label: "已暂停".into(), paused: true, remaining_seconds: 4799 })
                    }
                }
                _ => Err(BillingError::Network("simulated network failure".into())),
            }
        }

        fn send_pause_with_timeout(
            &self,
            _token: &SecretToken,
            _timeout: Duration,
        ) -> Result<(), BillingError> {
            match self.mode {
                "error" => Err(BillingError::Timeout("network timeout".into())),
                "auth_expired" => Err(BillingError::AuthExpired("token 已过期".into())),
                "hang_forever" => {
                    thread::sleep(Duration::from_secs(10));
                    Ok(())
                }
                _ => Ok(()),
            }
        }
    }

    #[test]
    fn verifier_confirms_stable_pause_and_detects_local_mismatch() {
        let p = Arc::new(MockProvider { calls: AtomicUsize::new(0), mode: "ok" });
        let mut v = BillingVerifier::new(p);
        v.post_pause_wait = Duration::from_millis(5);
        v.confirm_interval = Duration::from_millis(5);

        let res = v.pause_and_verify(&SecretToken::new("tok"), || true);
        assert!(res.confirmed);
        assert_eq!(res.server_state, ServerBillingState::PausedConfirmed);
        assert_eq!(res.balance_trend, BalanceTrend::Stable);

        let view = res.to_view(LocalAccelState::Accelerating);
        assert!(view.server_paused_but_local_active);
        assert!(view.summary.contains("本机雷神客户端仍显示加速中"));
    }

    #[test]
    fn verifier_rejects_decreasing_balance() {
        let p = Arc::new(MockProvider { calls: AtomicUsize::new(0), mode: "still_decreasing" });
        let mut v = BillingVerifier::new(p);
        v.post_pause_wait = Duration::from_millis(5);
        v.confirm_interval = Duration::from_millis(5);

        let res = v.pause_and_verify(&SecretToken::new("tok"), || true);
        assert!(!res.confirmed);
        assert_eq!(res.balance_trend, BalanceTrend::Decreasing);
    }

    #[test]
    fn shutdown_budget_strictly_caps_hung_network_within_deadline() {
        let p = Arc::new(MockProvider { calls: AtomicUsize::new(0), mode: "hang_forever" });
        let v = BillingVerifier::new(p);
        let t0 = Instant::now();
        let outcome = v.pause_fast_for_shutdown_budgeted(&SecretToken::new("tok"), Duration::from_millis(600));
        let elapsed = t0.elapsed();
        assert!(matches!(outcome, ShutdownPauseOutcome::TimedOut { .. }));
        assert!(elapsed < Duration::from_millis(900), "must not block past budget, elapsed={:?}", elapsed);
    }

    #[test]
    fn verifier_surfaces_auth_expiration_clearly() {
        let p = Arc::new(MockProvider { calls: AtomicUsize::new(0), mode: "auth_expired" });
        let v = BillingVerifier::new(p);
        let res = v.pause_and_verify(&SecretToken::new("expired_tok"), || true);
        assert!(!res.confirmed);
        assert!(res.auth_expired);
        let view = res.to_view(LocalAccelState::Accelerating);
        assert!(view.summary.contains("登录凭证已失效"));
    }

    #[test]
    fn verifier_recovers_after_transient_network_disconnect() {
        let p = Arc::new(MockProvider { calls: AtomicUsize::new(0), mode: "flaky_then_recover" });
        let mut v = BillingVerifier::new(p);
        v.post_pause_wait = Duration::from_millis(5);
        v.confirm_interval = Duration::from_millis(5);

        let r1 = v.pause_and_verify(&SecretToken::new("tok"), || true);
        assert!(!r1.confirmed);
        let r2 = v.pause_and_verify(&SecretToken::new("tok"), || true);
        assert!(r2.confirmed);
        assert_eq!(r2.balance_trend, BalanceTrend::Stable);
    }
}
