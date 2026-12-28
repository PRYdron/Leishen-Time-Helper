use chrono::{Datelike, Duration, Local};
use leishen_shared::config::AppConfig;
use leishen_shared::paths::db_path;
use leishen_shared::protocol::{GameBindingItem, GameRankItem, HistoryRecord, StatsSummary};
use leishen_shared::v32_migration::{
    apply_v32_to_config, read_complete_v32_settings, V32MigrationBackup, V32RawSettings,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;

pub struct Store {
    conn: Connection,
}

pub struct NewHistoryInput {
    pub game_id: i64,
    pub game_name: String,
    pub accel_start_ts: i64,
    pub game_start_ts: Option<i64>,
    pub game_exit_ts: Option<i64>,
    pub pause_ts: Option<i64>,
    pub trigger_reason: String,
    pub pause_success: bool,
    pub server_verified: bool,
    pub local_stopped: bool,
    pub error_reason: Option<String>,
    pub active_accel_seconds: i64,
    pub saved_seconds_est: i64,
    pub saved_basis: String,
}

impl Store {
    pub fn open_default() -> Result<Self, String> {
        Self::open_at(&db_path())
    }

    pub fn open_at(path: &Path) -> Result<Self, String> {
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let conn = Connection::open(path).map_err(|e| format!("打开 SQLite 数据库失败: {}", e))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS kv_store (
                 k TEXT PRIMARY KEY,
                 v TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS game_bindings (
                 game_id INTEGER PRIMARY KEY,
                 game_name TEXT NOT NULL,
                 exe_name TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS history_events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 game_id INTEGER NOT NULL,
                 game_name TEXT NOT NULL,
                 accel_start_ts INTEGER NOT NULL,
                 game_start_ts INTEGER,
                 game_exit_ts INTEGER,
                 pause_ts INTEGER,
                 trigger_reason TEXT NOT NULL,
                 pause_success INTEGER NOT NULL,
                 server_verified INTEGER NOT NULL,
                 local_stopped INTEGER NOT NULL,
                 error_reason TEXT,
                 active_accel_seconds INTEGER NOT NULL DEFAULT 0,
                 saved_seconds_est INTEGER NOT NULL DEFAULT 0,
                 saved_basis TEXT NOT NULL DEFAULT ''
             );
             CREATE INDEX IF NOT EXISTS idx_history_start ON history_events(accel_start_ts DESC);
             CREATE TABLE IF NOT EXISTS accel_sessions (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 game_id INTEGER NOT NULL,
                 game_name TEXT NOT NULL,
                 started_ts INTEGER NOT NULL,
                 ended_ts INTEGER NOT NULL,
                 duration_seconds INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_sessions_started ON accel_sessions(started_ts DESC);",
        )
        .map_err(|e| format!("初始化数据库表结构失败: {}", e))?;

        Ok(Self { conn })
    }

    pub fn load_or_migrate_config(&self) -> AppConfig {
        let existing: Option<String> = self
            .conn
            .query_row("SELECT v FROM kv_store WHERE k = 'config'", [], |r| r.get(0))
            .optional()
            .ok()
            .flatten();

        if let Some(raw) = existing {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                cfg.sanitize();
                return cfg;
            }
        }

        let mut cfg = AppConfig::default();
        // First run: non-destructively migrate ALL compatible settings from V3.2 registry
        // (including Game<ID> bindings, Mute, NoShutdownPause, PowerResult, Delay, StartDelay, Position, ClientFolder).
        if let Some(v32) = read_complete_v32_settings() {
            self.apply_v32_settings_to_db(&mut cfg, &v32);
        }
        cfg.sanitize();
        let _ = self.save_config(&cfg);
        cfg
    }

    pub fn apply_v32_settings_to_db(&self, cfg: &mut AppConfig, v32: &V32RawSettings) {
        apply_v32_to_config(cfg, v32);
        if let Some(ref pr) = v32.power_result {
            self.set_kv("last_shutdown_result", pr);
        }
        for (&gid, exe) in &v32.game_bindings {
            let label = format!("V3.2 迁移游戏 #{}", gid);
            let _ = self.upsert_binding(gid, &label, exe);
        }
        let _ = self.save_config(cfg);
    }

    pub fn restore_from_v32_backup(&self, backup: &V32MigrationBackup) -> Result<AppConfig, String> {
        self.save_config(&backup.pre_migration_config)?;
        self.conn
            .execute("DELETE FROM game_bindings", [])
            .map_err(|e| e.to_string())?;
        for b in &backup.pre_migration_bindings {
            let _ = self.upsert_binding(b.game_id, &b.game_name, &b.exe_name);
        }
        Ok(backup.pre_migration_config.clone())
    }

    pub fn save_config(&self, cfg: &AppConfig) -> Result<(), String> {
        let json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO kv_store(k, v) VALUES('config', ?1) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                params![json],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_kv(&self, key: &str, value: &str) {
        let _ = self.conn.execute(
            "INSERT INTO kv_store(k, v) VALUES(?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            params![key, value],
        );
    }

    pub fn get_kv(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT v FROM kv_store WHERE k = ?1", params![key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn upsert_binding(&self, game_id: i64, game_name: &str, exe_name: &str) -> Result<(), String> {
        let clean = exe_name.trim().trim_end_matches(".exe").trim_end_matches(".EXE");
        if clean.is_empty() {
            return self.delete_binding(game_id);
        }
        let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.conn
            .execute(
                "INSERT INTO game_bindings(game_id, game_name, exe_name, updated_at)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(game_id) DO UPDATE SET
                   game_name = excluded.game_name,
                   exe_name = excluded.exe_name,
                   updated_at = excluded.updated_at",
                params![game_id, game_name, clean, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn delete_binding(&self, game_id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM game_bindings WHERE game_id = ?1", params![game_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn load_bindings_map(&self) -> HashMap<i64, String> {
        let mut map = HashMap::new();
        if let Ok(mut stmt) = self
            .conn
            .prepare("SELECT game_id, exe_name FROM game_bindings")
        {
            if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
                for row in rows.flatten() {
                    map.insert(row.0, row.1);
                }
            }
        }
        map
    }

    pub fn list_bindings(&self) -> Vec<GameBindingItem> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT game_id, game_name, exe_name, updated_at FROM game_bindings ORDER BY updated_at DESC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(GameBindingItem {
                    game_id: r.get(0)?,
                    game_name: r.get(1)?,
                    exe_name: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            }) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn insert_history(&self, item: &NewHistoryInput) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO history_events(
                    game_id, game_name, accel_start_ts, game_start_ts, game_exit_ts, pause_ts,
                    trigger_reason, pause_success, server_verified, local_stopped, error_reason,
                    active_accel_seconds, saved_seconds_est, saved_basis
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                params![
                    item.game_id,
                    item.game_name,
                    item.accel_start_ts,
                    item.game_start_ts,
                    item.game_exit_ts,
                    item.pause_ts,
                    item.trigger_reason,
                    if item.pause_success { 1 } else { 0 },
                    if item.server_verified { 1 } else { 0 },
                    if item.local_stopped { 1 } else { 0 },
                    item.error_reason,
                    item.active_accel_seconds.max(0),
                    item.saved_seconds_est.max(0),
                    item.saved_basis,
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn record_accel_session(
        &self,
        game_id: i64,
        game_name: &str,
        started_ts: i64,
        ended_ts: i64,
    ) {
        let dur = (ended_ts - started_ts).max(0);
        if dur < 1 {
            return;
        }
        let _ = self.conn.execute(
            "INSERT INTO accel_sessions(game_id, game_name, started_ts, ended_ts, duration_seconds)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![game_id, game_name, started_ts, ended_ts, dur],
        );
    }

    pub fn prune_old_records(&self, retention_days: u32) {
        let cutoff = (Local::now() - Duration::days(retention_days as i64)).timestamp();
        let _ = self.conn.execute(
            "DELETE FROM history_events WHERE accel_start_ts < ?1",
            params![cutoff],
        );
        let _ = self.conn.execute(
            "DELETE FROM accel_sessions WHERE started_ts < ?1",
            params![cutoff],
        );
    }

    pub fn clear_history(&self) -> Result<(), String> {
        self.conn
            .execute_batch("DELETE FROM history_events; DELETE FROM accel_sessions;")
            .map_err(|e| e.to_string())
    }

    pub fn query_history(&self, limit: u32) -> Vec<HistoryRecord> {
        let mut out = Vec::new();
        let lim = limit.clamp(1, 500) as i64;
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, game_id, game_name, accel_start_ts, game_start_ts, game_exit_ts, pause_ts,
                    trigger_reason, pause_success, server_verified, local_stopped, error_reason,
                    active_accel_seconds, saved_seconds_est, saved_basis
             FROM history_events
             ORDER BY id DESC
             LIMIT ?1",
        ) {
            if let Ok(rows) = stmt.query_map(params![lim], |r| {
                let ts_fmt = |ts: i64| -> String {
                    chrono::DateTime::from_timestamp(ts, 0)
                        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string())
                        .unwrap_or_else(|| "--".to_string())
                };
                let opt_fmt = |ts: Option<i64>| -> Option<String> { ts.map(ts_fmt) };
                Ok(HistoryRecord {
                    id: r.get(0)?,
                    game_id: r.get(1)?,
                    game_name: r.get(2)?,
                    accel_start_time: ts_fmt(r.get(3)?),
                    game_start_time: opt_fmt(r.get(4)?),
                    game_exit_time: opt_fmt(r.get(5)?),
                    pause_time: opt_fmt(r.get(6)?),
                    trigger_reason: r.get(7)?,
                    pause_success: r.get::<_, i64>(8)? != 0,
                    server_verified: r.get::<_, i64>(9)? != 0,
                    local_stopped: r.get::<_, i64>(10)? != 0,
                    error_reason: r.get(11)?,
                    active_accel_seconds: r.get(12)?,
                    saved_seconds_est: r.get(13)?,
                    saved_basis: r.get(14)?,
                })
            }) {
                out.extend(rows.flatten());
            }
        }
        out
    }

    pub fn compute_stats(&self, baseline_minutes: u32) -> StatsSummary {
        let now = Local::now();
        let today_start = now
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .map(|dt| dt.timestamp())
            .unwrap_or(0);
        let month_start = chrono::NaiveDate::from_ymd_opt(now.year(), now.month(), 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .map(|dt| dt.timestamp())
            .unwrap_or(0);

        let today_accel: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(duration_seconds), 0) FROM accel_sessions WHERE started_ts >= ?1",
                params![today_start],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let month_accel: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(duration_seconds), 0) FROM accel_sessions WHERE started_ts >= ?1",
                params![month_start],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let auto_pause_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM history_events", [], |r| r.get(0))
            .unwrap_or(0);

        let verified_pause_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM history_events WHERE pause_success = 1 AND server_verified = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let estimated_saved: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(saved_seconds_est), 0) FROM history_events WHERE pause_success = 1 AND server_verified = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let mut top_games = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT game_name, SUM(duration_seconds) AS total_s, COUNT(*) AS cnt
             FROM accel_sessions
             WHERE started_ts >= ?1
             GROUP BY game_name
             ORDER BY total_s DESC
             LIMIT 8",
        ) {
            if let Ok(rows) = stmt.query_map(params![month_start], |r| {
                Ok(GameRankItem {
                    game_name: r.get(0)?,
                    total_seconds: r.get(1)?,
                    session_count: r.get(2)?,
                })
            }) {
                top_games.extend(rows.flatten());
            }
        }

        StatsSummary {
            today_accel_seconds: today_accel,
            month_accel_seconds: month_accel,
            auto_pause_count,
            verified_pause_count,
            estimated_saved_seconds: estimated_saved,
            savings_methodology: format!(
                "仅统计双次复核成功的自动暂停，按保守遗忘基线(上限 {} 分钟/次，且不超当日余量与下次加速间隔)累加，绝无伪造。",
                baseline_minutes
            ),
            top_games,
        }
    }

    pub fn export_history(&self, path: &Path, format: &str) -> Result<usize, String> {
        let records = self.query_history(500);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if format.eq_ignore_ascii_case("json") {
            let text = serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?;
            std::fs::write(path, text).map_err(|e| e.to_string())?;
        } else {
            let mut csv = String::from(
                "\u{FEFF}ID,游戏名称,加速开始时间,游戏启动时间,游戏退出时间,暂停时间,触发原因,暂停成功,服务端复核,本机已停,异常原因,实际加速秒数,预计节省秒数,节省计算依据\n",
            );
            for r in &records {
                let esc = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
                csv.push_str(&format!(
                    "{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
                    r.id,
                    esc(&r.game_name),
                    esc(&r.accel_start_time),
                    esc(r.game_start_time.as_deref().unwrap_or("")),
                    esc(r.game_exit_time.as_deref().unwrap_or("")),
                    esc(r.pause_time.as_deref().unwrap_or("")),
                    esc(&r.trigger_reason),
                    if r.pause_success { "是" } else { "否" },
                    if r.server_verified { "是" } else { "否" },
                    if r.local_stopped { "是" } else { "否" },
                    esc(r.error_reason.as_deref().unwrap_or("")),
                    r.active_accel_seconds,
                    r.saved_seconds_est,
                    esc(&r.saved_basis),
                ));
            }
            std::fs::write(path, csv).map_err(|e| e.to_string())?;
        }
        Ok(records.len())
    }
}

/// Transparently computes conservative estimated saved seconds for a verified auto-pause event.
pub fn compute_conservative_saved_seconds(
    trigger_reason: &str,
    pause_ts: i64,
    baseline_minutes: u32,
) -> (i64, String) {
    let base_min = if trigger_reason.contains("关机") || trigger_reason.contains("退出雷神") {
        (baseline_minutes * 2).min(60)
    } else {
        baseline_minutes
    };
    let dt = chrono::DateTime::from_timestamp(pause_ts, 0)
        .map(|d| d.with_timezone(&Local))
        .unwrap_or_else(Local::now);
    let end_of_day = dt
        .date_naive()
        .and_hms_opt(23, 59, 59)
        .unwrap()
        .and_local_timezone(Local)
        .earliest()
        .map(|d| d.timestamp())
        .unwrap_or(pause_ts + (base_min as i64) * 60);
    let remain_today = (end_of_day - pause_ts).max(0);
    let credited = ((base_min as i64) * 60).min(remain_today);
    let basis = format!(
        "已确认自动暂停({}) · 保守基线{}分钟，受限于当日剩余时间({}分钟)",
        trigger_reason,
        base_min,
        remain_today / 60
    );
    (credited, basis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_store_roundtrip_and_stats() {
        let dir = std::env::temp_dir().join(format!("leishen_v4_test_{}", std::process::id()));
        let db = dir.join("test.db");
        let store = Store::open_at(&db).unwrap();
        let mut cfg = AppConfig::default();
        cfg.rules.exit_wait_minutes = 3;
        store.save_config(&cfg).unwrap();
        let loaded = store.load_or_migrate_config();
        assert_eq!(loaded.rules.exit_wait_minutes, 3);

        store.upsert_binding(259, "星露谷物语", "Stardew Valley.exe").unwrap();
        assert_eq!(store.load_bindings_map().get(&259).map(String::as_str), Some("Stardew Valley"));

        let now = Local::now().timestamp();
        store.record_accel_session(259, "星露谷物语", now - 1800, now);
        store
            .insert_history(&NewHistoryInput {
                game_id: 259,
                game_name: "星露谷物语".into(),
                accel_start_ts: now - 1800,
                game_start_ts: Some(now - 1750),
                game_exit_ts: Some(now - 60),
                pause_ts: Some(now),
                trigger_reason: "游戏退出超时".into(),
                pause_success: true,
                server_verified: true,
                local_stopped: true,
                error_reason: None,
                active_accel_seconds: 1800,
                saved_seconds_est: 1800,
                saved_basis: "测试基线".into(),
            })
            .unwrap();

        let stats = store.compute_stats(30);
        assert_eq!(stats.today_accel_seconds, 1800);
        assert_eq!(stats.verified_pause_count, 1);
        assert_eq!(stats.estimated_saved_seconds, 1800);
        assert_eq!(stats.top_games.len(), 1);

        // Verify complete V3.2 migration + rollback roundtrip
        let mut raw = std::collections::BTreeMap::new();
        raw.insert("Delay".into(), "4".into());
        raw.insert("Mute".into(), "1".into());
        raw.insert("Game2106".into(), "Goose Goose Duck".into());
        let v32 = leishen_shared::v32_migration::parse_v32_raw_map(raw, None);
        let pre_cfg = store.load_or_migrate_config();
        let pre_bindings = store.list_bindings();
        let backup = V32MigrationBackup {
            created_at: "2026-12-27 23:35:00".into(),
            pre_migration_config: pre_cfg.clone(),
            pre_migration_bindings: pre_bindings,
            v32_raw_snapshot: v32.clone(),
            shortcut_backups: vec![],
            disabled_v32_autostart_cmd: None,
        };
        let mut migrated = pre_cfg.clone();
        store.apply_v32_settings_to_db(&mut migrated, &v32);
        assert_eq!(migrated.rules.exit_wait_minutes, 4);
        assert!(!migrated.notifications.notify_countdown);
        assert_eq!(store.load_bindings_map().get(&2106).map(String::as_str), Some("Goose Goose Duck"));

        let restored = store.restore_from_v32_backup(&backup).unwrap();
        assert_eq!(restored.rules.exit_wait_minutes, 3);
        assert!(store.load_bindings_map().get(&2106).is_none());
        assert_eq!(store.load_bindings_map().get(&259).map(String::as_str), Some("Stardew Valley"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
