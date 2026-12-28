use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Local;
use serde::Serialize;

use crate::bufferbloat::compute_blip_score;
use crate::cli::csv_escape;
use crate::constants::{format_edge_node, iface_media_type, split_legacy_iface_vpn};
use crate::history::HistoryRow;

const MD_MASK: &str = "`******`";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
    Markdown,
}

impl ExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Csv => "CSV",
            ExportFormat::Json => "JSON",
            ExportFormat::Markdown => "Markdown",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Markdown => "md",
        }
    }

    pub fn from_extension(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "csv" => Some(ExportFormat::Csv),
            "json" => Some(ExportFormat::Json),
            "md" | "markdown" => Some(ExportFormat::Markdown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportScope {
    Selected,
    Visible,
    All,
}

impl ExportScope {
    pub fn label(self) -> &'static str {
        match self {
            ExportScope::Selected => "Selected",
            ExportScope::Visible => "Visible",
            ExportScope::All => "All",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportRow {
    pub id: i64,
    pub tested_at: String,
    pub ping_ms: f64,
    pub jitter_ms: Option<f64>,
    pub packet_loss_pct: Option<f64>,
    pub loss_source: Option<String>,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    pub down_mb: f64,
    pub up_mb: f64,
    pub blip_score: Option<String>,
    pub down_bloat_ms: Option<f64>,
    pub up_bloat_ms: Option<f64>,
    pub down_lat_ms: Option<f64>,
    pub down_lat_mean_ms: Option<f64>,
    pub down_lat_p95_ms: Option<f64>,
    pub down_lat_max_ms: Option<f64>,
    pub down_lat_jitter_ms: Option<f64>,
    pub up_lat_ms: Option<f64>,
    pub up_lat_mean_ms: Option<f64>,
    pub up_lat_p95_ms: Option<f64>,
    pub up_lat_max_ms: Option<f64>,
    pub up_lat_jitter_ms: Option<f64>,
    pub gw_idle_ms: Option<f64>,
    pub gw_down_ms: Option<f64>,
    pub gw_up_ms: Option<f64>,
    pub diagnosis: Option<String>,
    pub isp: Option<String>,
    pub location: Option<String>,
    pub ip: Option<String>,
    pub iface: Option<String>,
    pub vpn: Option<String>,
    pub edge: Option<String>,
    pub server: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ExportPayload {
    schema_version: u32,
    exported_at: String,
    privacy_mode: bool,
    count: usize,
    results: Vec<ExportRow>,
}

const CSV_HEADER: &str = "id,tested_at,ping_ms,jitter_ms,packet_loss_pct,loss_source,download_mbps,upload_mbps,down_mb,up_mb,blip_score,down_bloat_ms,up_bloat_ms,down_lat_ms,down_lat_mean_ms,down_lat_p95_ms,down_lat_max_ms,down_lat_jitter_ms,up_lat_ms,up_lat_mean_ms,up_lat_p95_ms,up_lat_max_ms,up_lat_jitter_ms,gw_idle_ms,gw_down_ms,gw_up_ms,diagnosis,isp,location,ip,iface,vpn,edge,server";

pub fn normalize_export_row(row: &HistoryRow, privacy: bool) -> ExportRow {
    let score_obj = compute_blip_score(
        row.ping_ms,
        row.down_latency_ms,
        row.up_latency_ms,
        row.down_lat_p95_ms,
        row.up_lat_p95_ms,
    );
    let blip_score = row
        .bufferbloat_grade
        .clone()
        .or_else(|| score_obj.as_ref().map(|b| b.grade.to_string()));
    let down_bloat_ms = score_obj.as_ref().and_then(|b| b.down_bloat_ms);
    let up_bloat_ms = score_obj.as_ref().and_then(|b| b.up_bloat_ms);

    let (ci, cv) = split_legacy_iface_vpn(&row.iface, &row.vpn);
    let (isp, location, ip, iface, vpn, edge, server) = if privacy {
        let media = iface_media_type(&ci);
        (
            None,
            None,
            None,
            if media.is_empty() { None } else { Some(media) },
            None,
            None,
            None,
        )
    } else {
        (
            Some(row.isp.clone()),
            Some(row.location.clone()),
            Some(row.ip.clone()),
            Some(ci),
            if cv.is_empty() { None } else { Some(cv) },
            Some(format_edge_node(&row.edge, false)),
            Some(row.server.clone()),
        )
    };

    ExportRow {
        id: row.id,
        tested_at: row.tested_at.clone(),
        ping_ms: row.ping_ms,
        jitter_ms: row.jitter_ms,
        packet_loss_pct: row.packet_loss_pct,
        loss_source: row.loss_source.clone(),
        download_mbps: row.download_mbps,
        upload_mbps: row.upload_mbps,
        down_mb: row.down_mb,
        up_mb: row.up_mb,
        blip_score,
        down_bloat_ms,
        up_bloat_ms,
        down_lat_ms: row.down_latency_ms,
        down_lat_mean_ms: row.down_lat_mean_ms,
        down_lat_p95_ms: row.down_lat_p95_ms,
        down_lat_max_ms: row.down_lat_max_ms,
        down_lat_jitter_ms: row.down_lat_jitter_ms,
        up_lat_ms: row.up_latency_ms,
        up_lat_mean_ms: row.up_lat_mean_ms,
        up_lat_p95_ms: row.up_lat_p95_ms,
        up_lat_max_ms: row.up_lat_max_ms,
        up_lat_jitter_ms: row.up_lat_jitter_ms,
        gw_idle_ms: row.gw_idle_ms,
        gw_down_ms: row.gw_down_ms,
        gw_up_ms: row.gw_up_ms,
        diagnosis: row.diagnosis.clone(),
        isp,
        location,
        ip,
        iface,
        vpn,
        edge,
        server,
    }
}

fn fmt_opt_f64(v: Option<f64>, prec: usize) -> String {
    v.map(|x| format!("{x:.prec$}")).unwrap_or_default()
}

fn render_csv(rows: &[ExportRow]) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    for r in rows {
        let line = format!(
            "{},{},{:.1},{},{},{},{:.2},{:.2},{:.1},{:.1},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.id,
            csv_escape(&r.tested_at),
            r.ping_ms,
            fmt_opt_f64(r.jitter_ms, 1),
            fmt_opt_f64(r.packet_loss_pct, 1),
            csv_escape(r.loss_source.as_deref().unwrap_or("")),
            r.download_mbps,
            r.upload_mbps,
            r.down_mb,
            r.up_mb,
            csv_escape(r.blip_score.as_deref().unwrap_or("")),
            fmt_opt_f64(r.down_bloat_ms, 1),
            fmt_opt_f64(r.up_bloat_ms, 1),
            fmt_opt_f64(r.down_lat_ms, 1),
            fmt_opt_f64(r.down_lat_mean_ms, 1),
            fmt_opt_f64(r.down_lat_p95_ms, 1),
            fmt_opt_f64(r.down_lat_max_ms, 1),
            fmt_opt_f64(r.down_lat_jitter_ms, 1),
            fmt_opt_f64(r.up_lat_ms, 1),
            fmt_opt_f64(r.up_lat_mean_ms, 1),
            fmt_opt_f64(r.up_lat_p95_ms, 1),
            fmt_opt_f64(r.up_lat_max_ms, 1),
            fmt_opt_f64(r.up_lat_jitter_ms, 1),
            fmt_opt_f64(r.gw_idle_ms, 1),
            fmt_opt_f64(r.gw_down_ms, 1),
            fmt_opt_f64(r.gw_up_ms, 1),
            csv_escape(r.diagnosis.as_deref().unwrap_or("")),
            csv_escape(r.isp.as_deref().unwrap_or("")),
            csv_escape(r.location.as_deref().unwrap_or("")),
            csv_escape(r.ip.as_deref().unwrap_or("")),
            csv_escape(r.iface.as_deref().unwrap_or("")),
            csv_escape(r.vpn.as_deref().unwrap_or("")),
            csv_escape(r.edge.as_deref().unwrap_or("")),
            csv_escape(r.server.as_deref().unwrap_or("")),
        );
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn render_json(rows: &[ExportRow], privacy: bool) -> String {
    let payload = ExportPayload {
        schema_version: 1,
        exported_at: Local::now().format("%Y-%m-%d %H:%M").to_string(),
        privacy_mode: privacy,
        count: rows.len(),
        results: rows.to_vec(),
    };
    let mut s = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    s.push('\n');
    s
}

fn md_escape(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn render_markdown(rows: &[ExportRow], privacy: bool) -> String {
    let mut out = String::new();
    let ts = Local::now().format("%Y-%m-%d %H:%M");
    let priv_label = if privacy { "ON" } else { "OFF" };
    out.push_str("# `blip` Speed Test Export\n\n");
    out.push_str(&format!(
        "- **Exported:** `{ts}` | **Runs:** `{}` | **Privacy:** `{priv_label}`\n\n",
        rows.len()
    ));
    out.push_str(
        "| # | Date | Ping | Jitter | Down | Up | Loss | Bloat ↓/↑ | Score | Hint | ISP & Edge |\n",
    );
    out.push_str(
        "| :---: | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- | :--- |\n",
    );
    for r in rows {
        let jit = r
            .jitter_ms
            .map(|j| format!("{j:.1} ms"))
            .unwrap_or_else(|| "—".to_string());
        let loss = r
            .packet_loss_pct
            .map(|l| format!("{l:.1}%"))
            .unwrap_or_else(|| "—".to_string());
        let bloat = match (r.down_bloat_ms, r.up_bloat_ms) {
            (Some(d), Some(u)) => format!("+{d:.0}/+{u:.0} ms"),
            (Some(d), None) => format!("+{d:.0}/—"),
            (None, Some(u)) => format!("—/+{u:.0}"),
            (None, None) => "—".to_string(),
        };
        let score = r.blip_score.as_deref().unwrap_or("—");
        let hint = match r.diagnosis.as_deref() {
            Some(d) if d.contains("Clean") => "Clean",
            Some(d) if d.contains("local") => "Local",
            Some(d) if d.contains("upstream") => "Upstream",
            Some(d) if d.contains("Mixed") => "Mixed",
            _ => "—",
        };
        let isp_str = r.isp.as_deref().unwrap_or(MD_MASK);
        let edge_str = r.edge.as_deref().unwrap_or(MD_MASK);
        let isp_edge = format!("{} · {}", md_escape(isp_str), md_escape(edge_str));
        out.push_str(&format!(
            "| {} | {} | {:.1} ms | {} | {:.2} Mbps | {:.2} Mbps | {} | {} | {} | {} | {} |\n",
            r.id,
            md_escape(&r.tested_at),
            r.ping_ms,
            jit,
            r.download_mbps,
            r.upload_mbps,
            loss,
            bloat,
            md_escape(score),
            hint,
            isp_edge,
        ));
    }
    out
}

pub fn render_export(rows: &[&HistoryRow], format: ExportFormat, privacy: bool) -> String {
    let normalized: Vec<ExportRow> = rows
        .iter()
        .map(|r| normalize_export_row(r, privacy))
        .collect();
    match format {
        ExportFormat::Csv => render_csv(&normalized),
        ExportFormat::Json => render_json(&normalized, privacy),
        ExportFormat::Markdown => render_markdown(&normalized, privacy),
    }
}

pub fn default_export_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_export_filename(
    scope: ExportScope,
    selected_id: Option<i64>,
    format: ExportFormat,
) -> String {
    let ts = Local::now().format("%Y%m%d-%H%M");
    let stem = match (scope, selected_id) {
        (ExportScope::Selected, Some(id)) => format!("blip-run-{id}-{ts}"),
        _ => format!("blip-history-{ts}"),
    };
    format!("{stem}.{}", format.extension())
}

pub fn default_export_path(
    scope: ExportScope,
    selected_id: Option<i64>,
    format: ExportFormat,
) -> PathBuf {
    default_export_dir().join(default_export_filename(scope, selected_id, format))
}

static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(unix)]
pub(crate) fn set_private_dir_permissions(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_dir() {
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn set_private_dir_permissions(_dir: &Path) {}

#[cfg(unix)]
pub(crate) fn set_private_file_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_file() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn set_private_file_permissions(_path: &Path) {}

pub(crate) fn ensure_private_blip_dir(dir: &Path) -> io::Result<()> {
    if !dir.as_os_str().is_empty() {
        fs::create_dir_all(dir)?;
        if dir == crate::config::blip_dir()
            || dir.file_name().and_then(|n| n.to_str()) == Some(".blip")
        {
            set_private_dir_permissions(dir);
        }
    }
    Ok(())
}

fn atomic_write_file_inner(path: &Path, content: &str, private: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if private {
                ensure_private_blip_dir(parent)?;
            } else {
                fs::create_dir_all(parent)?;
            }
        }
    }
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("blip-file");
    let pid = std::process::id();

    let (mut file, tmp_path) = {
        let mut created = None;
        for _ in 0..64 {
            let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = path.with_file_name(format!(".{base_name}.tmp.{pid}.{seq}"));
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            if private {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(f) => {
                    created = Some((f, candidate));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        created.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "failed to create unique temporary file",
            )
        })?
    };

    if let Err(e) = file
        .write_all(content.as_bytes())
        .and_then(|()| file.flush())
    {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    drop(file);

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

pub fn atomic_write_file(path: &Path, content: &str) -> io::Result<()> {
    atomic_write_file_inner(path, content, false)
}

pub(crate) fn atomic_write_private_file(path: &Path, content: &str) -> io::Result<()> {
    atomic_write_file_inner(path, content, true)
}
