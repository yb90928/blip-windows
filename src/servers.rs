use std::fs;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant, SystemTime};

use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};

use crate::config::{blip_dir, CustomServerEntry};
use crate::constants::{read_bounded_string, strip_terminal_escapes, USER_AGENT_BROWSER, VERSION};
use crate::engine::parse_server_timing_ms;

const VERIFIED_REGISTRY_PRIMARY_URL: &str =
    "https://picogeeks.github.io/blip/registry/servers.json";
const VERIFIED_REGISTRY_PRIMARY_SIG_URL: &str =
    "https://picogeeks.github.io/blip/registry/servers.json.sig";
const VERIFIED_REGISTRY_FALLBACK_URL: &str =
    "https://raw.githubusercontent.com/picogeeks/blip/main/docs/registry/servers.json";
const VERIFIED_REGISTRY_FALLBACK_SIG_URL: &str =
    "https://raw.githubusercontent.com/picogeeks/blip/main/docs/registry/servers.json.sig";
const LIBRESPEED_SERVERS_URL: &str = "https://librespeed.org/backend-servers/servers.php";
const SERVERS_CACHE_TTL: Duration = Duration::from_secs(24 * 3600);
const MAX_LIBRESPEED_CATALOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_REGISTRY_SIG_BYTES: usize = 1024;

/// 32-byte Ed25519 public key used to verify the signed trusted server registry (`servers.json.sig`).
pub const REGISTRY_PUBLIC_KEY: [u8; 32] = [
    0x1b, 0x5c, 0xab, 0x65, 0x39, 0x3b, 0x6b, 0x52, 0x17, 0xd1, 0x6c, 0xae, 0x95, 0x94, 0x3d, 0x2d,
    0xf3, 0x63, 0xe0, 0x3e, 0x5f, 0x5d, 0xfb, 0xd3, 0x4b, 0xa3, 0x33, 0x45, 0xc3, 0x30, 0x65, 0x67,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Cloudflare,
    LibreSpeed,
    StaticHttp,
    Blip,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Cloudflare => "cloudflare",
            ProviderKind::LibreSpeed => "librespeed",
            ProviderKind::StaticHttp => "http",
            ProviderKind::Blip => "blip",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TrustTier {
    #[default]
    Verified,
    Community,
    Custom,
}

impl TrustTier {
    pub fn label(self) -> &'static str {
        match self {
            TrustTier::Verified => "verified",
            TrustTier::Community => "community",
            TrustTier::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerKindHint {
    #[default]
    Auto,
    Http,
    LibreSpeed,
    Blip,
}

#[derive(Debug, Clone, Default)]
pub struct ServerResolveOptions {
    pub kind: ServerKindHint,
    pub up_url: Option<String>,
    pub ping_url: Option<String>,
    pub token: Option<String>,
    pub allow_network_probe: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FastestOptions {
    pub include_community: bool,
    pub include_custom: bool,
    pub pinned_ids: Vec<String>,
    pub user_country: Option<String>,
}

pub fn apply_server_token(req: ureq::Request, token: Option<&str>) -> ureq::Request {
    match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => req
            .set("Authorization", &format!("Bearer {t}"))
            .set("X-Blip-Token", t),
        None => req,
    }
}

pub fn parse_pinned_servers(raw: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(s) = raw else {
        return out;
    };
    for part in s.split(',') {
        let id = part.trim().to_ascii_lowercase();
        if !id.is_empty() && !out.iter().any(|x| x == &id) {
            out.push(id);
        }
    }
    out
}

pub fn serialize_pinned_servers(ids: &[String]) -> String {
    let mut dedup: Vec<String> = Vec::new();
    for id in ids {
        let norm = id.trim().to_ascii_lowercase();
        if !norm.is_empty() && !dedup.iter().any(|x| x == &norm) {
            dedup.push(norm);
        }
    }
    dedup.join(",")
}

pub fn is_server_pinned(pinned_ids: &[String], id: &str) -> bool {
    pinned_ids.iter().any(|p| p.eq_ignore_ascii_case(id))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSpec {
    pub id: String,
    pub name: String,
    pub country: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub continent: Option<String>,
    pub location: String,
    pub provider: ProviderKind,
    #[serde(default)]
    pub trust: TrustTier,
    pub host: String,
    pub ping_url: String,
    pub down_url: String,
    pub up_url: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub capacity: Option<String>,
    #[serde(skip_serializing, default)]
    pub token: Option<String>,
}

impl ServerSpec {
    pub fn cloudflare() -> Self {
        Self {
            id: "cloudflare".to_string(),
            name: "Cloudflare Anycast".to_string(),
            country: "AUTO".to_string(),
            continent: Some("GLOBAL".to_string()),
            location: "Nearest Edge (Anycast)".to_string(),
            provider: ProviderKind::Cloudflare,
            trust: TrustTier::Verified,
            host: "speed.cloudflare.com".to_string(),
            ping_url: "https://speed.cloudflare.com/__down?bytes=0".to_string(),
            down_url: "https://speed.cloudflare.com/__down".to_string(),
            up_url: "https://speed.cloudflare.com/__up".to_string(),
            capacity: Some("Anycast".to_string()),
            token: None,
        }
    }

    pub fn link_label(&self) -> &str {
        self.capacity
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("--")
    }

    /// Only the compiled-in HTTPS origin may use Windows DNS proxy addresses.
    /// A matching label, provider, or catalog ID alone must never be sufficient.
    pub(crate) fn fixed_cf_origin(&self) -> bool {
        if !cfg!(windows)
            || self.trust != TrustTier::Verified
            || !self.is_cloudflare()
            || self.token.is_some()
        {
            return false;
        }
        let fixed = Self::cloudflare();
        self.id == fixed.id
            && self.host == fixed.host
            && self.ping_url == fixed.ping_url
            && self.down_url == fixed.down_url
            && self.up_url == fixed.up_url
    }

    pub fn is_cloudflare(&self) -> bool {
        self.provider == ProviderKind::Cloudflare
    }

    pub fn is_download_only(&self) -> bool {
        self.up_url.trim().is_empty()
    }

    pub fn edge_label(&self) -> String {
        if self.is_cloudflare() {
            "speed.cloudflare.com (Anycast)".to_string()
        } else if self.provider == ProviderKind::Blip {
            format!("{} (blip --serve)", self.host)
        } else {
            format!("{} ({})", self.host, self.country)
        }
    }

    pub fn colo_label(&self) -> String {
        if self.is_cloudflare() {
            "Detecting...".to_string()
        } else if self.provider == ProviderKind::Blip {
            if self.country.trim().is_empty() || self.country.eq_ignore_ascii_case("CUSTOM") {
                match classify_server_scope(self) {
                    ServerScope::Loopback => "Loopback (blip --serve)".to_string(),
                    ServerScope::PrivateLan => "Private LAN (blip --serve)".to_string(),
                    ServerScope::VpnOverlay => "VPN Peer (blip --serve)".to_string(),
                    ServerScope::Public => format!("{} (blip --serve)", self.host),
                }
            } else {
                format!("{} ({}, blip --serve)", self.country, self.location)
            }
        } else {
            format!("{} ({})", self.country, self.location)
        }
    }

    pub fn cross_host_upload_host(&self) -> Option<String> {
        if self.is_download_only() {
            return None;
        }
        let down_host = url_host(&self.down_url);
        let up_host = url_host(&self.up_url);
        if !down_host.is_empty() && !up_host.is_empty() && !down_host.eq_ignore_ascii_case(&up_host)
        {
            Some(up_host)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibreSpeedRaw {
    id: Option<serde_json::Value>,
    name: Option<String>,
    server: Option<String>,
    #[serde(rename = "dlURL")]
    dl_url: Option<String>,
    #[serde(rename = "ulURL")]
    ul_url: Option<String>,
    #[serde(rename = "pingURL")]
    ping_url: Option<String>,
    country: Option<String>,
}

pub fn default_servers_cache_path() -> PathBuf {
    blip_dir().join("servers.json")
}

pub fn verified_cache_path_for(cache_path: &Path) -> PathBuf {
    cache_path.with_file_name("verified_servers.json")
}

fn sig_path_for(json_path: &Path) -> PathBuf {
    let name = json_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("verified_servers.json");
    json_path.with_file_name(format!("{name}.sig"))
}

/// Only Cloudflare Anycast remains built into the binary as offline fallback;
/// all other verified global nodes are loaded from the Ed25519-signed registry.
pub fn builtin_servers() -> Vec<ServerSpec> {
    vec![ServerSpec::cloudflare()]
}

/// Decode standard base64 (ignoring ASCII whitespace) into raw bytes.
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if cleaned.is_empty() || !cleaned.len().is_multiple_of(4) {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    let mut pos = 0usize;
    while pos + 4 <= cleaned.len() {
        let is_last = pos + 4 == cleaned.len();
        let a = val(cleaned[pos])?;
        let b = val(cleaned[pos + 1])?;
        if cleaned[pos + 2] == b'=' {
            if !is_last || cleaned[pos + 3] != b'=' {
                return None;
            }
            out.push((a << 2) | (b >> 4));
        } else {
            let c = val(cleaned[pos + 2])?;
            out.push((a << 2) | (b >> 4));
            if cleaned[pos + 3] == b'=' {
                if !is_last {
                    return None;
                }
                out.push((b << 4) | (c >> 2));
            } else {
                let d = val(cleaned[pos + 3])?;
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
        pos += 4;
    }
    Some(out)
}

/// Verify an Ed25519 base64 signature over exact registry payload bytes using bundled `ring`.
pub fn verify_registry_signature(payload: &[u8], sig_b64: &str, pubkey: &[u8; 32]) -> bool {
    let Some(sig_bytes) = decode_base64(sig_b64) else {
        return false;
    };
    if sig_bytes.len() != 64 {
        return false;
    }
    let verifier = UnparsedPublicKey::new(&ED25519, pubkey);
    verifier.verify(payload, &sig_bytes).is_ok()
}

pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

pub fn validate_public_ip_addrs(addrs: &[IpAddr]) -> Result<(), String> {
    if addrs.is_empty() {
        return Err("DNS returned no IP addresses".to_string());
    }
    for &ip in addrs {
        if !is_public_ip(ip) {
            return Err(format!("Anti-SSRF guard blocked non-public IP {ip}"));
        }
    }
    Ok(())
}

fn validate_target_addrs(fixed_cf: bool, addrs: &[IpAddr]) -> Result<(), String> {
    // Some Windows TUN proxies synthesize 198.18.0.0/15. Do not reclassify
    // this range as public or allow mixed private/public DNS answers.
    if fixed_cf
        && !addrs.is_empty()
        && addrs
            .iter()
            .all(|ip| matches!(ip, IpAddr::V4(v4) if matches!(v4.octets(), [198, 18 | 19, _, _])))
    {
        return Ok(());
    }
    validate_public_ip_addrs(addrs)
}

/// Revalidate at connect time and return only the addresses we just checked.
/// Keep normal TLS hostname/certificate verification; never follow redirects.
pub(crate) fn transfer_agent(fixed_cf: bool) -> ureq::AgentBuilder {
    let builder = crate::tls::agent_builder();
    if !fixed_cf {
        return builder;
    }
    builder.redirects(0).resolver(|authority: &str| {
        if authority != "speed.cloudflare.com:443" {
            return Err(std::io::Error::other("Unexpected Cloudflare authority"));
        }
        let sockets: Vec<_> = authority.to_socket_addrs()?.collect();
        let addresses: Vec<_> = sockets.iter().map(|addr| addr.ip()).collect();
        validate_target_addrs(true, &addresses).map_err(std::io::Error::other)?;
        Ok(sockets)
    })
}

fn validate_https_remote_url(url: &str, allowed_ports: &[u16]) -> Result<(String, u16), String> {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(format!("remote catalog URL must use https:// ({trimmed})"));
    };
    if rest.is_empty()
        || rest.len() > 512
        || rest
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '#' | '@'))
    {
        return Err(format!("invalid remote catalog URL ({trimmed})"));
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(format!("missing host in remote URL ({trimmed})"));
    }
    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let (addr_str, tail) = after_open
            .split_once(']')
            .ok_or_else(|| format!("malformed IPv6 host in {trimmed}"))?;
        let ip = Ipv6Addr::from_str(addr_str)
            .map_err(|_| format!("invalid IPv6 literal in {trimmed}"))?;
        if !is_public_ipv6(ip) {
            return Err(format!("Anti-SSRF guard blocked non-public IPv6 {ip}"));
        }
        let port = if tail.is_empty() {
            443
        } else {
            let p_str = tail
                .strip_prefix(':')
                .ok_or_else(|| format!("malformed port in {trimmed}"))?;
            p_str
                .parse::<u16>()
                .map_err(|_| format!("invalid port in {trimmed}"))?
        };
        (addr_str.to_string(), port)
    } else {
        let (h, port) = match authority.split_once(':') {
            Some((h, p)) => (
                h,
                p.parse::<u16>()
                    .map_err(|_| format!("invalid port in {trimmed}"))?,
            ),
            None => (authority, 443),
        };
        let host_lower = h.trim_end_matches('.').to_ascii_lowercase();
        if host_lower.is_empty() {
            return Err(format!("empty host in {trimmed}"));
        }
        if let Ok(ip) = Ipv4Addr::from_str(&host_lower) {
            if !is_public_ipv4(ip) {
                return Err(format!("Anti-SSRF guard blocked non-public IPv4 {ip}"));
            }
        } else if host_lower == "localhost"
            || host_lower.ends_with(".localhost")
            || host_lower.ends_with(".local")
            || host_lower.ends_with(".internal")
            || !host_lower.contains('.')
        {
            return Err(format!(
                "Anti-SSRF guard blocked non-public host {host_lower}"
            ));
        }
        (host_lower, port)
    };
    if !allowed_ports.contains(&port) {
        return Err(format!(
            "Anti-SSRF guard blocked non-standard port {port} on remote server {host}"
        ));
    }
    Ok((host, port))
}

/// Enforce HTTPS-only standard ports + public DNS resolution for remote (`verified`/`community`) servers.
/// User-defined `custom` servers remain unrestricted so LAN/homelab/localhost endpoints work freely.
pub fn validate_remote_server_ssrf(server: &ServerSpec) -> Result<(), String> {
    if server.trust == TrustTier::Custom {
        return Ok(());
    }
    let allowed_ports: &[u16] = match server.trust {
        TrustTier::Verified => &[443],
        TrustTier::Community => &[443, 8443],
        TrustTier::Custom => return Ok(()),
    };
    let mut hosts_to_check: Vec<(String, u16)> = Vec::new();
    for url in [&server.ping_url, &server.down_url, &server.up_url] {
        if url.trim().is_empty() {
            continue;
        }
        let hp = validate_https_remote_url(url, allowed_ports)?;
        if !hosts_to_check.contains(&hp) {
            hosts_to_check.push(hp);
        }
    }
    for (host, port) in hosts_to_check {
        let resolved: Vec<IpAddr> = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| format!("DNS resolution failed for {host}: {e}"))?
            .map(|sa| sa.ip())
            .collect();
        validate_target_addrs(server.fixed_cf_origin(), &resolved)
            .map_err(|e| format!("{e} (host {host})"))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
struct VerifiedRegistryDoc {
    schema_version: Option<u32>,
    servers: Vec<VerifiedRegistryItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct VerifiedRegistryItem {
    id: String,
    name: String,
    country: String,
    continent: Option<String>,
    location: String,
    provider: String,
    host: String,
    ping_url: String,
    down_url: String,
    #[serde(default)]
    up_url: String,
    capacity: Option<String>,
}

pub fn parse_verified_registry_json(raw: &str) -> Vec<ServerSpec> {
    let Ok(doc) = serde_json::from_str::<VerifiedRegistryDoc>(raw) else {
        return Vec::new();
    };
    if doc.schema_version.unwrap_or(1) != 1 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for item in doc.servers {
        let id = strip_terminal_escapes(&item.id, false)
            .trim()
            .to_ascii_lowercase();
        let name = strip_terminal_escapes(&item.name, false).trim().to_string();
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let provider = match item.provider.trim().to_ascii_lowercase().as_str() {
            "cloudflare" => ProviderKind::Cloudflare,
            "http" | "statichttp" => ProviderKind::StaticHttp,
            "librespeed" => ProviderKind::LibreSpeed,
            "blip" => ProviderKind::Blip,
            _ => continue,
        };
        if validate_https_remote_url(&item.ping_url, &[443]).is_err()
            || validate_https_remote_url(&item.down_url, &[443]).is_err()
        {
            continue;
        }
        if !item.up_url.trim().is_empty()
            && validate_https_remote_url(&item.up_url, &[443]).is_err()
        {
            continue;
        }
        let country = strip_terminal_escapes(&item.country, false)
            .trim()
            .to_ascii_uppercase();
        let continent = item
            .continent
            .as_deref()
            .map(|c| strip_terminal_escapes(c, false).trim().to_ascii_uppercase())
            .filter(|c| !c.is_empty())
            .or_else(|| country_to_continent(&country).map(ToString::to_string));
        let location = strip_terminal_escapes(&item.location, false)
            .trim()
            .to_string();
        let host = strip_terminal_escapes(&item.host, false).trim().to_string();
        let capacity = item
            .capacity
            .as_deref()
            .map(|c| strip_terminal_escapes(c, false).trim().to_string())
            .filter(|c| !c.is_empty());

        out.push(ServerSpec {
            id,
            name,
            country,
            continent,
            location,
            provider,
            trust: TrustTier::Verified,
            host,
            ping_url: item.ping_url.trim().to_string(),
            down_url: item.down_url.trim().to_string(),
            up_url: item.up_url.trim().to_string(),
            capacity,
            token: None,
        });
    }
    out
}

pub fn parse_signed_verified_registry(
    payload: &str,
    sig_b64: &str,
    pubkey: &[u8; 32],
) -> Option<Vec<ServerSpec>> {
    if !verify_registry_signature(payload.as_bytes(), sig_b64, pubkey) {
        return None;
    }
    let parsed = parse_verified_registry_json(payload);
    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

pub fn country_to_continent(cc: &str) -> Option<&'static str> {
    match cc.trim().to_ascii_uppercase().as_str() {
        "AUTO" => Some("GLOBAL"),
        // Europe
        "AD" | "AL" | "AT" | "BA" | "BE" | "BG" | "BY" | "CH" | "CY" | "CZ" | "DE" | "DK"
        | "EE" | "ES" | "FI" | "FR" | "GB" | "GR" | "HR" | "HU" | "IE" | "IS" | "IT" | "LI"
        | "LT" | "LU" | "LV" | "MC" | "MD" | "ME" | "MK" | "MT" | "NL" | "NO" | "PL" | "PT"
        | "RO" | "RS" | "SE" | "SI" | "SK" | "SM" | "UA" | "VA" => Some("EU"),
        // North America
        "CA" | "CR" | "CU" | "DO" | "GT" | "HN" | "JM" | "MX" | "NI" | "PA" | "PR" | "SV"
        | "US" => Some("NA"),
        // South America
        "AR" | "BO" | "BR" | "CL" | "CO" | "EC" | "GY" | "PE" | "PY" | "SR" | "UY" | "VE" => {
            Some("SA")
        }
        // Asia
        "AE" | "AM" | "AZ" | "BD" | "BH" | "BN" | "CN" | "GE" | "HK" | "ID" | "IL" | "IN"
        | "IQ" | "IR" | "JO" | "JP" | "KG" | "KH" | "KR" | "KW" | "KZ" | "LA" | "LB" | "LK"
        | "MM" | "MN" | "MO" | "MY" | "NP" | "OM" | "PH" | "PK" | "QA" | "SA" | "SG" | "TH"
        | "TR" | "TW" | "UZ" | "VN" => Some("AS"),
        // Oceania
        "AU" | "FJ" | "GU" | "NC" | "NZ" | "PG" => Some("OC"),
        // Africa
        "AO" | "BF" | "BW" | "CM" | "DZ" | "EG" | "ET" | "GH" | "KE" | "MA" | "MU" | "MZ"
        | "NA" | "NG" | "RW" | "SN" | "TN" | "TZ" | "UG" | "ZA" | "ZM" | "ZW" => Some("AF"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerScope {
    Loopback,
    PrivateLan,
    VpnOverlay,
    Public,
}

pub(crate) fn is_cgnat_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (octets[1] & 0b1100_0000) == 64
}

pub(crate) fn is_tailscale_ipv6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    segs[0] == 0xfd7a && segs[1] == 0x115c && segs[2] == 0xa1e0
}

fn extract_bare_host(authority_or_host: &str) -> String {
    let trimmed = authority_or_host.trim();
    let stripped = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let no_auth = stripped.rsplit('@').next().unwrap_or(stripped);
    let host_only = if let Some(rest) = no_auth.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else if no_auth.parse::<IpAddr>().is_ok() {
        no_auth
    } else if let Some((h, port)) = no_auth.rsplit_once(':') {
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            no_auth
        }
    } else {
        no_auth
    };
    host_only.trim_end_matches('.').to_ascii_lowercase()
}

pub fn classify_host_scope(host: &str, treat_single_label_as_lan: bool) -> ServerScope {
    let bare = extract_bare_host(host);
    if bare.is_empty() {
        return ServerScope::Public;
    }
    if bare == "localhost" || bare.ends_with(".localhost") {
        return ServerScope::Loopback;
    }
    if bare.ends_with(".ts.net") {
        return ServerScope::VpnOverlay;
    }
    if bare.ends_with(".local")
        || bare.ends_with(".lan")
        || bare.ends_with(".home.arpa")
        || bare.ends_with(".internal")
    {
        return ServerScope::PrivateLan;
    }
    if let Ok(ip) = Ipv4Addr::from_str(&bare) {
        if ip.is_loopback() || ip.is_unspecified() {
            return ServerScope::Loopback;
        }
        if is_cgnat_ipv4(ip) {
            return ServerScope::VpnOverlay;
        }
        if ip.is_private() || ip.is_link_local() {
            return ServerScope::PrivateLan;
        }
        return ServerScope::Public;
    }
    if let Ok(ip) = Ipv6Addr::from_str(&bare) {
        if let Some(v4) = ip.to_ipv4_mapped() {
            if v4.is_loopback() || v4.is_unspecified() {
                return ServerScope::Loopback;
            }
            if is_cgnat_ipv4(v4) {
                return ServerScope::VpnOverlay;
            }
            if v4.is_private() || v4.is_link_local() {
                return ServerScope::PrivateLan;
            }
            return ServerScope::Public;
        }
        if ip.is_loopback() || ip.is_unspecified() {
            return ServerScope::Loopback;
        }
        if is_tailscale_ipv6(ip) {
            return ServerScope::VpnOverlay;
        }
        let seg0 = ip.segments()[0];
        let is_ula = (seg0 & 0xfe00) == 0xfc00;
        let is_ll = (seg0 & 0xffc0) == 0xfe80;
        if is_ula || is_ll {
            return ServerScope::PrivateLan;
        }
        return ServerScope::Public;
    }
    if treat_single_label_as_lan && !bare.contains('.') {
        return ServerScope::PrivateLan;
    }
    ServerScope::Public
}

pub fn classify_server_scope(server: &ServerSpec) -> ServerScope {
    if server.is_cloudflare() {
        return ServerScope::Public;
    }
    let host = if !server.host.trim().is_empty() {
        server.host.as_str()
    } else {
        server.down_url.as_str()
    };
    classify_host_scope(host, true)
}

/// True only for explicit local/LAN/Tailscale host literals or `.local`/`.ts.net` names
/// (never matches plain server slugs like `"cloudflare"` or `"hetzner-nbg1"`).
pub fn is_local_ip_or_localhost_host(host: &str) -> bool {
    classify_host_scope(host, false) != ServerScope::Public
}

pub fn is_tailscale_specific_host(host: &str) -> bool {
    let bare = extract_bare_host(host);
    bare.ends_with(".ts.net") || Ipv6Addr::from_str(&bare).is_ok_and(is_tailscale_ipv6)
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_cgnat = is_cgnat_ipv4(ip);
    let is_benchmark = octets[0] == 198 && (octets[1] == 18 || octets[1] == 19);
    let is_reserved = octets[0] == 0 || octets[0] >= 240;
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_cgnat
        || is_benchmark
        || is_reserved)
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    let segs = ip.segments();
    let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
    let is_site_local = (segs[0] & 0xffc0) == 0xfec0;
    let is_unique_local = (segs[0] & 0xfe00) == 0xfc00;
    let is_doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
    let is_v4_compat = segs[0..6] == [0, 0, 0, 0, 0, 0];
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_link_local
        || is_site_local
        || is_unique_local
        || is_doc
        || is_v4_compat)
}

fn validate_public_librespeed_base(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '?' | '#' | '@'))
    {
        return None;
    }

    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("//") {
        r
    } else if trimmed.contains("://") {
        return None;
    } else {
        trimmed
    };

    let (authority, path_raw) = match rest.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (rest, None),
    };
    if authority.is_empty() {
        return None;
    }

    let (host_part, port_opt) = if let Some(after_open) = authority.strip_prefix('[') {
        let (addr_str, tail) = after_open.split_once(']')?;
        let ip = Ipv6Addr::from_str(addr_str).ok()?;
        if !is_public_ipv6(ip) {
            return None;
        }
        let port = if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':')?)
        };
        (format!("[{addr_str}]"), port)
    } else {
        let (host_only, port) = match authority.split_once(':') {
            Some((h, p)) => {
                if p.contains(':') {
                    return None;
                }
                (h, Some(p))
            }
            None => (authority, None),
        };
        let host_clean = host_only.trim_end_matches('.');
        if host_clean.is_empty() || host_clean.len() > 253 {
            return None;
        }
        let host_lower = host_clean.to_ascii_lowercase();
        if let Ok(ip) = Ipv4Addr::from_str(&host_lower) {
            if !is_public_ipv4(ip) {
                return None;
            }
        } else {
            if host_lower == "localhost"
                || host_lower.ends_with(".localhost")
                || host_lower.ends_with(".local")
                || host_lower.ends_with(".internal")
            {
                return None;
            }
            let labels: Vec<&str> = host_lower.split('.').collect();
            if labels.len() < 2 {
                return None;
            }
            for label in &labels {
                if label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    return None;
                }
            }
            let tld = *labels.last().unwrap_or(&"");
            let valid_tld = (tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
                || (tld.starts_with("xn--") && tld.len() > 4);
            if !valid_tld {
                return None;
            }
        }
        (host_only.to_string(), port)
    };

    let authority_norm = if let Some(p) = port_opt {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let port_num: u16 = p.parse().ok()?;
        if !matches!(port_num, 443 | 8443) {
            return None;
        }
        format!("{host_part}:{port_num}")
    } else {
        host_part
    };

    let path_norm = if let Some(p) = path_raw {
        let p_trimmed = p.trim_end_matches('/');
        if p_trimmed.is_empty() {
            String::new()
        } else {
            for seg in p_trimmed.split('/') {
                if seg.is_empty()
                    || seg == "."
                    || seg == ".."
                    || !seg
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
                {
                    return None;
                }
            }
            format!("/{p_trimmed}")
        }
    } else {
        String::new()
    };

    let base_url = format!("https://{authority_norm}{path_norm}");
    Some((base_url, authority_norm))
}

fn validate_librespeed_rel_path(raw: Option<&str>, default: &str) -> Option<String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Some(default.to_string());
    };
    if s.len() > 256
        || s.starts_with("//")
        || s.contains("://")
        || s.chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '@' | '#'))
    {
        return None;
    }
    let (path_raw, query_opt) = match s.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (s, None),
    };
    let path = path_raw.strip_prefix('/').unwrap_or(path_raw);
    if path.is_empty() {
        return None;
    }
    for seg in path.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || !seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
        {
            return None;
        }
    }
    if let Some(q) = query_opt {
        if !q.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '=' | '&' | '+' | '%')
        }) {
            return None;
        }
        Some(format!("{path}?{q}"))
    } else {
        Some(path.to_string())
    }
}

pub fn parse_librespeed_json(raw: &str) -> Vec<ServerSpec> {
    let Ok(items) = serde_json::from_str::<Vec<LibreSpeedRaw>>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, item) in items.into_iter().enumerate() {
        let Some(base_raw) = item.server else {
            continue;
        };
        let Some((base_trimmed, host)) = validate_public_librespeed_base(&base_raw) else {
            continue;
        };
        let Some(dl_rel) = validate_librespeed_rel_path(item.dl_url.as_deref(), "garbage.php")
        else {
            continue;
        };
        let Some(ul_rel) = validate_librespeed_rel_path(item.ul_url.as_deref(), "empty.php") else {
            continue;
        };
        let Some(ping_rel) = validate_librespeed_rel_path(item.ping_url.as_deref(), "empty.php")
        else {
            continue;
        };

        let name = strip_terminal_escapes(item.name.as_deref().unwrap_or(&host), false)
            .trim()
            .to_string();
        let name = if name.is_empty() { host.clone() } else { name };
        let country = item
            .country
            .as_deref()
            .and_then(extract_country_code)
            .or_else(|| infer_country_from_name(&name))
            .unwrap_or_else(|| "INTL".to_string());

        let raw_id = match item.id {
            Some(serde_json::Value::Number(n)) => format!("ls-{n}"),
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => {
                format!("ls-{}", slugify(s.trim()))
            }
            _ => format!("ls-{}", idx + 1),
        };

        out.push(ServerSpec {
            id: raw_id,
            name: name.clone(),
            continent: country_to_continent(&country).map(ToString::to_string),
            country,
            location: name,
            provider: ProviderKind::LibreSpeed,
            trust: TrustTier::Community,
            host,
            ping_url: format!("{base_trimmed}/{ping_rel}"),
            down_url: format!("{base_trimmed}/{dl_rel}"),
            up_url: format!("{base_trimmed}/{ul_rel}"),
            capacity: None,
            token: None,
        });
    }
    out
}

fn slugify(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn extract_country_code(raw: &str) -> Option<String> {
    let t = raw.trim().to_ascii_uppercase();
    if t.len() == 2 && t.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(t);
    }
    None
}

const COUNTRY_NAMES: &[(&str, &str)] = &[
    ("indonesia", "ID"),
    ("belgium", "BE"),
    ("germany", "DE"),
    ("france", "FR"),
    ("netherlands", "NL"),
    ("united kingdom", "GB"),
    ("england", "GB"),
    ("scotland", "GB"),
    ("uk", "GB"),
    ("switzerland", "CH"),
    ("finland", "FI"),
    ("sweden", "SE"),
    ("norway", "NO"),
    ("denmark", "DK"),
    ("poland", "PL"),
    ("italy", "IT"),
    ("spain", "ES"),
    ("portugal", "PT"),
    ("austria", "AT"),
    ("ireland", "IE"),
    ("greece", "GR"),
    ("serbia", "RS"),
    ("czech republic", "CZ"),
    ("czechia", "CZ"),
    ("romania", "RO"),
    ("hungary", "HU"),
    ("slovakia", "SK"),
    ("croatia", "HR"),
    ("bulgaria", "BG"),
    ("ukraine", "UA"),
    ("turkey", "TR"),
    ("israel", "IL"),
    ("united states", "US"),
    ("usa", "US"),
    ("canada", "CA"),
    ("brazil", "BR"),
    ("mexico", "MX"),
    ("chile", "CL"),
    ("argentina", "AR"),
    ("colombia", "CO"),
    ("singapore", "SG"),
    ("japan", "JP"),
    ("south korea", "KR"),
    ("hong kong", "HK"),
    ("taiwan", "TW"),
    ("thailand", "TH"),
    ("vietnam", "VN"),
    ("philippines", "PH"),
    ("malaysia", "MY"),
    ("india", "IN"),
    ("australia", "AU"),
    ("new zealand", "NZ"),
    ("south africa", "ZA"),
    ("united arab emirates", "AE"),
    ("uae", "AE"),
];

pub fn normalize_country_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(trimmed.to_ascii_uppercase());
    }
    let lower = trimmed.to_ascii_lowercase();
    for &(name, cc) in COUNTRY_NAMES {
        if lower == name {
            return Some(cc.to_string());
        }
    }
    None
}

fn infer_country_from_name(name: &str) -> Option<String> {
    if let Some((_, tail)) = name.rsplit_once(',') {
        let trimmed = tail.trim().trim_end_matches(')');
        if trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(trimmed.to_ascii_uppercase());
        }
    }
    if let Some(start) = name.rfind('(') {
        let inner = name[start + 1..].trim_end_matches(')').trim();
        if inner.len() == 2 && inner.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(inner.to_ascii_uppercase());
        }
    }
    let lower = name.to_ascii_lowercase();
    for &(kw, cc) in COUNTRY_NAMES {
        if lower.contains(kw) {
            return Some(cc.to_string());
        }
    }
    let city_hints = [
        ("brussels", "BE"),
        ("frankfurt", "DE"),
        ("nuremberg", "DE"),
        ("munich", "DE"),
        ("paris", "FR"),
        ("amsterdam", "NL"),
        ("london", "GB"),
        ("zurich", "CH"),
        ("helsinki", "FI"),
        ("stockholm", "SE"),
        ("warsaw", "PL"),
        ("poznan", "PL"),
        ("prague", "CZ"),
        ("belgrade", "RS"),
        ("novi sad", "RS"),
        ("athens", "GR"),
        ("milan", "IT"),
        ("roma", "IT"),
        ("madrid", "ES"),
        ("new york", "US"),
        ("chicago", "US"),
        ("dallas", "US"),
        ("los angeles", "US"),
        ("detroit", "US"),
        ("grand rapids", "US"),
        ("michigan", "US"),
        ("atlanta", "US"),
        ("denver", "US"),
        ("las vegas", "US"),
        ("seattle", "US"),
        ("miami", "US"),
        ("ashburn", "US"),
        ("hillsboro", "US"),
        ("san jose", "US"),
        ("phoenix", "US"),
        ("boston", "US"),
        ("toronto", "CA"),
        ("montreal", "CA"),
        ("tokyo", "JP"),
        ("mumbai", "IN"),
        ("sydney", "AU"),
    ];
    for (kw, cc) in city_hints {
        if lower.contains(kw) {
            return Some(cc.to_string());
        }
    }
    None
}

pub(crate) fn url_host(url: &str) -> String {
    let authority = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.is_empty() {
        "custom".to_string()
    } else {
        host.to_string()
    }
}

pub fn is_static_file_url(url: &str) -> bool {
    let path = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split_once('/')
        .map(|(_, p)| p)
        .unwrap_or("");
    let clean = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    if clean.is_empty() || clean.ends_with('/') {
        return false;
    }
    [
        ".bin", ".dat", ".img", ".iso", ".zip", ".whl", ".tar", ".gz", ".tgz", ".xz", ".zst",
        ".bz2", ".dmg", ".pkg", ".deb", ".rpm", ".apk", ".exe", ".msi", ".7z", ".rar", ".mp4",
        ".mkv", ".pdf", ".wasm", ".json", ".txt", ".csv", ".blob", ".test", ".zero",
    ]
    .iter()
    .any(|ext| clean.ends_with(ext))
}

/// Smartly probe an ad-hoc URL to detect whether it hosts a `blip --serve` instance,
/// a LibreSpeed backend, or a static HTTP file endpoint.
pub fn detect_url_provider(url: &str, token: Option<&str>, timeout: Duration) -> ProviderKind {
    if is_static_file_url(url) {
        return ProviderKind::StaticHttp;
    }
    let base = url.trim().trim_end_matches('/');
    let agent = crate::tls::agent_builder()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .user_agent(&format!("blip/{VERSION}"))
        .build();

    // 1. Check native blip --serve capability handshake (GET /__blip)
    let blip_url = format!("{base}/__blip");
    match apply_server_token(agent.get(&blip_url), token).call() {
        Ok(resp) if resp.status() == 200 => {
            if let Some(body) = read_bounded_string(resp.into_reader(), 4096) {
                let lower = body.to_ascii_lowercase();
                if lower.contains("\"blip\"") || lower.contains("service") && lower.contains("blip")
                {
                    return ProviderKind::Blip;
                }
            }
        }
        Err(ureq::Error::Status(401, resp))
            if resp
                .header("www-authenticate")
                .is_some_and(|v| v.contains("realm=\"blip\"")) =>
        {
            return ProviderKind::Blip;
        }
        _ => {}
    }

    // 2. Check LibreSpeed empty.php probe (must be 200/204 with empty or tiny non-HTML body)
    let ls_url = format!("{base}/empty.php");
    if let Ok(resp) = apply_server_token(
        agent.get(&ls_url).set("User-Agent", USER_AGENT_BROWSER),
        token,
    )
    .call()
    {
        let status = resp.status();
        if status == 200 || status == 204 {
            let body = read_bounded_string(resp.into_reader(), 512).unwrap_or_default();
            let trimmed = body.trim();
            let lower = trimmed.to_ascii_lowercase();
            let looks_html = lower.contains("<html") || lower.contains("<!doctype");
            if trimmed.len() <= 64 && !looks_html {
                return ProviderKind::LibreSpeed;
            }
        }
    }

    // 3. Check direct static HTTP payload (Range: bytes=0-0 or HEAD)
    let has_path = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split_once('/')
        .map(|(_, p)| p.split(['?', '#']).next().unwrap_or("").trim_matches('/'))
        .is_some_and(|p| !p.is_empty());

    let range_resp = apply_server_token(
        agent
            .get(url)
            .set("User-Agent", &format!("blip/{VERSION}"))
            .set("Range", "bytes=0-0"),
        token,
    )
    .call();
    match range_resp {
        Ok(resp) => {
            let status = resp.status();
            let ct = resp
                .header("content-type")
                .unwrap_or("")
                .to_ascii_lowercase();
            let _ = std::io::copy(&mut resp.into_reader().take(1024), &mut std::io::sink());
            if status == 206 || has_path || (!ct.contains("text/html") && status == 200) {
                return ProviderKind::StaticHttp;
            }
        }
        Err(_) => {
            if let Ok(resp) = apply_server_token(
                agent
                    .head(url)
                    .set("User-Agent", &format!("blip/{VERSION}")),
                token,
            )
            .call()
            {
                let ct = resp
                    .header("content-type")
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if has_path || (!ct.contains("text/html") && resp.status() == 200) {
                    return ProviderKind::StaticHttp;
                }
            }
        }
    }

    if has_path {
        ProviderKind::StaticHttp
    } else {
        ProviderKind::LibreSpeed
    }
}

pub fn custom_entries_to_specs(entries: &[CustomServerEntry]) -> Vec<ServerSpec> {
    let mut out = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let primary_url = entry
            .down_url
            .as_deref()
            .or(entry.url.as_deref())
            .unwrap_or("");
        let host = url_host(primary_url);
        let raw_id = entry
            .id
            .clone()
            .unwrap_or_else(|| slugify(&entry.name))
            .to_ascii_lowercase();
        let id = if raw_id.is_empty() {
            let host_slug = slugify(&host);
            if host_slug.is_empty() {
                format!("custom-{}", idx + 1)
            } else {
                host_slug
            }
        } else {
            raw_id
        };
        let country = normalize_country_input(&entry.country)
            .unwrap_or_else(|| entry.country.trim().to_ascii_uppercase());
        let location = entry.location.clone().unwrap_or_else(|| host.clone());

        let provider = match entry.kind.as_deref() {
            Some("http") | Some("statichttp") => ProviderKind::StaticHttp,
            Some("librespeed") => ProviderKind::LibreSpeed,
            Some("blip") => ProviderKind::Blip,
            _ if entry.down_url.is_some() => ProviderKind::StaticHttp,
            _ if is_static_file_url(primary_url) => ProviderKind::StaticHttp,
            _ => ProviderKind::LibreSpeed,
        };

        let (ping_url, down_url, up_url) = match provider {
            ProviderKind::Blip => {
                let base = entry
                    .url
                    .as_deref()
                    .or(entry.down_url.as_deref())
                    .unwrap_or("")
                    .trim_end_matches('/');
                (
                    entry
                        .ping_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/__ping")),
                    entry
                        .down_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/__down")),
                    entry
                        .up_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/__up")),
                )
            }
            ProviderKind::LibreSpeed => {
                let base = entry
                    .url
                    .as_deref()
                    .or(entry.down_url.as_deref())
                    .unwrap_or("")
                    .trim_end_matches('/');
                (
                    entry
                        .ping_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/empty.php")),
                    entry
                        .down_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/garbage.php")),
                    entry
                        .up_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/empty.php")),
                )
            }
            ProviderKind::StaticHttp | ProviderKind::Cloudflare => {
                let dl = entry
                    .down_url
                    .as_deref()
                    .or(entry.url.as_deref())
                    .unwrap_or("")
                    .to_string();
                (
                    entry.ping_url.clone().unwrap_or_else(|| dl.clone()),
                    dl,
                    // Static HTTP servers without an explicit up_url cleanly run download-only.
                    entry.up_url.clone().unwrap_or_default(),
                )
            }
        };

        out.push(ServerSpec {
            id,
            name: entry.name.clone(),
            continent: country_to_continent(&country).map(ToString::to_string),
            country,
            location,
            provider,
            trust: TrustTier::Custom,
            host,
            ping_url,
            down_url,
            up_url,
            capacity: entry.capacity.clone(),
            token: entry.token.clone(),
        });
    }
    out
}

fn fetch_bounded_text(url: &str, max_bytes: usize) -> Option<String> {
    let agent = crate::tls::agent_builder()
        .timeout(Duration::from_secs(6))
        .build();
    let resp = agent
        .get(url)
        .set("User-Agent", &format!("blip/{VERSION}"))
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    read_bounded_string(resp.into_reader(), max_bytes)
}

fn fetch_signed_verified_registry_pair(
    json_url: &str,
    sig_url: &str,
    pubkey: &[u8; 32],
) -> Option<(String, String, Vec<ServerSpec>)> {
    let payload = fetch_bounded_text(json_url, MAX_LIBRESPEED_CATALOG_BYTES)?;
    let sig = fetch_bounded_text(sig_url, MAX_REGISTRY_SIG_BYTES)?;
    let parsed = parse_signed_verified_registry(&payload, &sig, pubkey)?;
    Some((payload, sig, parsed))
}

fn read_verified_registry_cache(cache_path: &Path, pubkey: &[u8; 32]) -> Option<Vec<ServerSpec>> {
    let sig_path = sig_path_for(cache_path);
    let payload = fs::read_to_string(cache_path).ok()?;
    let sig = fs::read_to_string(sig_path).ok()?;
    parse_signed_verified_registry(&payload, &sig, pubkey)
}

pub fn load_verified_registry_with_key(
    cache_path: &Path,
    allow_network: bool,
    force_refresh: bool,
    pubkey: &[u8; 32],
) -> Vec<ServerSpec> {
    let sig_path = sig_path_for(cache_path);
    let cache_fresh = !force_refresh
        && cache_path.exists()
        && sig_path.exists()
        && fs::metadata(cache_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mt| SystemTime::now().duration_since(mt).ok())
            .is_some_and(|age| age < SERVERS_CACHE_TTL);

    if cache_fresh || !allow_network {
        if let Some(verified) = read_verified_registry_cache(cache_path, pubkey) {
            return verified;
        }
        if !allow_network {
            return Vec::new();
        }
    }

    let fetched = fetch_signed_verified_registry_pair(
        VERIFIED_REGISTRY_PRIMARY_URL,
        VERIFIED_REGISTRY_PRIMARY_SIG_URL,
        pubkey,
    )
    .or_else(|| {
        fetch_signed_verified_registry_pair(
            VERIFIED_REGISTRY_FALLBACK_URL,
            VERIFIED_REGISTRY_FALLBACK_SIG_URL,
            pubkey,
        )
    });

    if let Some((payload, sig, parsed)) = fetched {
        let _ = crate::export::atomic_write_private_file(cache_path, &payload);
        let _ = crate::export::atomic_write_private_file(&sig_path, &sig);
        return parsed;
    }

    read_verified_registry_cache(cache_path, pubkey).unwrap_or_default()
}

#[cfg(test)]
pub fn load_server_catalog(cache_path: &Path, allow_network: bool) -> Vec<ServerSpec> {
    load_server_catalog_with_custom(cache_path, allow_network, &[])
}

pub fn load_server_catalog_with_custom(
    cache_path: &Path,
    allow_network: bool,
    custom: &[CustomServerEntry],
) -> Vec<ServerSpec> {
    load_server_catalog_inner(cache_path, allow_network, false, custom)
}

pub fn force_refresh_server_catalog_with_custom(
    cache_path: &Path,
    custom: &[CustomServerEntry],
) -> Vec<ServerSpec> {
    load_server_catalog_inner(cache_path, true, true, custom)
}

fn load_server_catalog_inner(
    cache_path: &Path,
    allow_network: bool,
    force_refresh: bool,
    custom: &[CustomServerEntry],
) -> Vec<ServerSpec> {
    let mut servers = custom_entries_to_specs(custom);

    // Always keep built-in Cloudflare Anycast available as offline fallback.
    for builtin in builtin_servers() {
        if !servers.iter().any(|existing| existing.id == builtin.id) {
            servers.push(builtin);
        }
    }

    // Load Ed25519-signed verified global registry (cached in verified_servers.json + .sig).
    let verified_cache = verified_cache_path_for(cache_path);
    for srv in load_verified_registry_with_key(
        &verified_cache,
        allow_network,
        force_refresh,
        &REGISTRY_PUBLIC_KEY,
    ) {
        if !servers.iter().any(|existing| existing.id == srv.id) {
            servers.push(srv);
        }
    }

    let cache_fresh = !force_refresh
        && fs::metadata(cache_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mt| SystemTime::now().duration_since(mt).ok())
            .is_some_and(|age| age < SERVERS_CACHE_TTL);

    let cached_raw = if cache_path.exists() && (cache_fresh || !allow_network) {
        fs::read_to_string(cache_path).ok()
    } else if allow_network {
        if let Some(fetched) = fetch_librespeed_servers() {
            let _ = crate::export::atomic_write_private_file(cache_path, &fetched);
            Some(fetched)
        } else {
            fs::read_to_string(cache_path).ok()
        }
    } else {
        None
    };

    if let Some(raw) = cached_raw {
        for srv in parse_librespeed_json(&raw) {
            if !servers.iter().any(|existing| existing.id == srv.id) {
                servers.push(srv);
            }
        }
    }

    servers
}

fn fetch_librespeed_servers() -> Option<String> {
    fetch_librespeed_servers_from(LIBRESPEED_SERVERS_URL)
}

pub(crate) fn fetch_librespeed_servers_from(url: &str) -> Option<String> {
    let agent = crate::tls::agent_builder()
        .timeout(Duration::from_secs(6))
        .build();
    let resp = agent
        .get(url)
        .set("User-Agent", USER_AGENT_BROWSER)
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    read_bounded_string(resp.into_reader(), MAX_LIBRESPEED_CATALOG_BYTES)
}

pub fn filter_servers<'a>(catalog: &'a [ServerSpec], query: &str) -> Vec<&'a ServerSpec> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return catalog.iter().collect();
    }
    let norm_cc = normalize_country_input(&q);
    catalog
        .iter()
        .filter(|s| {
            s.id.to_ascii_lowercase().contains(&q)
                || s.name.to_ascii_lowercase().contains(&q)
                || s.country.to_ascii_lowercase().contains(&q)
                || norm_cc
                    .as_deref()
                    .is_some_and(|cc| s.country.eq_ignore_ascii_case(cc))
                || s.location.to_ascii_lowercase().contains(&q)
                || s.host.to_ascii_lowercase().contains(&q)
                || s.trust.label().contains(&q)
                || s.provider.label().contains(&q)
        })
        .collect()
}

/// Filter by text query and optional trusted-only mode, placing pinned servers first
/// followed by verified + custom servers, then community servers.
pub fn filter_and_sort_servers<'a>(
    catalog: &'a [ServerSpec],
    query: &str,
    pinned_ids: &[String],
    trusted_only: bool,
) -> Vec<&'a ServerSpec> {
    let mut list: Vec<&'a ServerSpec> = filter_servers(catalog, query)
        .into_iter()
        .filter(|s| !trusted_only || s.trust != TrustTier::Community)
        .collect();
    list.sort_by_key(|s| {
        let pinned_rank = pinned_ids
            .iter()
            .position(|p| p.eq_ignore_ascii_case(&s.id))
            .map(|idx| (0u8, idx))
            .unwrap_or((1u8, usize::MAX));
        let trust_rank = match s.trust {
            TrustTier::Custom => 0u8,
            TrustTier::Verified => 1u8,
            TrustTier::Community => 2u8,
        };
        (pinned_rank, trust_rank)
    });
    list
}

pub fn resolve_server(
    server_arg: Option<&str>,
    country_arg: Option<&str>,
    catalog: &[ServerSpec],
) -> Result<ServerSpec, String> {
    resolve_server_with_options(
        server_arg,
        country_arg,
        catalog,
        &ServerResolveOptions::default(),
    )
}

pub fn resolve_server_with_options(
    server_arg: Option<&str>,
    country_arg: Option<&str>,
    catalog: &[ServerSpec],
    opts: &ServerResolveOptions,
) -> Result<ServerSpec, String> {
    let apply_overrides = |mut srv: ServerSpec| -> ServerSpec {
        if let Some(ref up) = opts.up_url {
            if !up.trim().is_empty() {
                srv.up_url = up.trim().to_string();
            }
        }
        if let Some(ref ping) = opts.ping_url {
            if !ping.trim().is_empty() {
                srv.ping_url = ping.trim().to_string();
            }
        }
        if let Some(ref tok) = opts.token {
            if !tok.trim().is_empty() {
                srv.token = Some(tok.trim().to_string());
            }
        }
        srv
    };

    if let Some(raw) = server_arg {
        let q = raw.trim();
        if q.starts_with("https://") || q.starts_with("http://") {
            let host = url_host(q);
            let country = country_arg
                .and_then(normalize_country_input)
                .or_else(|| country_arg.map(|c| c.trim().to_ascii_uppercase()))
                .unwrap_or_else(|| "CUSTOM".to_string());

            let provider = match opts.kind {
                ServerKindHint::Http => ProviderKind::StaticHttp,
                ServerKindHint::LibreSpeed => ProviderKind::LibreSpeed,
                ServerKindHint::Blip => ProviderKind::Blip,
                ServerKindHint::Auto => {
                    if is_static_file_url(q) {
                        ProviderKind::StaticHttp
                    } else if opts.allow_network_probe {
                        detect_url_provider(q, opts.token.as_deref(), Duration::from_secs(2))
                    } else {
                        ProviderKind::LibreSpeed
                    }
                }
            };

            let base = q.trim_end_matches('/');
            let (ping_url, down_url, up_url) = match provider {
                ProviderKind::Blip => (
                    opts.ping_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/__ping")),
                    format!("{base}/__down"),
                    opts.up_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/__up")),
                ),
                ProviderKind::LibreSpeed => (
                    opts.ping_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/empty.php")),
                    format!("{base}/garbage.php"),
                    opts.up_url
                        .clone()
                        .unwrap_or_else(|| format!("{base}/empty.php")),
                ),
                ProviderKind::StaticHttp | ProviderKind::Cloudflare => (
                    opts.ping_url.clone().unwrap_or_else(|| q.to_string()),
                    q.to_string(),
                    // Static HTTP URLs without an explicit --up-url run clean download-only.
                    opts.up_url.clone().unwrap_or_default(),
                ),
            };

            return Ok(ServerSpec {
                id: host.clone(),
                name: format!("Custom ({host})"),
                continent: country_to_continent(&country).map(ToString::to_string),
                country,
                location: host.clone(),
                provider,
                trust: TrustTier::Custom,
                host,
                ping_url,
                down_url,
                up_url,
                capacity: None,
                token: opts
                    .token
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(ToString::to_string),
            });
        }

        let q_lower = q.to_ascii_lowercase();
        let ls_id = format!("ls-{q_lower}");
        if let Some(exact) = catalog.iter().find(|s| {
            let sid = s.id.to_ascii_lowercase();
            sid == q_lower
                || sid == ls_id
                || s.host.to_ascii_lowercase() == q_lower
                || s.name.to_ascii_lowercase() == q_lower
        }) {
            return Ok(apply_overrides(exact.clone()));
        }
        if let Some(partial) = catalog.iter().find(|s| {
            s.name.to_ascii_lowercase().contains(&q_lower)
                || s.host.to_ascii_lowercase().contains(&q_lower)
        }) {
            return Ok(apply_overrides(partial.clone()));
        }
        return Err(format!(
            "unknown server '{q}' (run `blip --list-servers` to see available servers)"
        ));
    }

    if let Some(cc) = country_arg {
        let target = normalize_country_input(cc).unwrap_or_else(|| cc.trim().to_ascii_uppercase());
        if let Some(matched) = catalog
            .iter()
            .find(|s| s.country.eq_ignore_ascii_case(&target))
        {
            return Ok(apply_overrides(matched.clone()));
        }
        return Err(format!(
            "no server found for country '{cc}' (run `blip --list-servers` to see available countries)"
        ));
    }

    Ok(apply_overrides(ServerSpec::cloudflare()))
}

/// Probe a single server's HTTP RTT (ms) with 1 warmup request (reusing keep-alive TLS)
/// followed by 1 timed request, subtracting Cloudflare `Server-Timing` processing time if present.
/// Remote (`verified`/`community`) servers are guarded by Anti-SSRF validation first.
pub fn probe_server_rtt_ms(server: &ServerSpec, timeout: Duration) -> Option<f64> {
    if validate_remote_server_ssrf(server).is_err() {
        return None;
    }
    probe_server_rtt_ms_inner(server, timeout)
}

fn probe_server_rtt_ms_inner(server: &ServerSpec, timeout: Duration) -> Option<f64> {
    let agent = transfer_agent(server.fixed_cf_origin())
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .user_agent(USER_AGENT_BROWSER)
        .build();

    let call_once = |use_head: bool| -> Result<ureq::Response, Box<ureq::Error>> {
        let req = match server.provider {
            ProviderKind::Cloudflare => agent
                .get(&server.ping_url)
                .set("Accept", "*/*")
                .set("Origin", "https://speed.cloudflare.com")
                .set("Referer", "https://speed.cloudflare.com/")
                .set("Cache-Control", "no-cache"),
            ProviderKind::LibreSpeed => agent
                .get(&server.ping_url)
                .set("User-Agent", USER_AGENT_BROWSER),
            ProviderKind::Blip => agent
                .get(&server.ping_url)
                .set("User-Agent", &format!("blip/{VERSION}")),
            ProviderKind::StaticHttp if use_head => agent
                .head(&server.ping_url)
                .set("User-Agent", &format!("blip/{VERSION}")),
            ProviderKind::StaticHttp => agent
                .get(&server.ping_url)
                .set("User-Agent", &format!("blip/{VERSION}"))
                .set("Range", "bytes=0-0"),
        };
        apply_server_token(req, server.token.as_deref())
            .call()
            .map_err(Box::new)
    };

    let mut use_head = false;
    let warm = match call_once(false) {
        Ok(r) => r,
        Err(e)
            if server.provider == ProviderKind::StaticHttp
                && matches!(*e, ureq::Error::Status(405 | 416 | 501, _)) =>
        {
            use_head = true;
            call_once(true).ok()?
        }
        Err(_) => return None,
    };
    let _ = std::io::copy(&mut warm.into_reader().take(4096), &mut std::io::sink());

    let t0 = Instant::now();
    let resp = call_once(use_head).ok()?;
    let server_ms = resp
        .header("server-timing")
        .and_then(parse_server_timing_ms);
    let _ = std::io::copy(&mut resp.into_reader().take(4096), &mut std::io::sink());
    let raw_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let ms = match server_ms {
        Some(srv) if srv >= 0.0 && srv < raw_ms => (raw_ms - srv).max(0.1),
        _ => raw_ms,
    };
    Some((ms * 10.0).round() / 10.0)
}

/// Probe a list of servers concurrently using a bounded worker pool and return `(id, Option<rtt_ms>)`.
pub fn probe_servers_rtt_batch(
    servers: &[ServerSpec],
    timeout: Duration,
    max_concurrency: usize,
) -> std::collections::HashMap<String, Option<f64>> {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    let mut out = HashMap::new();
    if servers.is_empty() {
        return out;
    }
    let queue: Arc<Mutex<VecDeque<ServerSpec>>> =
        Arc::new(Mutex::new(servers.iter().cloned().collect()));
    let results: Arc<Mutex<HashMap<String, Option<f64>>>> = Arc::new(Mutex::new(HashMap::new()));
    let workers = max_concurrency.clamp(1, servers.len().min(12));

    let mut handles = Vec::with_capacity(workers);
    for _ in 0..workers {
        let q = queue.clone();
        let res = results.clone();
        handles.push(std::thread::spawn(move || loop {
            let next = { q.lock().unwrap().pop_front() };
            let Some(srv) = next else {
                break;
            };
            let rtt = probe_server_rtt_ms(&srv, timeout);
            res.lock().unwrap().insert(srv.id, rtt);
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    std::mem::swap(&mut out, &mut *results.lock().unwrap());
    out
}

/// Spawn a bounded worker pool that streams `(server_id, Option<rtt_ms>)` probes as they complete.
pub fn spawn_server_rtt_probes(
    servers: Vec<ServerSpec>,
    timeout: Duration,
    max_concurrency: usize,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::sync::mpsc::Receiver<(String, Option<f64>)> {
    use std::collections::VecDeque;
    use std::sync::atomic::Ordering;
    use std::sync::{mpsc, Arc, Mutex};

    let (tx, rx) = mpsc::channel();
    if servers.is_empty() {
        return rx;
    }
    let queue: Arc<Mutex<VecDeque<ServerSpec>>> = Arc::new(Mutex::new(servers.into()));
    let workers = max_concurrency.clamp(1, 8);
    for _ in 0..workers {
        let q = queue.clone();
        let tx_w = tx.clone();
        let cancel_w = cancel.clone();
        std::thread::spawn(move || loop {
            if cancel_w.load(Ordering::Relaxed) {
                break;
            }
            let next = { q.lock().unwrap().pop_front() };
            let Some(srv) = next else {
                break;
            };
            let rtt = probe_server_rtt_ms(&srv, timeout);
            if cancel_w.load(Ordering::Relaxed) || tx_w.send((srv.id, rtt)).is_err() {
                break;
            }
        });
    }
    rx
}

/// Build a geo-aware shortlist of up to 12 eligible servers for parallel `--fastest` probing.
/// Prioritizes: explicit country filter -> else Cloudflare + pinned + same-country + same-continent + global.
pub fn select_fastest_candidates(
    catalog: &[ServerSpec],
    country_filter: Option<&str>,
    opts: &FastestOptions,
) -> Vec<ServerSpec> {
    const MAX_CANDIDATES: usize = 12;

    let eligible: Vec<&ServerSpec> = catalog
        .iter()
        .filter(|s| match s.trust {
            TrustTier::Verified => true,
            TrustTier::Custom => opts.include_custom,
            TrustTier::Community => opts.include_community,
        })
        .collect();

    let mut candidates: Vec<ServerSpec> = Vec::new();
    let push_unique = |list: &mut Vec<ServerSpec>, srv: &ServerSpec| {
        if list.len() < MAX_CANDIDATES && !list.iter().any(|c| c.id == srv.id) {
            list.push(srv.clone());
        }
    };

    if let Some(cc) = country_filter {
        let target = normalize_country_input(cc).unwrap_or_else(|| cc.trim().to_ascii_uppercase());
        for s in &eligible {
            if s.country.eq_ignore_ascii_case(&target) && is_server_pinned(&opts.pinned_ids, &s.id)
            {
                push_unique(&mut candidates, s);
            }
        }
        for s in &eligible {
            if s.country.eq_ignore_ascii_case(&target) {
                push_unique(&mut candidates, s);
            }
        }
    }
    if candidates.is_empty() {
        // 1. Cloudflare Anycast first when eligible.
        if let Some(cf) = eligible.iter().find(|s| s.is_cloudflare()) {
            push_unique(&mut candidates, cf);
        }
        // 2. Pinned eligible nodes.
        for s in &eligible {
            if is_server_pinned(&opts.pinned_ids, &s.id) {
                push_unique(&mut candidates, s);
            }
        }
        // 3. Geo-aware: same-country eligible nodes (e.g. from Cloudflare /meta).
        if let Some(user_cc_raw) = opts.user_country.as_deref() {
            let user_cc = normalize_country_input(user_cc_raw)
                .unwrap_or_else(|| user_cc_raw.trim().to_ascii_uppercase());
            if !user_cc.is_empty() {
                for s in &eligible {
                    if s.country.eq_ignore_ascii_case(&user_cc) {
                        push_unique(&mut candidates, s);
                    }
                }
                // 4. Same-continent eligible nodes.
                if let Some(user_cont) = country_to_continent(&user_cc) {
                    for s in &eligible {
                        let srv_cont = s
                            .continent
                            .as_deref()
                            .or_else(|| country_to_continent(&s.country));
                        if srv_cont.is_some_and(|c| c.eq_ignore_ascii_case(user_cont)) {
                            push_unique(&mut candidates, s);
                        }
                    }
                }
            }
        }
        // 5. Fill remaining slots with global eligible nodes.
        for s in &eligible {
            push_unique(&mut candidates, s);
        }
    }
    candidates
}

#[cfg(test)]
pub fn pick_fastest_server_unchecked_for_test(
    catalog: &[ServerSpec],
    country_filter: Option<&str>,
    opts: &FastestOptions,
) -> (ServerSpec, Vec<(String, f64)>) {
    pick_fastest_server_impl(catalog, country_filter, opts, probe_server_rtt_ms_inner)
}

#[cfg(test)]
pub fn pick_fastest_server(
    catalog: &[ServerSpec],
    country_filter: Option<&str>,
) -> (ServerSpec, Vec<(String, f64)>) {
    pick_fastest_server_impl(
        catalog,
        country_filter,
        &FastestOptions {
            include_community: true,
            include_custom: true,
            pinned_ids: Vec::new(),
            user_country: None,
        },
        probe_server_rtt_ms_inner,
    )
}

/// Probe up to 12 geo-prioritized candidate servers in parallel honoring trust tier & pin filters.
/// Defaults to `verified`-only unless `include_community` / `include_custom` are enabled.
pub fn pick_fastest_server_with_options(
    catalog: &[ServerSpec],
    country_filter: Option<&str>,
    opts: &FastestOptions,
) -> (ServerSpec, Vec<(String, f64)>) {
    pick_fastest_server_impl(catalog, country_filter, opts, probe_server_rtt_ms)
}

fn pick_fastest_server_impl(
    catalog: &[ServerSpec],
    country_filter: Option<&str>,
    opts: &FastestOptions,
    probe_fn: fn(&ServerSpec, Duration) -> Option<f64>,
) -> (ServerSpec, Vec<(String, f64)>) {
    let candidates = select_fastest_candidates(catalog, country_filter, opts);
    if candidates.is_empty() {
        return (ServerSpec::cloudflare(), Vec::new());
    }

    let handles: Vec<_> = candidates
        .iter()
        .cloned()
        .map(|srv| {
            std::thread::spawn(move || {
                let rtt = probe_fn(&srv, Duration::from_secs(2));
                (srv, rtt)
            })
        })
        .collect();

    let mut results: Vec<(ServerSpec, f64)> = Vec::new();
    for h in handles {
        if let Ok((srv, Some(rtt))) = h.join() {
            if rtt.is_finite() && rtt >= 0.0 {
                results.push((srv, rtt));
            }
        }
    }
    results.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

    if let Some((winner, _)) = results.first().cloned() {
        let ranked = results
            .into_iter()
            .map(|(s, rtt)| (s.id, (rtt * 10.0).round() / 10.0))
            .collect();
        (winner, ranked)
    } else {
        (candidates[0].clone(), Vec::new())
    }
}

#[cfg(all(test, windows))]
#[test]
fn windows_dns_proxy_is_limited_to_the_exact_builtin() {
    let cf = ServerSpec::cloudflare();
    let proxy = "198.18.0.42".parse::<IpAddr>().unwrap();
    assert!(cf.fixed_cf_origin());
    assert!(validate_target_addrs(cf.fixed_cf_origin(), &[proxy]).is_ok());
    assert!(validate_target_addrs(false, &[proxy]).is_err());
    assert!(validate_public_ip_addrs(&[proxy]).is_err());
    assert!(validate_target_addrs(true, &[]).is_err());
    for ip in ["127.0.0.1", "10.1.2.3", "169.254.169.254", "::1", "fc00::1"] {
        let bad = ip.parse::<IpAddr>().unwrap();
        assert!(validate_target_addrs(true, &[bad]).is_err());
        assert!(validate_target_addrs(true, &[proxy, bad]).is_err());
    }
    let mut modified = cf.clone();
    modified.up_url.push_str("/other");
    assert!(!modified.fixed_cf_origin());
    modified = cf.clone();
    modified.trust = TrustTier::Community;
    assert!(!modified.fixed_cf_origin());
    modified = cf;
    modified.token = Some(String::new());
    assert!(!modified.fixed_cf_origin());
}
