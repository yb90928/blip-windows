use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::constants::terminal_supports_unicode;
use crate::theme::{normalize_theme_name, THEME_ORDER};

pub const BLIP_HOME_ENV: &str = "BLIP_HOME";
pub const CONFIG_ENV: &str = "BLIP_CONFIG";
pub const THEME_ENV: &str = "BLIP_THEME";
pub const SERVER_TOKEN_ENV: &str = "BLIP_SERVER_TOKEN";
pub const CONFIG_KEYS: [&str; 16] = [
    "size",
    "duration",
    "streams",
    "max_bytes",
    "plan_down_mbps",
    "plan_up_mbps",
    "privacy",
    "color",
    "unicode",
    "db",
    "ca_cert",
    "update_interval",
    "theme",
    "server",
    "country",
    "servers",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomServerEntry {
    pub id: Option<String>,
    pub name: String,
    pub country: String,
    pub location: Option<String>,
    pub kind: Option<String>,
    pub url: Option<String>,
    pub ping_url: Option<String>,
    pub down_url: Option<String>,
    pub up_url: Option<String>,
    pub token: Option<String>,
    pub capacity: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigData {
    pub size: Option<u32>,
    pub duration: Option<u64>,
    pub streams: Option<usize>,
    pub max_bytes: Option<u64>,
    pub plan_down_mbps: Option<f64>,
    pub plan_up_mbps: Option<f64>,
    pub privacy: Option<bool>,
    pub color: Option<bool>,
    pub unicode: Option<bool>,
    pub db: Option<String>,
    pub ca_cert: Option<String>,
    pub update_interval: Option<String>,
    pub theme: Option<String>,
    pub server: Option<String>,
    pub country: Option<String>,
    pub servers: Vec<CustomServerEntry>,
}

#[derive(Debug, Clone)]
pub struct ResolvedSettings {
    pub size: u32,
    pub duration: Option<u64>,
    pub streams: Option<usize>,
    pub max_bytes: Option<u64>,
    pub plan_down_mbps: Option<f64>,
    pub plan_up_mbps: Option<f64>,
    pub db: PathBuf,
    pub ca_cert: Option<PathBuf>,
    pub privacy: bool,
    pub no_color: bool,
    pub unicode: bool,
    pub theme: String,
    pub server: Option<String>,
    pub country: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    pub size: Option<u32>,
    pub duration: Option<u64>,
    pub streams: Option<usize>,
    pub max_bytes: Option<u64>,
    pub plan_down_mbps: Option<f64>,
    pub plan_up_mbps: Option<f64>,
    pub db: Option<PathBuf>,
    pub ca_cert: Option<PathBuf>,
    pub privacy: Option<bool>,
    pub no_color: Option<bool>,
    pub unicode: Option<bool>,
    pub theme: Option<String>,
    pub server: Option<String>,
    pub country: Option<String>,
}

pub fn blip_dir() -> PathBuf {
    if let Some(raw) = std::env::var_os(BLIP_HOME_ENV) {
        let s = raw.to_string_lossy();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".blip")
}

pub fn default_db_path() -> PathBuf {
    blip_dir().join("history.db")
}

pub fn config_path() -> PathBuf {
    if let Ok(raw) = std::env::var(CONFIG_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }
    blip_dir().join("config.json")
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let rest = raw.strip_prefix("~/");
    #[cfg(windows)]
    let rest = rest.or_else(|| raw.strip_prefix("~\\"));
    if let Some(rest) = rest {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    } else if raw == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    PathBuf::from(raw)
}

pub fn load_config(path: Option<&Path>) -> (ConfigData, Vec<String>) {
    let target = path.map(|p| p.to_path_buf()).unwrap_or_else(config_path);

    let raw = match std::fs::read_to_string(&target) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (ConfigData::default(), vec![])
        }
        Err(e) => {
            return (
                ConfigData::default(),
                vec![format!("could not read {}: {e}", target.display())],
            )
        }
    };

    let data: Value = match serde_json::from_str(raw.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            return (
                ConfigData::default(),
                vec![format!("{} is not valid JSON: {e}", target.display())],
            )
        }
    };

    let Some(obj) = data.as_object() else {
        return (
            ConfigData::default(),
            vec![format!("{} must contain a JSON object", target.display())],
        );
    };

    let mut settings = ConfigData::default();
    let mut issues = Vec::new();

    for (key, value) in obj {
        if !CONFIG_KEYS.contains(&key.as_str()) {
            issues.push(format!("unknown key '{key}'"));
            continue;
        }
        match key.as_str() {
            "size" => {
                if let Some(n) = value.as_u64() {
                    if matches!(n, 25 | 50 | 100) {
                        settings.size = Some(n as u32);
                    } else {
                        issues.push("size must be 25, 50, or 100".to_string());
                    }
                } else {
                    issues.push("size must be 25, 50, or 100".to_string());
                }
            }
            "duration" => {
                if let Some(n) = value.as_u64() {
                    if (2..=60).contains(&n) {
                        settings.duration = Some(n);
                    } else {
                        issues.push("duration must be an integer between 2 and 60".to_string());
                    }
                } else {
                    issues.push("duration must be an integer between 2 and 60".to_string());
                }
            }
            "streams" => {
                if let Some(n) = value.as_u64() {
                    if (1..=16).contains(&n) {
                        settings.streams = Some(n as usize);
                    } else {
                        issues.push("streams must be an integer between 1 and 16".to_string());
                    }
                } else if value
                    .as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("auto"))
                {
                    settings.streams = None;
                } else {
                    issues
                        .push("streams must be 'auto' or an integer between 1 and 16".to_string());
                }
            }
            "max_bytes" => {
                if let Some(n) = value.as_u64() {
                    if (10..=10_000).contains(&n) {
                        settings.max_bytes = Some(n);
                    } else {
                        issues.push("max_bytes (MB) must be between 10 and 10000".to_string());
                    }
                } else {
                    issues
                        .push("max_bytes (MB) must be an integer between 10 and 10000".to_string());
                }
            }
            "plan_down_mbps" => {
                if let Some(n) = value.as_f64() {
                    if n.is_finite() && (0.5..=100_000.0).contains(&n) {
                        settings.plan_down_mbps = Some(n);
                    } else {
                        issues.push("plan_down_mbps must be between 0.5 and 100000".to_string());
                    }
                } else {
                    issues
                        .push("plan_down_mbps must be a number between 0.5 and 100000".to_string());
                }
            }
            "plan_up_mbps" => {
                if let Some(n) = value.as_f64() {
                    if n.is_finite() && (0.5..=100_000.0).contains(&n) {
                        settings.plan_up_mbps = Some(n);
                    } else {
                        issues.push("plan_up_mbps must be between 0.5 and 100000".to_string());
                    }
                } else {
                    issues.push("plan_up_mbps must be a number between 0.5 and 100000".to_string());
                }
            }
            "privacy" => match value.as_bool() {
                Some(b) => settings.privacy = Some(b),
                None => issues.push("privacy must be true or false".to_string()),
            },
            "color" => match value.as_bool() {
                Some(b) => settings.color = Some(b),
                None => issues.push("color must be true or false".to_string()),
            },
            "unicode" => match value.as_bool() {
                Some(b) => settings.unicode = Some(b),
                None => issues.push("unicode must be true or false".to_string()),
            },
            "db" => match value.as_str() {
                Some(s) if !s.trim().is_empty() => settings.db = Some(s.trim().to_string()),
                _ => issues.push("db must be a non-empty path string".to_string()),
            },
            "ca_cert" => match value.as_str() {
                Some(s) if !s.trim().is_empty() => settings.ca_cert = Some(s.trim().to_string()),
                _ => issues.push("ca_cert must be a non-empty path string".to_string()),
            },
            "server" => match value.as_str() {
                Some(s) if !s.trim().is_empty() => settings.server = Some(s.trim().to_string()),
                _ => issues.push("server must be a non-empty string".to_string()),
            },
            "country" => match value.as_str() {
                Some(s) if !s.trim().is_empty() => settings.country = Some(s.trim().to_string()),
                _ => issues.push("country must be a non-empty country code or name".to_string()),
            },
            "servers" => match value.as_array() {
                Some(arr) => {
                    for (idx, item) in arr.iter().enumerate() {
                        match parse_custom_server_entry(item, idx) {
                            Ok(entry) => settings.servers.push(entry),
                            Err(msg) => issues.push(msg),
                        }
                    }
                }
                None => issues.push("servers must be a JSON array".to_string()),
            },
            "update_interval" => {
                if let Some(n) = value.as_i64() {
                    if n >= 0 {
                        settings.update_interval = Some(n.to_string());
                    } else {
                        issues
                            .push("update_interval must be seconds or 30s/15m/24h/7d".to_string());
                    }
                } else if let Some(s) = value.as_str() {
                    let norm = s.trim().to_lowercase();
                    if is_valid_interval_str(&norm) {
                        settings.update_interval = Some(norm);
                    } else {
                        issues
                            .push("update_interval must be seconds or 30s/15m/24h/7d".to_string());
                    }
                } else {
                    issues.push("update_interval must be seconds or 30s/15m/24h/7d".to_string());
                }
            }
            "theme" => match value.as_str() {
                Some(s) if THEME_ORDER.contains(&s.trim().to_lowercase().as_str()) => {
                    settings.theme = Some(s.trim().to_lowercase());
                }
                _ => issues.push(format!("theme must be one of {}", THEME_ORDER.join(", "))),
            },
            _ => {}
        }
    }

    (settings, issues)
}

fn is_valid_interval_str(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    let last = *bytes.last().unwrap();
    let digits = if matches!(last, b's' | b'm' | b'h' | b'd') {
        s[..s.len() - 1].trim()
    } else {
        s
    };
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

pub fn resolve_settings(cli: &CliOverrides, config: &ConfigData) -> ResolvedSettings {
    let use_unicode = if let Some(u) = cli.unicode {
        u
    } else if env_truthy("BLIP_NO_UNICODE") {
        false
    } else if let Some(u) = config.unicode {
        u
    } else {
        terminal_supports_unicode()
    };

    let env_theme = std::env::var(THEME_ENV)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let theme = if let Some(ref t) = cli.theme {
        normalize_theme_name(t).to_string()
    } else if THEME_ORDER.contains(&env_theme.as_str()) {
        env_theme
    } else if let Some(ref t) = config.theme {
        normalize_theme_name(t).to_string()
    } else {
        "default".to_string()
    };

    let size = cli.size.or(config.size).unwrap_or(50);
    let duration = cli
        .duration
        .or_else(|| env_u64("BLIP_DURATION", 2, 60))
        .or(config.duration);
    let streams = cli
        .streams
        .or_else(|| env_u64("BLIP_STREAMS", 1, 16).map(|v| v as usize))
        .or(config.streams);
    let max_bytes = cli
        .max_bytes
        .or_else(|| env_u64("BLIP_MAX_BYTES", 10, 10_000))
        .or(config.max_bytes);
    let plan_down_mbps = cli.plan_down_mbps.or(config.plan_down_mbps);
    let plan_up_mbps = cli.plan_up_mbps.or(config.plan_up_mbps);
    let db = cli
        .db
        .clone()
        .or_else(|| config.db.as_deref().map(expand_tilde))
        .unwrap_or_else(default_db_path);
    let ca_cert = cli
        .ca_cert
        .clone()
        .or_else(|| env_non_empty_path(crate::tls::CA_CERT_ENV))
        .or_else(|| env_non_empty_path(crate::tls::SSL_CERT_FILE_ENV))
        .or_else(|| config.ca_cert.as_deref().map(expand_tilde));
    let privacy = cli.privacy.or(config.privacy).unwrap_or(false);
    let no_color = cli
        .no_color
        .unwrap_or_else(|| !config.color.unwrap_or(true));

    let server = cli.server.clone().or_else(|| config.server.clone());
    let country = cli.country.clone().or_else(|| config.country.clone());

    ResolvedSettings {
        size,
        duration,
        streams,
        max_bytes,
        plan_down_mbps,
        plan_up_mbps,
        db,
        ca_cert,
        privacy,
        no_color,
        unicode: use_unicode,
        theme,
        server,
        country,
    }
}

fn env_non_empty_path(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| expand_tilde(&s))
}

fn env_u64(key: &str, min: u64, max: u64) -> Option<u64> {
    std::env::var(key)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| (min..=max).contains(&v))
}

pub fn env_truthy(key: &str) -> bool {
    matches!(
        std::env::var(key)
            .unwrap_or_default()
            .trim()
            .to_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_http_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

fn opt_non_empty_str(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_custom_server_entry(value: &Value, idx: usize) -> Result<CustomServerEntry, String> {
    let Some(obj) = value.as_object() else {
        return Err(format!("servers[{idx}] must be a JSON object"));
    };
    let name = opt_non_empty_str(obj, "name")
        .ok_or_else(|| format!("servers[{idx}].name must be a non-empty string"))?;
    let country = opt_non_empty_str(obj, "country").unwrap_or_else(|| "CUSTOM".to_string());
    let id = opt_non_empty_str(obj, "id");
    let location = opt_non_empty_str(obj, "location");
    let kind = opt_non_empty_str(obj, "type").map(|t| t.to_ascii_lowercase());
    if let Some(ref k) = kind {
        if !matches!(k.as_str(), "http" | "statichttp" | "librespeed" | "blip") {
            return Err(format!(
                "servers[{idx}].type must be 'librespeed', 'http', or 'blip'"
            ));
        }
    }

    let url = opt_non_empty_str(obj, "url");
    let ping_url = opt_non_empty_str(obj, "ping_url");
    let down_url = opt_non_empty_str(obj, "down_url");
    let up_url = opt_non_empty_str(obj, "up_url");
    let token = opt_non_empty_str(obj, "token");
    let capacity = opt_non_empty_str(obj, "capacity");

    for (field, val) in [
        ("url", &url),
        ("ping_url", &ping_url),
        ("down_url", &down_url),
        ("up_url", &up_url),
    ] {
        if let Some(u) = val {
            if !is_http_url(u) {
                return Err(format!(
                    "servers[{idx}].{field} must start with https:// or http://"
                ));
            }
        }
    }

    if url.is_none() && down_url.is_none() {
        return Err(format!(
            "servers[{idx}] requires either 'url' or 'down_url'"
        ));
    }

    Ok(CustomServerEntry {
        id,
        name,
        country,
        location,
        kind,
        url,
        ping_url,
        down_url,
        up_url,
        token,
        capacity,
    })
}

fn custom_server_to_json(entry: &CustomServerEntry) -> Value {
    let mut obj = serde_json::Map::new();
    if let Some(ref id) = entry.id {
        if !id.trim().is_empty() {
            obj.insert("id".to_string(), Value::String(id.trim().to_string()));
        }
    }
    obj.insert(
        "name".to_string(),
        Value::String(entry.name.trim().to_string()),
    );
    if !entry.country.trim().is_empty() {
        obj.insert(
            "country".to_string(),
            Value::String(entry.country.trim().to_string()),
        );
    }
    if let Some(ref loc) = entry.location {
        if !loc.trim().is_empty() {
            obj.insert(
                "location".to_string(),
                Value::String(loc.trim().to_string()),
            );
        }
    }
    if let Some(ref k) = entry.kind {
        if !k.trim().is_empty() && !k.eq_ignore_ascii_case("auto") {
            obj.insert(
                "type".to_string(),
                Value::String(k.trim().to_ascii_lowercase()),
            );
        }
    }
    if let Some(ref u) = entry.url {
        obj.insert("url".to_string(), Value::String(u.trim().to_string()));
    }
    if let Some(ref p) = entry.ping_url {
        obj.insert("ping_url".to_string(), Value::String(p.trim().to_string()));
    }
    if let Some(ref d) = entry.down_url {
        obj.insert("down_url".to_string(), Value::String(d.trim().to_string()));
    }
    if let Some(ref up) = entry.up_url {
        obj.insert("up_url".to_string(), Value::String(up.trim().to_string()));
    }
    if let Some(ref tok) = entry.token {
        if !tok.trim().is_empty() {
            obj.insert("token".to_string(), Value::String(tok.trim().to_string()));
        }
    }
    if let Some(ref cap) = entry.capacity {
        if !cap.trim().is_empty() {
            obj.insert(
                "capacity".to_string(),
                Value::String(cap.trim().to_string()),
            );
        }
    }
    Value::Object(obj)
}

/// Atomically persist the `servers` array inside `~/.blip/config.json` (preserving all other keys).
pub fn save_custom_servers(
    path: Option<&Path>,
    servers: &[CustomServerEntry],
) -> Result<PathBuf, String> {
    let dest = path.map(Path::to_path_buf).unwrap_or_else(config_path);
    let mut root = if dest.exists() {
        let raw = std::fs::read_to_string(&dest)
            .map_err(|e| format!("could not read {}: {e}", dest.display()))?;
        if raw.trim().is_empty() {
            serde_json::Map::new()
        } else {
            let parsed: Value =
                serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| {
                    format!(
                        "{} contains invalid JSON ({e}); refusing to overwrite",
                        dest.display()
                    )
                })?;
            parsed
                .as_object()
                .cloned()
                .ok_or_else(|| format!("{} must be a JSON object", dest.display()))?
        }
    } else {
        serde_json::Map::new()
    };

    if servers.is_empty() {
        root.remove("servers");
    } else {
        let arr: Vec<Value> = servers.iter().map(custom_server_to_json).collect();
        root.insert("servers".to_string(), Value::Array(arr));
    }

    let pretty = serde_json::to_string_pretty(&Value::Object(root))
        .map_err(|e| format!("failed to serialize config JSON: {e}"))?
        + "\n";
    crate::export::atomic_write_private_file(&dest, &pretty)
        .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    Ok(dest)
}

/// Add or update a custom server entry in `~/.blip/config.json` atomically.
pub fn upsert_custom_server(
    path: Option<&Path>,
    entry: CustomServerEntry,
) -> Result<(PathBuf, Vec<CustomServerEntry>), String> {
    if entry.name.trim().is_empty() {
        return Err("server name must not be empty".to_string());
    }
    let primary = entry
        .down_url
        .as_deref()
        .or(entry.url.as_deref())
        .unwrap_or("");
    if !is_http_url(primary) {
        return Err("server URL must start with https:// or http://".to_string());
    }
    for (field, val) in [
        ("url", &entry.url),
        ("ping_url", &entry.ping_url),
        ("down_url", &entry.down_url),
        ("up_url", &entry.up_url),
    ] {
        if let Some(u) = val {
            if !is_http_url(u) {
                return Err(format!("{field} must start with https:// or http://"));
            }
        }
    }
    let (cfg, _) = load_config(path);
    let mut servers = cfg.servers;
    let target_specs = crate::servers::custom_entries_to_specs(std::slice::from_ref(&entry));
    let new_id = target_specs
        .first()
        .map(|s| s.id.clone())
        .unwrap_or_default();

    let mut replaced = false;
    for existing in &mut servers {
        let ex_id = crate::servers::custom_entries_to_specs(std::slice::from_ref(existing))
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        if (!new_id.is_empty() && ex_id.eq_ignore_ascii_case(&new_id))
            || existing.name.eq_ignore_ascii_case(&entry.name)
        {
            *existing = entry.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        servers.push(entry);
    }
    let dest = save_custom_servers(path, &servers)?;
    Ok((dest, servers))
}

/// Remove a custom server entry by ID or name from `~/.blip/config.json` atomically.
pub fn remove_custom_server(
    path: Option<&Path>,
    id_or_name: &str,
) -> Result<(PathBuf, Vec<CustomServerEntry>, bool), String> {
    let q = id_or_name.trim();
    if q.is_empty() {
        return Err("server ID or name must not be empty".to_string());
    }
    let (cfg, _) = load_config(path);
    let mut servers = cfg.servers;
    let before = servers.len();
    servers.retain(|existing| {
        let ex_id = crate::servers::custom_entries_to_specs(std::slice::from_ref(existing))
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        !(ex_id.eq_ignore_ascii_case(q) || existing.name.eq_ignore_ascii_case(q))
    });
    let removed = servers.len() < before;
    let dest = if removed {
        save_custom_servers(path, &servers)?
    } else {
        path.map(Path::to_path_buf).unwrap_or_else(config_path)
    };
    Ok((dest, servers, removed))
}
