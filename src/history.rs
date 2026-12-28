use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::Local;
use rusqlite::{params, Connection};

#[derive(Debug, Clone, Default)]
pub struct DelayMetrics {
    pub jitter_ms: Option<f64>,
    pub packet_loss_pct: Option<f64>,
    pub ping_min_ms: Option<f64>,
    pub ping_max_ms: Option<f64>,
    pub loss_source: Option<String>,
    pub down_latency_ms: Option<f64>,
    pub up_latency_ms: Option<f64>,
    #[allow(dead_code)]
    pub bufferbloat_grade: Option<String>,
    pub down_lat_mean_ms: Option<f64>,
    pub down_lat_p95_ms: Option<f64>,
    pub down_lat_max_ms: Option<f64>,
    pub down_lat_jitter_ms: Option<f64>,
    pub up_lat_mean_ms: Option<f64>,
    pub up_lat_p95_ms: Option<f64>,
    pub up_lat_max_ms: Option<f64>,
    pub up_lat_jitter_ms: Option<f64>,
    #[allow(dead_code)]
    pub gw_idle_ms: Option<f64>,
    #[allow(dead_code)]
    pub gw_down_ms: Option<f64>,
    #[allow(dead_code)]
    pub gw_up_ms: Option<f64>,
    pub diagnosis: Option<String>,
}

fn round1_opt(v: Option<f64>) -> Option<f64> {
    v.map(|x| (x * 10.0).round() / 10.0)
}

#[derive(Debug, Clone)]
pub struct HistoryRow {
    pub id: i64,
    pub tested_at: String,
    pub ping_ms: f64,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    pub isp: String,
    pub location: String,
    pub ip: String,
    pub iface: String,
    pub vpn: String,
    pub down_mb: f64,
    pub up_mb: f64,
    pub edge: String,
    pub server: String,
    pub jitter_ms: Option<f64>,
    pub packet_loss_pct: Option<f64>,
    pub ping_min_ms: Option<f64>,
    pub ping_max_ms: Option<f64>,
    pub loss_source: Option<String>,
    pub down_latency_ms: Option<f64>,
    pub up_latency_ms: Option<f64>,
    #[allow(dead_code)]
    pub bufferbloat_grade: Option<String>,
    pub down_lat_mean_ms: Option<f64>,
    pub down_lat_p95_ms: Option<f64>,
    pub down_lat_max_ms: Option<f64>,
    pub down_lat_jitter_ms: Option<f64>,
    pub up_lat_mean_ms: Option<f64>,
    pub up_lat_p95_ms: Option<f64>,
    pub up_lat_max_ms: Option<f64>,
    pub up_lat_jitter_ms: Option<f64>,
    #[allow(dead_code)]
    pub gw_idle_ms: Option<f64>,
    #[allow(dead_code)]
    pub gw_down_ms: Option<f64>,
    #[allow(dead_code)]
    pub gw_up_ms: Option<f64>,
    pub diagnosis: Option<String>,
}

#[derive(Clone)]
pub struct HistoryStore {
    conn: Arc<Mutex<Connection>>,
}

impl HistoryStore {
    pub fn open(db_path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let path = db_path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            let _ = crate::export::ensure_private_blip_dir(parent);
        }
        let conn = Connection::open(&path)?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        crate::export::set_private_file_permissions(&path);
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            crate::export::set_private_file_permissions(
                &path.with_file_name(format!("{name}-wal")),
            );
            crate::export::set_private_file_permissions(
                &path.with_file_name(format!("{name}-shm")),
            );
        }
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.init_and_migrate()?;
        Ok(store)
    }

    fn init_and_migrate(&self) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS results (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tested_at TEXT NOT NULL,
                ping_ms REAL NOT NULL,
                download_mbps REAL NOT NULL,
                upload_mbps REAL NOT NULL,
                isp TEXT DEFAULT 'Unknown',
                location TEXT DEFAULT 'Unknown',
                ip TEXT DEFAULT '',
                iface TEXT DEFAULT 'Unknown',
                vpn TEXT DEFAULT '',
                down_mb REAL DEFAULT 25.0,
                up_mb REAL DEFAULT 10.0,
                edge TEXT DEFAULT '--',
                server TEXT DEFAULT 'cloudflare',
                jitter_ms REAL,
                packet_loss_pct REAL,
                ping_min_ms REAL,
                ping_max_ms REAL,
                loss_source TEXT,
                down_latency_ms REAL,
                up_latency_ms REAL,
                bufferbloat_grade TEXT,
                down_lat_mean_ms REAL,
                down_lat_p95_ms REAL,
                down_lat_max_ms REAL,
                down_lat_jitter_ms REAL,
                up_lat_mean_ms REAL,
                up_lat_p95_ms REAL,
                up_lat_max_ms REAL,
                up_lat_jitter_ms REAL,
                gw_idle_ms REAL,
                gw_down_ms REAL,
                gw_up_ms REAL,
                diagnosis TEXT
            );
            CREATE TABLE IF NOT EXISTS preferences (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )?;

        let mut existing = HashSet::new();
        {
            let mut stmt = conn.prepare("PRAGMA table_info(results)")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for col in rows.flatten() {
                existing.insert(col);
            }
        }

        let migrations = [
            (
                "isp",
                "ALTER TABLE results ADD COLUMN isp TEXT DEFAULT 'Unknown'",
            ),
            (
                "location",
                "ALTER TABLE results ADD COLUMN location TEXT DEFAULT 'Unknown'",
            ),
            ("ip", "ALTER TABLE results ADD COLUMN ip TEXT DEFAULT ''"),
            (
                "iface",
                "ALTER TABLE results ADD COLUMN iface TEXT DEFAULT 'Unknown'",
            ),
            ("vpn", "ALTER TABLE results ADD COLUMN vpn TEXT DEFAULT ''"),
            (
                "down_mb",
                "ALTER TABLE results ADD COLUMN down_mb REAL DEFAULT 25.0",
            ),
            (
                "up_mb",
                "ALTER TABLE results ADD COLUMN up_mb REAL DEFAULT 10.0",
            ),
            (
                "edge",
                "ALTER TABLE results ADD COLUMN edge TEXT DEFAULT '--'",
            ),
            (
                "server",
                "ALTER TABLE results ADD COLUMN server TEXT DEFAULT 'cloudflare'",
            ),
            ("jitter_ms", "ALTER TABLE results ADD COLUMN jitter_ms REAL"),
            (
                "packet_loss_pct",
                "ALTER TABLE results ADD COLUMN packet_loss_pct REAL",
            ),
            (
                "ping_min_ms",
                "ALTER TABLE results ADD COLUMN ping_min_ms REAL",
            ),
            (
                "ping_max_ms",
                "ALTER TABLE results ADD COLUMN ping_max_ms REAL",
            ),
            (
                "loss_source",
                "ALTER TABLE results ADD COLUMN loss_source TEXT",
            ),
            (
                "down_latency_ms",
                "ALTER TABLE results ADD COLUMN down_latency_ms REAL",
            ),
            (
                "up_latency_ms",
                "ALTER TABLE results ADD COLUMN up_latency_ms REAL",
            ),
            (
                "bufferbloat_grade",
                "ALTER TABLE results ADD COLUMN bufferbloat_grade TEXT",
            ),
            (
                "down_lat_mean_ms",
                "ALTER TABLE results ADD COLUMN down_lat_mean_ms REAL",
            ),
            (
                "down_lat_p95_ms",
                "ALTER TABLE results ADD COLUMN down_lat_p95_ms REAL",
            ),
            (
                "down_lat_max_ms",
                "ALTER TABLE results ADD COLUMN down_lat_max_ms REAL",
            ),
            (
                "down_lat_jitter_ms",
                "ALTER TABLE results ADD COLUMN down_lat_jitter_ms REAL",
            ),
            (
                "up_lat_mean_ms",
                "ALTER TABLE results ADD COLUMN up_lat_mean_ms REAL",
            ),
            (
                "up_lat_p95_ms",
                "ALTER TABLE results ADD COLUMN up_lat_p95_ms REAL",
            ),
            (
                "up_lat_max_ms",
                "ALTER TABLE results ADD COLUMN up_lat_max_ms REAL",
            ),
            (
                "up_lat_jitter_ms",
                "ALTER TABLE results ADD COLUMN up_lat_jitter_ms REAL",
            ),
            (
                "gw_idle_ms",
                "ALTER TABLE results ADD COLUMN gw_idle_ms REAL",
            ),
            (
                "gw_down_ms",
                "ALTER TABLE results ADD COLUMN gw_down_ms REAL",
            ),
            ("gw_up_ms", "ALTER TABLE results ADD COLUMN gw_up_ms REAL"),
            ("diagnosis", "ALTER TABLE results ADD COLUMN diagnosis TEXT"),
        ];

        for (col, ddl) in migrations {
            if !existing.contains(col) {
                conn.execute(ddl, [])?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn save(
        &self,
        ping_ms: f64,
        down_mbps: f64,
        up_mbps: f64,
        isp: &str,
        location: &str,
        ip: &str,
        iface: &str,
        vpn: &str,
        down_mb: f64,
        up_mb: f64,
        edge: &str,
        server: &str,
    ) -> rusqlite::Result<()> {
        self.save_with_metrics(
            ping_ms,
            down_mbps,
            up_mbps,
            isp,
            location,
            ip,
            iface,
            vpn,
            down_mb,
            up_mb,
            edge,
            server,
            &DelayMetrics::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_with_metrics(
        &self,
        ping_ms: f64,
        down_mbps: f64,
        up_mbps: f64,
        isp: &str,
        location: &str,
        ip: &str,
        iface: &str,
        vpn: &str,
        down_mb: f64,
        up_mb: f64,
        edge: &str,
        server: &str,
        metrics: &DelayMetrics,
    ) -> rusqlite::Result<()> {
        let tested_at = Local::now().format("%Y-%m-%d %H:%M").to_string();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO results (
                tested_at, ping_ms, download_mbps, upload_mbps,
                isp, location, ip, iface, vpn, down_mb, up_mb, edge, server,
                jitter_ms, packet_loss_pct, ping_min_ms, ping_max_ms,
                loss_source, down_latency_ms, up_latency_ms,
                bufferbloat_grade, down_lat_mean_ms, down_lat_p95_ms, down_lat_max_ms, down_lat_jitter_ms,
                up_lat_mean_ms, up_lat_p95_ms, up_lat_max_ms, up_lat_jitter_ms,
                gw_idle_ms, gw_down_ms, gw_up_ms, diagnosis
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33)",
            params![
                tested_at,
                (ping_ms * 10.0).round() / 10.0,
                (down_mbps * 100.0).round() / 100.0,
                (up_mbps * 100.0).round() / 100.0,
                if isp.is_empty() { "Unknown" } else { isp },
                if location.is_empty() {
                    "Unknown"
                } else {
                    location
                },
                ip,
                if iface.is_empty() { "Unknown" } else { iface },
                vpn,
                (down_mb * 10.0).round() / 10.0,
                (up_mb * 10.0).round() / 10.0,
                if edge.is_empty() { "--" } else { edge },
                if server.is_empty() {
                    "cloudflare"
                } else {
                    server
                },
                round1_opt(metrics.jitter_ms),
                round1_opt(metrics.packet_loss_pct),
                round1_opt(metrics.ping_min_ms),
                round1_opt(metrics.ping_max_ms),
                metrics.loss_source.as_deref(),
                round1_opt(metrics.down_latency_ms),
                round1_opt(metrics.up_latency_ms),
                metrics.bufferbloat_grade.as_deref(),
                round1_opt(metrics.down_lat_mean_ms),
                round1_opt(metrics.down_lat_p95_ms),
                round1_opt(metrics.down_lat_max_ms),
                round1_opt(metrics.down_lat_jitter_ms),
                round1_opt(metrics.up_lat_mean_ms),
                round1_opt(metrics.up_lat_p95_ms),
                round1_opt(metrics.up_lat_max_ms),
                round1_opt(metrics.up_lat_jitter_ms),
                round1_opt(metrics.gw_idle_ms),
                round1_opt(metrics.gw_down_ms),
                round1_opt(metrics.gw_up_ms),
                metrics.diagnosis.as_deref(),
            ],
        )?;
        Ok(())
    }

    pub fn fetch_all(&self) -> rusqlite::Result<Vec<HistoryRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, tested_at, ping_ms, download_mbps, upload_mbps,
                    COALESCE(isp, 'Unknown'), COALESCE(location, 'Unknown'),
                    COALESCE(ip, ''), COALESCE(iface, 'Unknown'),
                    COALESCE(vpn, ''), COALESCE(down_mb, 25.0),
                    COALESCE(up_mb, 10.0), COALESCE(edge, '--'),
                    COALESCE(server, 'cloudflare'),
                    jitter_ms, packet_loss_pct, ping_min_ms, ping_max_ms,
                    loss_source, down_latency_ms, up_latency_ms,
                    bufferbloat_grade, down_lat_mean_ms, down_lat_p95_ms, down_lat_max_ms, down_lat_jitter_ms,
                    up_lat_mean_ms, up_lat_p95_ms, up_lat_max_ms, up_lat_jitter_ms,
                    gw_idle_ms, gw_down_ms, gw_up_ms, diagnosis
             FROM results
             ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(HistoryRow {
                id: row.get(0)?,
                tested_at: row.get(1)?,
                ping_ms: row.get(2)?,
                download_mbps: row.get(3)?,
                upload_mbps: row.get(4)?,
                isp: row.get(5)?,
                location: row.get(6)?,
                ip: row.get(7)?,
                iface: row.get(8)?,
                vpn: row.get(9)?,
                down_mb: row.get(10)?,
                up_mb: row.get(11)?,
                edge: row.get(12)?,
                server: row.get(13)?,
                jitter_ms: row.get(14)?,
                packet_loss_pct: row.get(15)?,
                ping_min_ms: row.get(16)?,
                ping_max_ms: row.get(17)?,
                loss_source: row.get(18)?,
                down_latency_ms: row.get(19)?,
                up_latency_ms: row.get(20)?,
                bufferbloat_grade: row.get(21)?,
                down_lat_mean_ms: row.get(22)?,
                down_lat_p95_ms: row.get(23)?,
                down_lat_max_ms: row.get(24)?,
                down_lat_jitter_ms: row.get(25)?,
                up_lat_mean_ms: row.get(26)?,
                up_lat_p95_ms: row.get(27)?,
                up_lat_max_ms: row.get(28)?,
                up_lat_jitter_ms: row.get(29)?,
                gw_idle_ms: row.get(30)?,
                gw_down_ms: row.get(31)?,
                gw_up_ms: row.get(32)?,
                diagnosis: row.get(33)?,
            })
        })?;
        rows.collect()
    }

    pub fn delete(&self, row_id: i64) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM results WHERE id = ?1", params![row_id])?;
        Ok(())
    }

    pub fn count(&self) -> rusqlite::Result<usize> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM results", [], |r| r.get(0))?;
        Ok(count.max(0) as usize)
    }

    pub fn get_pref(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT value FROM preferences WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .ok()
    }

    pub fn set_pref(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO preferences (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}
