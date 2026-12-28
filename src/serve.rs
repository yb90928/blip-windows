use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::Local;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;

use crate::cli::CliPrinter;
use crate::constants::{
    build_logo_lines, format_speed_parts, render_sparkline_live, to_ascii, use_unicode, SpeedUnit,
    MASK_ASCII, MASK_VISUAL, VERSION,
};
use crate::engine::detect_serve_advertised_ips;
use crate::theme::{next_theme, TuiColors};

pub const DEFAULT_SERVE_PORT: u16 = 5210;
pub const DEFAULT_SERVE_BIND: &str = "127.0.0.1:5210";
pub const DEFAULT_MAX_CONNECTIONS: usize = 32;
pub const DEFAULT_MAX_REQUEST_MB: u64 = 500;
pub const DEFAULT_AUTH_FAIL_DELAY_MS: u64 = 150;
/// 32 unambiguous alphanumeric characters (skips 0/O/1/I) for 4-char pairing codes.
/// Length 32 = 2^5 gives uniform unbiased sampling with `byte & 0x1f`.
pub const PAIRING_CODE_CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const IDLE_IO_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEADER_LINES: usize = 64;
const DEFAULT_DOWN_BYTES: u64 = 25_000_000;
const PAYLOAD_BUF_LEN: usize = 1024 * 1024; // 1 MB shared incompressible payload buffer
const UPLOAD_DRAIN_BUF_LEN: usize = 256 * 1024;
pub const MAX_RECENT_EVENTS: usize = 2_000;
pub const MAX_GROUPED_EVENTS: usize = 2_000;
const GROUP_MERGE_WINDOW: Duration = Duration::from_secs(5);
const GROUP_LOOKBACK: usize = 8;

static INCOMPRESSIBLE_PAYLOAD: OnceLock<Vec<u8>> = OnceLock::new();

fn payload_buffer() -> &'static [u8] {
    INCOMPRESSIBLE_PAYLOAD.get_or_init(|| {
        let mut buf = vec![0u8; PAYLOAD_BUF_LEN];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut i = 0usize;
        while i + 8 <= buf.len() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            buf[i..i + 8].copy_from_slice(&state.to_le_bytes());
            i += 8;
        }
        buf
    })
}

/// Constant-time byte slice equality (no early exit on mismatch).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= ba ^ bb;
    }
    diff == 0
}

/// Constant-time ASCII case-insensitive equality (used for auto-generated 4-char pairing codes).
pub fn constant_time_eq_ascii_icase(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0).to_ascii_uppercase();
        let bb = b.get(i).copied().unwrap_or(0).to_ascii_uppercase();
        diff |= ba ^ bb;
    }
    diff == 0
}

/// Generate a 4-character unambiguous alphanumeric pairing code using OS randomness.
pub fn generate_pairing_code() -> String {
    let mut raw = [0u8; 4];
    let rng = SystemRandom::new();
    if rng.fill(&mut raw).is_err() {
        let mut seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x5A17_9E37_79B9_7F4A)
            ^ (std::process::id() as u64).rotate_left(17);
        for slot in &mut raw {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *slot = (seed & 0xff) as u8;
        }
    }
    raw.iter()
        .map(|&b| PAIRING_CODE_CHARSET[(b & 0x1f) as usize] as char)
        .collect()
}

/// Resolve effective bind address from `--bind`, `--lan`, and `--port`.
pub fn resolve_serve_bind(
    bind_arg: Option<&str>,
    lan: bool,
    port_override: Option<u16>,
) -> Result<String, String> {
    if lan && bind_arg.is_some() {
        return Err(
            "--lan cannot be combined with --bind; use --lan [--port PORT] or --bind ADDR[:PORT]"
                .to_string(),
        );
    }
    let port = port_override.unwrap_or(DEFAULT_SERVE_PORT);
    if port == 0 {
        return Err("--port must be between 1 and 65535".to_string());
    }
    if lan {
        return Ok(format!("0.0.0.0:{port}"));
    }
    let Some(raw) = bind_arg.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(format!("127.0.0.1:{port}"));
    };

    if let Ok(mut sa) = raw.parse::<SocketAddr>() {
        if let Some(p) = port_override {
            sa.set_port(p);
        }
        return Ok(sa.to_string());
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port).to_string());
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        return Ok(format!("{raw}:{port}"));
    }
    if let Some((host_part, port_part)) = raw.rsplit_once(':') {
        if !host_part.is_empty()
            && !port_part.is_empty()
            && port_part.chars().all(|c| c.is_ascii_digit())
        {
            let eff_port = match port_override {
                Some(p) => p,
                None => port_part
                    .parse::<u16>()
                    .map_err(|_| format!("invalid port in --bind '{raw}'"))?,
            };
            return Ok(format!("{host_part}:{eff_port}"));
        }
    }
    if !raw.contains(':') {
        return Ok(format!("{raw}:{port}"));
    }
    Err(format!(
        "invalid --bind value '{raw}' (expected ADDR or ADDR:PORT, e.g. 0.0.0.0:{DEFAULT_SERVE_PORT})"
    ))
}

#[derive(Debug, Clone)]
pub struct ServeConfig {
    pub bind: String,
    pub token: Option<String>,
    pub token_case_insensitive: bool,
    pub auto_generated_token: bool,
    pub auth_fail_delay_ms: u64,
    pub max_connections: usize,
    pub max_request_mb: u64,
    pub privacy: bool,
    pub no_color: bool,
    pub theme: String,
    pub as_json: bool,
}

impl Default for ServeConfig {
    fn default() -> Self {
        Self {
            bind: DEFAULT_SERVE_BIND.to_string(),
            token: None,
            token_case_insensitive: false,
            auto_generated_token: false,
            auth_fail_delay_ms: DEFAULT_AUTH_FAIL_DELAY_MS,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_request_mb: DEFAULT_MAX_REQUEST_MB,
            privacy: false,
            no_color: false,
            theme: "default".to_string(),
            as_json: false,
        }
    }
}

impl ServeConfig {
    pub fn auth_mode_label(&self) -> &'static str {
        if self.token.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            if self.auto_generated_token {
                "auto"
            } else {
                "token"
            }
        } else {
            "none"
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ServeEvent {
    pub ts: String,
    pub client: String,
    pub method: String,
    pub path: String,
    pub bytes: u64,
    pub status: u16,
    pub duration_ms: f64,
}

#[derive(Debug, Clone)]
pub struct ServeGroupedEvent {
    pub ts: String,
    pub client: String,
    pub method: String,
    pub path: String,
    pub bytes: u64,
    pub status: u16,
    pub count: u64,
    pub first_started_at: Instant,
    pub last_finished_at: Instant,
    pub single_duration_ms: f64,
}

impl ServeGroupedEvent {
    pub fn wall_duration_ms(&self) -> f64 {
        if self.count <= 1 {
            self.single_duration_ms
        } else {
            let span_ms = self
                .last_finished_at
                .saturating_duration_since(self.first_started_at)
                .as_secs_f64()
                * 1000.0;
            span_ms.max(self.single_duration_ms)
        }
    }
}

pub(crate) fn is_groupable_event(ev: &ServeEvent) -> bool {
    ev.status == 200 && (ev.path == "/__down" || ev.path == "/__up")
}

/// Coalesce consecutive `200 OK` `/__down` or `/__up` transfer chunks from the same client
/// within `GROUP_MERGE_WINDOW` into a single live-updating summary row while keeping
/// handshakes (`/__blip`) and errors (`401`, `413`, `503`, `405`) as distinct rows.
/// Returns `true` when a new row was pushed to front, `false` when merged into an existing row.
pub(crate) fn coalesce_grouped_event(
    q: &mut VecDeque<ServeGroupedEvent>,
    ev: &ServeEvent,
    now: Instant,
    max_len: usize,
) -> bool {
    let dur = Duration::from_secs_f64((ev.duration_ms / 1000.0).max(0.0));
    let started_at = now.checked_sub(dur).unwrap_or(now);

    if is_groupable_event(ev) {
        for row in q.iter_mut().take(GROUP_LOOKBACK) {
            if row.client == ev.client
                && row.method == ev.method
                && row.path == ev.path
                && row.status == ev.status
                && now.saturating_duration_since(row.last_finished_at) <= GROUP_MERGE_WINDOW
            {
                row.ts = ev.ts.clone();
                row.bytes = row.bytes.saturating_add(ev.bytes);
                row.count = row.count.saturating_add(1);
                if started_at < row.first_started_at {
                    row.first_started_at = started_at;
                }
                if now > row.last_finished_at {
                    row.last_finished_at = now;
                }
                if ev.duration_ms > row.single_duration_ms {
                    row.single_duration_ms = ev.duration_ms;
                }
                return false;
            }
        }
    }

    if q.len() >= max_len && max_len > 0 {
        q.pop_back();
    }
    q.push_front(ServeGroupedEvent {
        ts: ev.ts.clone(),
        client: ev.client.clone(),
        method: ev.method.clone(),
        path: ev.path.clone(),
        bytes: ev.bytes,
        status: ev.status,
        count: 1,
        first_started_at: started_at,
        last_finished_at: now,
        single_duration_ms: ev.duration_ms,
    });
    true
}

pub struct ServeStats {
    pub started_at: Instant,
    pub active_connections: AtomicUsize,
    pub peak_connections: AtomicUsize,
    pub total_connections: AtomicU64,
    pub total_requests: AtomicU64,
    pub rejected_auth: AtomicU64,
    pub rejected_limit: AtomicU64,
    pub bytes_sent: AtomicU64,
    pub bytes_received: AtomicU64,
    pub raw_event_seq: AtomicU64,
    pub grouped_event_seq: AtomicU64,
    pub recent_events: Mutex<VecDeque<ServeEvent>>,
    pub grouped_events: Mutex<VecDeque<ServeGroupedEvent>>,
    event_tx: Mutex<Option<mpsc::Sender<ServeEvent>>>,
}

impl ServeStats {
    fn new(event_tx: Option<mpsc::Sender<ServeEvent>>) -> Self {
        Self {
            started_at: Instant::now(),
            active_connections: AtomicUsize::new(0),
            peak_connections: AtomicUsize::new(0),
            total_connections: AtomicU64::new(0),
            total_requests: AtomicU64::new(0),
            rejected_auth: AtomicU64::new(0),
            rejected_limit: AtomicU64::new(0),
            bytes_sent: AtomicU64::new(0),
            bytes_received: AtomicU64::new(0),
            raw_event_seq: AtomicU64::new(0),
            grouped_event_seq: AtomicU64::new(0),
            recent_events: Mutex::new(VecDeque::with_capacity(256)),
            grouped_events: Mutex::new(VecDeque::with_capacity(256)),
            event_tx: Mutex::new(event_tx),
        }
    }

    fn record_event(&self, ev: ServeEvent) {
        let now = Instant::now();
        if let Ok(mut g) = self.grouped_events.lock() {
            if coalesce_grouped_event(&mut g, &ev, now, MAX_GROUPED_EVENTS) {
                self.grouped_event_seq.fetch_add(1, Ordering::Relaxed);
            }
        }
        if let Ok(mut q) = self.recent_events.lock() {
            if q.len() >= MAX_RECENT_EVENTS {
                q.pop_back();
            }
            q.push_front(ev.clone());
            self.raw_event_seq.fetch_add(1, Ordering::Relaxed);
        }
        if let Ok(guard) = self.event_tx.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.send(ev);
            }
        }
    }

    fn disable_event_stream(&self) {
        if let Ok(mut guard) = self.event_tx.lock() {
            *guard = None;
        }
    }
}

struct ActiveConnGuard {
    stats: Arc<ServeStats>,
}

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.stats
            .active_connections
            .fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct BlipServer {
    addr: SocketAddr,
    exposed: bool,
    stats: Arc<ServeStats>,
    stop_flag: Arc<AtomicBool>,
    event_rx: Option<mpsc::Receiver<ServeEvent>>,
    accept_handle: Option<thread::JoinHandle<()>>,
}

impl BlipServer {
    pub fn start(cfg: ServeConfig) -> Result<Self, String> {
        let listener = TcpListener::bind(&cfg.bind)
            .map_err(|e| format!("could not bind '{}': {e}", cfg.bind))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("failed to configure listener: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("failed to read local bind address: {e}"))?;
        let exposed = !addr.ip().is_loopback();

        // Warm shared 1 MB incompressible payload before first client arrives.
        let _ = payload_buffer();

        let (tx, rx) = mpsc::channel();
        let stats = Arc::new(ServeStats::new(Some(tx)));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = stop_flag.clone();
        let stats_bg = stats.clone();
        let cfg_bg = cfg.clone();

        let accept_handle = thread::spawn(move || {
            accept_loop(listener, cfg_bg, stats_bg, stop_bg);
        });

        Ok(Self {
            addr,
            exposed,
            stats,
            stop_flag,
            event_rx: Some(rx),
            accept_handle: Some(accept_handle),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn is_exposed(&self) -> bool {
        self.exposed
    }

    pub fn stats(&self) -> Arc<ServeStats> {
        self.stats.clone()
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop_flag.clone()
    }

    pub fn take_event_rx(&mut self) -> Option<mpsc::Receiver<ServeEvent>> {
        self.event_rx.take()
    }

    /// Drop the streaming channel when consumers read bounded ring buffers directly (TUI mode),
    /// ensuring zero unbounded channel growth across long-lived servers.
    pub fn disable_event_stream(&mut self) {
        self.stats.disable_event_stream();
        self.event_rx = None;
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        // Nudge listener in case OS wake takes a tick, then join accept loop cleanly.
        if let Some(h) = self.accept_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for BlipServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(
    listener: TcpListener,
    cfg: ServeConfig,
    stats: Arc<ServeStats>,
    stop_flag: Arc<AtomicBool>,
) {
    let max_conns = cfg.max_connections.clamp(1, 256);
    while !stop_flag.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, peer)) => {
                // Atomically reserve a connection slot (bounded concurrency).
                let mut acquired = false;
                loop {
                    let cur = stats.active_connections.load(Ordering::Relaxed);
                    if cur >= max_conns {
                        break;
                    }
                    if stats
                        .active_connections
                        .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                    {
                        acquired = true;
                        let new_cur = cur + 1;
                        let mut peak = stats.peak_connections.load(Ordering::Relaxed);
                        while new_cur > peak {
                            match stats.peak_connections.compare_exchange(
                                peak,
                                new_cur,
                                Ordering::Relaxed,
                                Ordering::Relaxed,
                            ) {
                                Ok(_) => break,
                                Err(p) => peak = p,
                            }
                        }
                        break;
                    }
                }

                if !acquired {
                    stats.rejected_limit.fetch_add(1, Ordering::Relaxed);
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let body = b"{\"error\":\"server busy\"}\n";
                    let hdr = format!(
                        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                    stats.record_event(ServeEvent {
                        ts: Local::now().format("%H:%M:%S").to_string(),
                        client: peer.ip().to_string(),
                        method: "CONN".to_string(),
                        path: "/".to_string(),
                        bytes: 0,
                        status: 503,
                        duration_ms: 0.0,
                    });
                    continue;
                }

                stats.total_connections.fetch_add(1, Ordering::Relaxed);
                let cfg_c = cfg.clone();
                let stats_c = stats.clone();
                let stop_c = stop_flag.clone();
                thread::spawn(move || {
                    let _guard = ActiveConnGuard {
                        stats: stats_c.clone(),
                    };
                    handle_connection(stream, peer, &cfg_c, &stats_c, &stop_c);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

struct ParsedRequest {
    method: String,
    target: String,
    version_is_10: bool,
    content_length: Option<u64>,
    is_chunked: bool,
    keep_alive: bool,
    auth_header: Option<String>,
    blip_token_header: Option<String>,
}

enum ReadReqResult {
    Request(ParsedRequest),
    Closed,
    BadRequest,
}

fn read_http_request(reader: &mut BufReader<TcpStream>) -> ReadReqResult {
    let mut req_line = String::new();
    match reader.read_line(&mut req_line) {
        Ok(0) => return ReadReqResult::Closed,
        Ok(_) => {}
        Err(_) => return ReadReqResult::Closed,
    }
    let trimmed = req_line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return ReadReqResult::BadRequest;
    }
    let mut parts = trimmed.split_whitespace();
    let Some(method) = parts.next() else {
        return ReadReqResult::BadRequest;
    };
    let Some(target) = parts.next() else {
        return ReadReqResult::BadRequest;
    };
    let version = parts.next().unwrap_or("HTTP/1.1");
    let version_is_10 = version.eq_ignore_ascii_case("HTTP/1.0");

    let mut total_bytes = req_line.len();
    let mut header_count = 0usize;
    let mut content_length: Option<u64> = None;
    let mut is_chunked = false;
    let mut conn_hdr: Option<String> = None;
    let mut auth_header: Option<String> = None;
    let mut blip_token_header: Option<String> = None;

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return ReadReqResult::Closed,
            Ok(n) => {
                total_bytes += n;
                if total_bytes > MAX_HEADER_BYTES {
                    return ReadReqResult::BadRequest;
                }
            }
            Err(_) => return ReadReqResult::Closed,
        }
        let h = line.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_LINES {
            return ReadReqResult::BadRequest;
        }
        if let Some((name, val)) = h.split_once(':') {
            let k = name.trim();
            let v = val.trim();
            if k.eq_ignore_ascii_case("content-length") {
                if let Ok(len) = v.parse::<u64>() {
                    content_length = Some(len);
                } else {
                    return ReadReqResult::BadRequest;
                }
            } else if k.eq_ignore_ascii_case("transfer-encoding") {
                if v.to_ascii_lowercase().contains("chunked") {
                    is_chunked = true;
                }
            } else if k.eq_ignore_ascii_case("connection") {
                conn_hdr = Some(v.to_ascii_lowercase());
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_header = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("x-blip-token") {
                blip_token_header = Some(v.to_string());
            }
        }
    }

    let keep_alive = match conn_hdr.as_deref() {
        Some(c) if c.contains("close") => false,
        Some(c) if c.contains("keep-alive") => true,
        _ => !version_is_10,
    };

    ReadReqResult::Request(ParsedRequest {
        method: method.to_ascii_uppercase(),
        target: target.to_string(),
        version_is_10,
        content_length,
        is_chunked,
        keep_alive,
        auth_header,
        blip_token_header,
    })
}

fn check_request_auth(
    req: &ParsedRequest,
    expected_token: Option<&str>,
    case_insensitive: bool,
) -> bool {
    let Some(expected) = expected_token.map(str::trim).filter(|t| !t.is_empty()) else {
        return true;
    };
    let expected_bytes = expected.as_bytes();
    let eq = |a: &[u8], b: &[u8]| -> bool {
        if case_insensitive {
            constant_time_eq_ascii_icase(a, b)
        } else {
            constant_time_eq(a, b)
        }
    };
    if let Some(ref x_tok) = req.blip_token_header {
        if eq(x_tok.trim().as_bytes(), expected_bytes) {
            return true;
        }
    }
    if let Some(ref auth) = req.auth_header {
        let trimmed = auth.trim();
        if let Some(bearer) = trimmed
            .strip_prefix("Bearer ")
            .or_else(|| trimmed.strip_prefix("bearer "))
        {
            if eq(bearer.trim().as_bytes(), expected_bytes) {
                return true;
            }
        }
    }
    false
}

fn parse_bytes_query(query: Option<&str>) -> Option<u64> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k.eq_ignore_ascii_case("bytes") {
                return v.trim().parse::<u64>().ok();
            }
        }
    }
    None
}

fn write_simple_response(
    writer: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    body: &[u8],
    keep_alive: bool,
    extra_header: Option<&str>,
) -> io::Result<()> {
    let conn = if keep_alive { "keep-alive" } else { "close" };
    let mut hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nServer: blip/{VERSION}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: {conn}\r\n",
        body.len()
    );
    if let Some(ct) = content_type {
        hdr.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if let Some(eh) = extra_header {
        hdr.push_str(eh);
        if !eh.ends_with("\r\n") {
            hdr.push_str("\r\n");
        }
    }
    hdr.push_str("\r\n");
    writer.write_all(hdr.as_bytes())?;
    if !body.is_empty() {
        writer.write_all(body)?;
    }
    writer.flush()
}

fn drain_chunked_body(
    reader: &mut BufReader<TcpStream>,
    max_bytes: u64,
    stats: &ServeStats,
    stop_flag: &AtomicBool,
    scratch: &mut [u8],
) -> Result<u64, u16> {
    let mut total: u64 = 0;
    loop {
        if stop_flag.load(Ordering::Relaxed) {
            return Err(503);
        }
        let mut size_line = String::new();
        match reader.read_line(&mut size_line) {
            Ok(0) | Err(_) => return Err(400),
            Ok(_) => {}
        }
        let hex_part = size_line
            .trim_end_matches(['\r', '\n'])
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let Ok(chunk_len) = u64::from_str_radix(hex_part, 16) else {
            return Err(400);
        };
        if chunk_len == 0 {
            // Drain trailing CRLF / optional trailers until empty line
            loop {
                let mut tr = String::new();
                match reader.read_line(&mut tr) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tr.trim_end_matches(['\r', '\n']).is_empty() {
                            break;
                        }
                    }
                }
            }
            return Ok(total);
        }
        if total.saturating_add(chunk_len) > max_bytes {
            return Err(413);
        }
        let mut rem = chunk_len;
        while rem > 0 {
            let want = (rem as usize).min(scratch.len());
            match reader.read(&mut scratch[..want]) {
                Ok(0) | Err(_) => return Err(400),
                Ok(n) => {
                    rem -= n as u64;
                    total += n as u64;
                    stats.bytes_received.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        // Consume CRLF terminating this chunk
        let mut crlf = [0u8; 2];
        if reader.read_exact(&mut crlf).is_err() {
            return Err(400);
        }
    }
}

fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    cfg: &ServeConfig,
    stats: &Arc<ServeStats>,
    stop_flag: &Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(IDLE_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IDLE_IO_TIMEOUT));

    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::with_capacity(64 * 1024, stream);
    let max_request_bytes = cfg.max_request_mb.clamp(10, 2000) * 1_000_000;
    let client_ip = peer.ip().to_string();
    let mut drain_buf: Option<Vec<u8>> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        let req = match read_http_request(&mut reader) {
            ReadReqResult::Request(r) => r,
            ReadReqResult::Closed => break,
            ReadReqResult::BadRequest => {
                let _ = write_simple_response(
                    &mut writer,
                    400,
                    "Bad Request",
                    Some("application/json"),
                    b"{\"error\":\"bad request\"}\n",
                    false,
                    None,
                );
                break;
            }
        };

        let t0 = Instant::now();
        stats.total_requests.fetch_add(1, Ordering::Relaxed);

        let (path, query) = match req.target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (req.target.as_str(), None),
        };

        if !check_request_auth(&req, cfg.token.as_deref(), cfg.token_case_insensitive) {
            stats.rejected_auth.fetch_add(1, Ordering::Relaxed);
            if cfg.auth_fail_delay_ms > 0 {
                thread::sleep(Duration::from_millis(cfg.auth_fail_delay_ms));
            }
            let _ = write_simple_response(
                &mut writer,
                401,
                "Unauthorized",
                Some("application/json"),
                b"{\"error\":\"unauthorized\"}\n",
                false,
                Some("WWW-Authenticate: Bearer realm=\"blip\""),
            );
            stats.record_event(ServeEvent {
                ts: Local::now().format("%H:%M:%S").to_string(),
                client: client_ip.clone(),
                method: req.method,
                path: path.to_string(),
                bytes: 0,
                status: 401,
                duration_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0,
            });
            break;
        }

        let keep_alive = req.keep_alive && !req.version_is_10;

        match path {
            "/__blip" => {
                if req.method != "GET" && req.method != "HEAD" {
                    let _ = write_simple_response(
                        &mut writer,
                        405,
                        "Method Not Allowed",
                        Some("application/json"),
                        b"{\"error\":\"method not allowed\"}\n",
                        false,
                        Some("Allow: GET, HEAD"),
                    );
                    break;
                }
                let body = serde_json::json!({
                    "service": "blip",
                    "version": VERSION,
                    "protocol": "http/1.1",
                    "max_request_mb": cfg.max_request_mb,
                    "auth_required": cfg.token.as_deref().is_some_and(|t| !t.trim().is_empty()),
                    "auth_mode": cfg.auth_mode_label(),
                    "endpoints": {
                        "ping": "/__ping",
                        "down": "/__down",
                        "up": "/__up",
                    },
                })
                .to_string()
                    + "\n";
                let write_res = if req.method == "HEAD" {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nServer: blip/{VERSION}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: {}\r\n\r\n",
                        body.len(),
                        if keep_alive { "keep-alive" } else { "close" }
                    );
                    writer
                        .write_all(hdr.as_bytes())
                        .and_then(|_| writer.flush())
                } else {
                    write_simple_response(
                        &mut writer,
                        200,
                        "OK",
                        Some("application/json"),
                        body.as_bytes(),
                        keep_alive,
                        None,
                    )
                };
                stats.record_event(ServeEvent {
                    ts: Local::now().format("%H:%M:%S").to_string(),
                    client: client_ip.clone(),
                    method: req.method,
                    path: "/__blip".to_string(),
                    bytes: body.len() as u64,
                    status: 200,
                    duration_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0,
                });
                if write_res.is_err() || !keep_alive {
                    break;
                }
            }
            "/__ping" => {
                if req.method != "GET" && req.method != "HEAD" {
                    let _ = write_simple_response(
                        &mut writer,
                        405,
                        "Method Not Allowed",
                        Some("application/json"),
                        b"{\"error\":\"method not allowed\"}\n",
                        false,
                        Some("Allow: GET, HEAD"),
                    );
                    break;
                }
                if write_simple_response(&mut writer, 200, "OK", None, b"", keep_alive, None)
                    .is_err()
                    || !keep_alive
                {
                    break;
                }
            }
            "/__down" => {
                if req.method != "GET" && req.method != "HEAD" {
                    let _ = write_simple_response(
                        &mut writer,
                        405,
                        "Method Not Allowed",
                        Some("application/json"),
                        b"{\"error\":\"method not allowed\"}\n",
                        false,
                        Some("Allow: GET, HEAD"),
                    );
                    break;
                }
                let requested = parse_bytes_query(query).unwrap_or(DEFAULT_DOWN_BYTES);
                if requested > max_request_bytes {
                    let body = format!(
                        "{{\"error\":\"requested bytes exceed --max-request-mb ({} MB)\"}}\n",
                        cfg.max_request_mb
                    );
                    let _ = write_simple_response(
                        &mut writer,
                        413,
                        "Payload Too Large",
                        Some("application/json"),
                        body.as_bytes(),
                        false,
                        None,
                    );
                    stats.record_event(ServeEvent {
                        ts: Local::now().format("%H:%M:%S").to_string(),
                        client: client_ip.clone(),
                        method: req.method,
                        path: "/__down".to_string(),
                        bytes: requested,
                        status: 413,
                        duration_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0,
                    });
                    break;
                }

                let conn_str = if keep_alive { "keep-alive" } else { "close" };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nServer: blip/{VERSION}\r\nContent-Type: application/octet-stream\r\nCache-Control: no-store\r\nContent-Length: {requested}\r\nConnection: {conn_str}\r\n\r\n"
                );
                if writer.write_all(hdr.as_bytes()).is_err() {
                    break;
                }
                let mut sent: u64 = 0;
                let mut io_ok = true;
                if req.method == "GET" && requested > 0 {
                    let buf = payload_buffer();
                    let mut remaining = requested;
                    while remaining > 0 {
                        if stop_flag.load(Ordering::Relaxed) {
                            io_ok = false;
                            break;
                        }
                        let step = (remaining as usize).min(buf.len());
                        match writer.write(&buf[..step]) {
                            Ok(0) | Err(_) => {
                                io_ok = false;
                                break;
                            }
                            Ok(n) => {
                                remaining -= n as u64;
                                sent += n as u64;
                                stats.bytes_sent.fetch_add(n as u64, Ordering::Relaxed);
                            }
                        }
                    }
                }
                if io_ok && writer.flush().is_err() {
                    io_ok = false;
                }
                if sent > 0 {
                    stats.record_event(ServeEvent {
                        ts: Local::now().format("%H:%M:%S").to_string(),
                        client: client_ip.clone(),
                        method: req.method,
                        path: "/__down".to_string(),
                        bytes: sent,
                        status: 200,
                        duration_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0,
                    });
                }
                if !io_ok || !keep_alive {
                    break;
                }
            }
            "/__up" => {
                if req.method != "POST" {
                    let _ = write_simple_response(
                        &mut writer,
                        405,
                        "Method Not Allowed",
                        Some("application/json"),
                        b"{\"error\":\"method not allowed\"}\n",
                        false,
                        Some("Allow: POST"),
                    );
                    break;
                }
                let scratch = drain_buf.get_or_insert_with(|| vec![0u8; UPLOAD_DRAIN_BUF_LEN]);
                let drain_result: Result<u64, u16> = if req.is_chunked {
                    drain_chunked_body(&mut reader, max_request_bytes, stats, stop_flag, scratch)
                } else {
                    let len = req.content_length.unwrap_or(0);
                    if len > max_request_bytes {
                        Err(413)
                    } else {
                        let mut rem = len;
                        let mut got = 0u64;
                        let mut err_code = None;
                        while rem > 0 {
                            if stop_flag.load(Ordering::Relaxed) {
                                err_code = Some(503);
                                break;
                            }
                            let want = (rem as usize).min(scratch.len());
                            match reader.read(&mut scratch[..want]) {
                                Ok(0) | Err(_) => {
                                    err_code = Some(400);
                                    break;
                                }
                                Ok(n) => {
                                    rem -= n as u64;
                                    got += n as u64;
                                    stats.bytes_received.fetch_add(n as u64, Ordering::Relaxed);
                                }
                            }
                        }
                        match err_code {
                            Some(c) => Err(c),
                            None => Ok(got),
                        }
                    }
                };

                match drain_result {
                    Ok(received) => {
                        let ok = write_simple_response(
                            &mut writer,
                            200,
                            "OK",
                            None,
                            b"",
                            keep_alive,
                            None,
                        )
                        .is_ok();
                        if received > 0 {
                            stats.record_event(ServeEvent {
                                ts: Local::now().format("%H:%M:%S").to_string(),
                                client: client_ip.clone(),
                                method: req.method,
                                path: "/__up".to_string(),
                                bytes: received,
                                status: 200,
                                duration_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round()
                                    / 10.0,
                            });
                        }
                        if !ok || !keep_alive {
                            break;
                        }
                    }
                    Err(413) => {
                        let body = format!(
                            "{{\"error\":\"upload exceeds --max-request-mb ({} MB)\"}}\n",
                            cfg.max_request_mb
                        );
                        let _ = write_simple_response(
                            &mut writer,
                            413,
                            "Payload Too Large",
                            Some("application/json"),
                            body.as_bytes(),
                            false,
                            None,
                        );
                        stats.record_event(ServeEvent {
                            ts: Local::now().format("%H:%M:%S").to_string(),
                            client: client_ip.clone(),
                            method: req.method,
                            path: "/__up".to_string(),
                            bytes: req.content_length.unwrap_or(0),
                            status: 413,
                            duration_ms: (t0.elapsed().as_secs_f64() * 1000.0 * 10.0).round()
                                / 10.0,
                        });
                        break;
                    }
                    Err(_) => break,
                }
            }
            _ => {
                let _ = write_simple_response(
                    &mut writer,
                    404,
                    "Not Found",
                    Some("application/json"),
                    b"{\"error\":\"not found\"}\n",
                    keep_alive,
                    None,
                );
                if !keep_alive {
                    break;
                }
            }
        }
    }
}

fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_duration_human(ms: f64) -> String {
    if ms >= 60_000.0 {
        let secs = (ms / 1000.0).round() as u64;
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else if ms >= 1_000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        format!("{ms:.1} ms")
    }
}

fn format_uptime(d: Duration) -> String {
    let secs = d.as_secs();
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h:02}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m:02}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

fn build_serve_client_hints(
    addr: SocketAddr,
    cfg: &ServeConfig,
    lan_ip: Option<&str>,
    tailscale_ip: Option<&str>,
    masked: bool,
) -> Vec<(String, String)> {
    let tok_suffix = match cfg.token.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(tok) if cfg.auto_generated_token => {
            if masked {
                format!(" --token {MASK_ASCII}")
            } else {
                format!(" --token {tok}")
            }
        }
        Some(_) => " --token <TOKEN>".to_string(),
        None => String::new(),
    };
    let port = addr.port();
    let mut hints = Vec::new();
    if addr.ip().is_unspecified() {
        if let Some(ip) = lan_ip {
            let disp = if masked { MASK_ASCII } else { ip };
            hints.push((
                "LAN".to_string(),
                format!("blip --server http://{disp}:{port}{tok_suffix}"),
            ));
        }
        if let Some(ts) = tailscale_ip {
            let disp = if masked { MASK_ASCII } else { ts };
            hints.push((
                "Tailscale".to_string(),
                format!("blip --server http://{disp}:{port}{tok_suffix}"),
            ));
        }
        if hints.is_empty() {
            hints.push((
                "Client".to_string(),
                format!("blip --server http://<host-ip>:{port}{tok_suffix}"),
            ));
        }
    } else {
        let host_port = if masked {
            format!("{MASK_ASCII}:{port}")
        } else {
            addr.to_string()
        };
        hints.push((
            "Client".to_string(),
            format!("blip --server http://{host_port}{tok_suffix}"),
        ));
    }
    hints
}

pub fn run_serve(cfg: ServeConfig, headless_cli: bool) -> i32 {
    if headless_cli || cfg.as_json || !io::stdout().is_terminal() {
        run_serve_cli(cfg)
    } else {
        run_serve_tui(cfg)
    }
}

pub fn run_serve_cli(cfg: ServeConfig) -> i32 {
    let mut server = match BlipServer::start(cfg.clone()) {
        Ok(s) => s,
        Err(e) => {
            if cfg.as_json {
                println!(
                    "{}",
                    serde_json::json!({ "event": "error", "ok": false, "error": e })
                );
            } else {
                eprintln!("blip: --serve: {e}");
            }
            return 1;
        }
    };

    let stop = server.stop_flag();
    let _ = ctrlc::set_handler(move || {
        stop.store(true, Ordering::Relaxed);
    });

    let has_auth = cfg.token.as_deref().is_some_and(|t| !t.trim().is_empty());
    let addr = server.addr();
    let exposed = server.is_exposed();
    let stats = server.stats();
    let rx = server.take_event_rx();
    let (lan_ip, tailscale_ip) = if addr.ip().is_unspecified() {
        detect_serve_advertised_ips()
    } else {
        (None, None)
    };

    let is_tty = io::stdout().is_terminal();
    let use_color = is_tty && !cfg.no_color && std::env::var("NO_COLOR").is_err() && !cfg.as_json;
    let out = CliPrinter::new(use_color, is_tty, &cfg.theme);

    if cfg.as_json {
        let mut obj = serde_json::json!({
            "event": "listening",
            "version": VERSION,
            "bind": addr.to_string(),
            "auth": has_auth,
            "auth_mode": cfg.auth_mode_label(),
            "exposed": exposed,
            "max_connections": cfg.max_connections,
            "max_request_mb": cfg.max_request_mb,
        });
        if let Some(map) = obj.as_object_mut() {
            if cfg.auto_generated_token && !cfg.privacy {
                if let Some(ref code) = cfg.token {
                    map.insert(
                        "pairing_code".to_string(),
                        serde_json::Value::String(code.clone()),
                    );
                }
            }
            if !cfg.privacy {
                if let Some(ref ip) = lan_ip {
                    map.insert("lan_ip".to_string(), serde_json::Value::String(ip.clone()));
                }
                if let Some(ref ts) = tailscale_ip {
                    map.insert(
                        "tailscale_ip".to_string(),
                        serde_json::Value::String(ts.clone()),
                    );
                }
            }
        }
        println!("{obj}");
        let _ = io::stdout().flush();
    } else {
        let listen_disp = if cfg.privacy {
            format!("http://{}:{}", MASK_ASCII, addr.port())
        } else {
            format!("http://{addr}")
        };
        println!(
            "{}",
            out.style(
                &format!("blip v{VERSION} server listening on {listen_disp}"),
                &["accent", "bold"]
            )
        );
        if cfg.auto_generated_token {
            let code_disp = if cfg.privacy {
                MASK_ASCII.to_string()
            } else {
                cfg.token.clone().unwrap_or_default()
            };
            println!(
                "  {} {} {}",
                out.style("Token    :", &["muted"]),
                out.style(&code_disp, &["accent", "bold"]),
                out.style("(auto-generated · case-insensitive)", &["muted"])
            );
        } else if has_auth {
            println!(
                "  {} {}",
                out.style("Auth     :", &["muted"]),
                out.style(
                    "Token required (Authorization: Bearer / X-Blip-Token)",
                    &["down"]
                )
            );
        } else {
            println!(
                "  {} {}",
                out.style("Auth     :", &["muted"]),
                out.style("Open (--no-auth)", &["warn"])
            );
        }
        println!(
            "  {} max {} connections · max {} MB/request · endpoints: /__blip /__ping /__down /__up",
            out.style("Limits   :", &["muted"]),
            cfg.max_connections,
            cfg.max_request_mb
        );
        if exposed && !has_auth {
            println!(
                "  {}",
                out.style(
                    "WARNING: Listening on non-loopback address with --no-auth (pass --token or omit --no-auth to restrict access)",
                    &["warn", "bold"]
                )
            );
        } else if exposed && cfg.auto_generated_token {
            println!(
                "  {}",
                out.style(
                    "Tip: For public internet exposure, pass a longer --token <SECRET> (4-char code is ideal for LAN/VPN).",
                    &["muted"]
                )
            );
        }
        for (lbl, cmd) in build_serve_client_hints(
            addr,
            &cfg,
            lan_ip.as_deref(),
            tailscale_ip.as_deref(),
            cfg.privacy,
        ) {
            println!(
                "  {} {}",
                out.style(&format!("{lbl:<9}:"), &["muted"]),
                out.style(&cmd, &["white"])
            );
        }
        println!("{}", out.style("Press Ctrl-C to stop.", &["muted"]));
        let _ = io::stdout().flush();
    }

    let stop_check = server.stop_flag();
    while !stop_check.load(Ordering::Relaxed) {
        if let Some(ref ch) = rx {
            match ch.recv_timeout(Duration::from_millis(150)) {
                Ok(mut ev) => {
                    if cfg.privacy {
                        ev.client = MASK_ASCII.to_string();
                    }
                    if cfg.as_json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "event": "request",
                                "ts": ev.ts,
                                "client": ev.client,
                                "method": ev.method,
                                "path": ev.path,
                                "bytes": ev.bytes,
                                "status": ev.status,
                                "duration_ms": ev.duration_ms,
                            })
                        );
                    } else {
                        let st_col = if ev.status < 400 { "down" } else { "warn" };
                        println!(
                            "{} {:<15} {:<4} {:<8} {:>9}  {:>7.1} ms  {}",
                            out.style(&format!("[{}]", ev.ts), &["muted"]),
                            out.style(&ev.client, &["white"]),
                            out.style(&ev.method, &["accent"]),
                            out.style(&ev.path, &["white"]),
                            out.style(&format_bytes_human(ev.bytes), &["muted"]),
                            ev.duration_ms,
                            out.style(&ev.status.to_string(), &[st_col, "bold"]),
                        );
                    }
                    let _ = io::stdout().flush();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            thread::sleep(Duration::from_millis(150));
        }
    }

    server.stop();
    let uptime = stats.started_at.elapsed();
    let total_reqs = stats.total_requests.load(Ordering::Relaxed);
    let sent = stats.bytes_sent.load(Ordering::Relaxed);
    let recv = stats.bytes_received.load(Ordering::Relaxed);

    if cfg.as_json {
        println!(
            "{}",
            serde_json::json!({
                "event": "shutdown",
                "uptime_secs": uptime.as_secs(),
                "total_requests": total_reqs,
                "bytes_sent": sent,
                "bytes_received": recv,
            })
        );
    } else {
        println!(
            "{}",
            out.style(
                &format!(
                    "Stopped blip server (uptime {}, {} requests, served {}, received {}).",
                    format_uptime(uptime),
                    total_reqs,
                    format_bytes_human(sent),
                    format_bytes_human(recv),
                ),
                &["muted"]
            )
        );
    }
    0
}

struct ServeTuiState {
    theme: String,
    privacy: bool,
    no_color: bool,
    unit: SpeedUnit,
    grouped_view: bool,
    selected_idx: usize,
    scroll_offset: usize,
    last_seen_seq: u64,
    last_vis_h: usize,
    last_sample_at: Instant,
    last_sent: u64,
    last_recv: u64,
    cur_down_mbps: f64,
    cur_up_mbps: f64,
    peak_down_mbps: f64,
    peak_up_mbps: f64,
    down_samples: Vec<f64>,
    up_samples: Vec<f64>,
}

impl ServeTuiState {
    fn active_seq(&self, stats: &ServeStats) -> u64 {
        if self.grouped_view {
            stats.grouped_event_seq.load(Ordering::Relaxed)
        } else {
            stats.raw_event_seq.load(Ordering::Relaxed)
        }
    }

    fn active_len(&self, stats: &ServeStats) -> usize {
        if self.grouped_view {
            stats.grouped_events.lock().map(|q| q.len()).unwrap_or(0)
        } else {
            stats.recent_events.lock().map(|q| q.len()).unwrap_or(0)
        }
    }

    /// Maintain live auto-follow at row 0, or freeze the user's reading position when scrolled down
    /// as new rows arrive at the top.
    fn sync_scroll_for_new_events(&mut self, cur_seq: u64, total_len: usize) {
        let added = cur_seq.saturating_sub(self.last_seen_seq) as usize;
        if added > 0 {
            if self.selected_idx > 0 || self.scroll_offset > 0 {
                let max_idx = total_len.saturating_sub(1);
                self.selected_idx = self.selected_idx.saturating_add(added).min(max_idx);
                self.scroll_offset = self.scroll_offset.saturating_add(added).min(max_idx);
            }
            self.last_seen_seq = cur_seq;
        }
        self.clamp_viewport(total_len);
    }

    fn clamp_viewport(&mut self, total_len: usize) {
        if total_len == 0 {
            self.selected_idx = 0;
            self.scroll_offset = 0;
            return;
        }
        let max_idx = total_len - 1;
        if self.selected_idx > max_idx {
            self.selected_idx = max_idx;
        }
        let vis_h = self.last_vis_h.max(1);
        if self.selected_idx < self.scroll_offset {
            self.scroll_offset = self.selected_idx;
        } else if self.selected_idx >= self.scroll_offset + vis_h {
            self.scroll_offset = self.selected_idx + 1 - vis_h;
        }
        let max_scroll = total_len.saturating_sub(vis_h);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    fn is_paused(&self) -> bool {
        self.selected_idx > 0 || self.scroll_offset > 0
    }
}

fn run_serve_tui(cfg: ServeConfig) -> i32 {
    let mut server = match BlipServer::start(cfg.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("blip: --serve: {e}");
            return 1;
        }
    };
    server.disable_event_stream();
    let stop = server.stop_flag();
    let _ = ctrlc::set_handler(move || {
        stop.store(true, Ordering::Relaxed);
    });

    #[cfg(windows)]
    let _input = crate::windows::ConsoleMode::interactive_input();
    if let Err(e) = enable_raw_mode() {
        eprintln!("blip: TUI error: {e}");
        server.stop();
        return 1;
    }
    let mut stdout = io::stdout();
    if let Err(e) = execute!(stdout, EnterAlternateScreen) {
        let _ = disable_raw_mode();
        eprintln!("blip: TUI error: {e}");
        server.stop();
        return 1;
    }
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            let _ = disable_raw_mode();
            let _ = execute!(io::stdout(), LeaveAlternateScreen);
            eprintln!("blip: TUI error: {e}");
            server.stop();
            return 1;
        }
    };

    let mut ui = ServeTuiState {
        theme: cfg.theme.clone(),
        privacy: cfg.privacy,
        no_color: cfg.no_color,
        unit: SpeedUnit::Auto,
        grouped_view: true,
        selected_idx: 0,
        scroll_offset: 0,
        last_seen_seq: 0,
        last_vis_h: 10,
        last_sample_at: Instant::now(),
        last_sent: 0,
        last_recv: 0,
        cur_down_mbps: 0.0,
        cur_up_mbps: 0.0,
        peak_down_mbps: 0.0,
        peak_up_mbps: 0.0,
        down_samples: Vec::new(),
        up_samples: Vec::new(),
    };

    let stats = server.stats();
    let stop_check = server.stop_flag();
    let addr = server.addr();
    let exposed = server.is_exposed();
    let has_auth = cfg.token.as_deref().is_some_and(|t| !t.trim().is_empty());
    let (lan_ip, tailscale_ip) = if addr.ip().is_unspecified() {
        detect_serve_advertised_ips()
    } else {
        (None, None)
    };

    let res = (|| -> io::Result<()> {
        while !stop_check.load(Ordering::Relaxed) {
            let now = Instant::now();
            let dt = now.duration_since(ui.last_sample_at).as_secs_f64();
            if dt >= 0.10 {
                let s_now = stats.bytes_sent.load(Ordering::Relaxed);
                let r_now = stats.bytes_received.load(Ordering::Relaxed);
                let ds = s_now.saturating_sub(ui.last_sent);
                let dr = r_now.saturating_sub(ui.last_recv);
                ui.cur_down_mbps = (ds as f64 * 8.0) / (dt * 1_000_000.0);
                ui.cur_up_mbps = (dr as f64 * 8.0) / (dt * 1_000_000.0);
                if ui.cur_down_mbps > ui.peak_down_mbps {
                    ui.peak_down_mbps = ui.cur_down_mbps;
                }
                if ui.cur_up_mbps > ui.peak_up_mbps {
                    ui.peak_up_mbps = ui.cur_up_mbps;
                }
                ui.down_samples.push(ui.cur_down_mbps);
                if ui.down_samples.len() > 96 {
                    ui.down_samples.remove(0);
                }
                ui.up_samples.push(ui.cur_up_mbps);
                if ui.up_samples.len() > 96 {
                    ui.up_samples.remove(0);
                }
                ui.last_sent = s_now;
                ui.last_recv = r_now;
                ui.last_sample_at = now;
            }

            let cur_seq = ui.active_seq(&stats);
            let total_len = ui.active_len(&stats);
            ui.sync_scroll_for_new_events(cur_seq, total_len);

            terminal.draw(|f| {
                render_serve_tui(
                    f,
                    &mut ui,
                    &cfg,
                    &stats,
                    addr,
                    exposed,
                    has_auth,
                    lan_ip.as_deref(),
                    tailscale_ip.as_deref(),
                );
            })?;

            if event::poll(Duration::from_millis(40))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press {
                        let total_len = ui.active_len(&stats);
                        let max_idx = total_len.saturating_sub(1);
                        let page = ui.last_vis_h.max(1);
                        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                        match key.code {
                            KeyCode::Char('q' | 'Q') | KeyCode::Esc => {
                                stop_check.store(true, Ordering::Relaxed);
                                break;
                            }
                            KeyCode::Char('c') if ctrl => {
                                stop_check.store(true, Ordering::Relaxed);
                                break;
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                ui.selected_idx = ui.selected_idx.saturating_sub(1);
                                ui.clamp_viewport(total_len);
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                if total_len > 0 {
                                    ui.selected_idx = (ui.selected_idx + 1).min(max_idx);
                                    ui.clamp_viewport(total_len);
                                }
                            }
                            KeyCode::PageUp => {
                                ui.selected_idx = ui.selected_idx.saturating_sub(page);
                                ui.clamp_viewport(total_len);
                            }
                            KeyCode::Char('u') if ctrl => {
                                ui.selected_idx = ui.selected_idx.saturating_sub(page);
                                ui.clamp_viewport(total_len);
                            }
                            KeyCode::PageDown => {
                                if total_len > 0 {
                                    ui.selected_idx = (ui.selected_idx + page).min(max_idx);
                                    ui.clamp_viewport(total_len);
                                }
                            }
                            KeyCode::Char('d') if ctrl => {
                                if total_len > 0 {
                                    ui.selected_idx = (ui.selected_idx + page).min(max_idx);
                                    ui.clamp_viewport(total_len);
                                }
                            }
                            KeyCode::Home | KeyCode::Char('g') => {
                                ui.selected_idx = 0;
                                ui.scroll_offset = 0;
                                ui.last_seen_seq = ui.active_seq(&stats);
                            }
                            KeyCode::End | KeyCode::Char('G') => {
                                ui.selected_idx = max_idx;
                                ui.clamp_viewport(total_len);
                            }
                            KeyCode::Char('v' | 'V') => {
                                ui.grouped_view = !ui.grouped_view;
                                ui.selected_idx = 0;
                                ui.scroll_offset = 0;
                                ui.last_seen_seq = ui.active_seq(&stats);
                            }
                            KeyCode::Char('c' | 'C') => {
                                ui.theme = next_theme(&ui.theme).to_string();
                            }
                            KeyCode::Char('p' | 'P') => {
                                ui.privacy = !ui.privacy;
                            }
                            KeyCode::Char('m' | 'M') => {
                                ui.unit = ui.unit.toggle();
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    })();

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    server.stop();

    if let Err(e) = res {
        eprintln!("blip: TUI error: {e}");
        return 1;
    }
    0
}

#[allow(clippy::too_many_arguments)]
fn render_serve_tui(
    f: &mut Frame,
    ui: &mut ServeTuiState,
    cfg: &ServeConfig,
    stats: &ServeStats,
    addr: SocketAddr,
    exposed: bool,
    has_auth: bool,
    lan_ip: Option<&str>,
    tailscale_ip: Option<&str>,
) {
    let area = f.area();
    let colors = TuiColors::from_theme(&ui.theme, ui.no_color);
    let border_type = if use_unicode() {
        BorderType::Rounded
    } else {
        BorderType::Plain
    };

    if area.width < 60 || area.height < 18 {
        f.render_widget(
            Paragraph::new(format!(
                "blip --serve listening on http://{addr} (enlarge terminal or use --cli)"
            ))
            .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }

    let root = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(7),
            Constraint::Length(6),
            Constraint::Min(6),
            Constraint::Length(1),
        ])
        .split(area);

    // 1. Header: Logo left + Server Profile right
    let hdr_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(26), Constraint::Min(30)])
        .split(root[0]);

    let logo = build_logo_lines("●");
    let mut logo_lines: Vec<Line<'static>> = logo
        .into_iter()
        .map(|l| {
            Line::from(Span::styled(
                to_ascii(&l),
                Style::default()
                    .fg(colors.white)
                    .add_modifier(Modifier::BOLD),
            ))
        })
        .collect();
    logo_lines.push(Line::from(vec![
        Span::styled("by picogeeks ", Style::default().fg(colors.muted)),
        Span::styled(
            "SERVE",
            Style::default()
                .fg(colors.accent)
                .add_modifier(Modifier::BOLD),
        ),
    ]));
    f.render_widget(Paragraph::new(logo_lines), hdr_cols[0]);

    let active = stats.active_connections.load(Ordering::Relaxed);
    let peak = stats.peak_connections.load(Ordering::Relaxed);
    let total_reqs = stats.total_requests.load(Ordering::Relaxed);
    let auth_rej = stats.rejected_auth.load(Ordering::Relaxed);
    let uptime = format_uptime(stats.started_at.elapsed());

    let auth_line = if cfg.auto_generated_token {
        let code_disp = if ui.privacy {
            MASK_VISUAL.to_string()
        } else {
            cfg.token.clone().unwrap_or_default()
        };
        Line::from(vec![
            Span::styled("Token    ", Style::default().fg(colors.muted)),
            Span::styled(
                code_disp,
                Style::default()
                    .fg(colors.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                to_ascii("  (auto · case-insensitive)"),
                Style::default().fg(colors.muted),
            ),
        ])
    } else if has_auth {
        Line::from(vec![
            Span::styled("Auth     ", Style::default().fg(colors.muted)),
            Span::styled(
                "Protected (--token)",
                Style::default()
                    .fg(colors.down)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else if exposed {
        Line::from(vec![
            Span::styled("Auth     ", Style::default().fg(colors.muted)),
            Span::styled(
                "OPEN on non-loopback (--no-auth)",
                Style::default()
                    .fg(colors.warn)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("Auth     ", Style::default().fg(colors.muted)),
            Span::styled("Open (--no-auth)", Style::default().fg(colors.muted)),
        ])
    };

    let bind_disp = if ui.privacy {
        format!("http://{}:{}", MASK_VISUAL, addr.port())
    } else {
        format!("http://{addr}")
    };
    let client_hints = build_serve_client_hints(addr, cfg, lan_ip, tailscale_ip, ui.privacy);
    let profile_inner_w = hdr_cols[1].width.saturating_sub(4) as usize;
    let primary_cmd_full = client_hints
        .first()
        .map(|(_, c)| c.clone())
        .unwrap_or_else(|| format!("blip --server http://{addr}"));
    let primary_cmd = if 9 + primary_cmd_full.chars().count() <= profile_inner_w {
        primary_cmd_full
    } else {
        // Compact form for narrow 80-col terminals (full command also appears in Recent Requests)
        primary_cmd_full
            .strip_prefix("blip --server ")
            .unwrap_or(&primary_cmd_full)
            .to_string()
    };
    let streams_text = if profile_inner_w >= 54 {
        (
            format!(
                "{active} active / {peak} peak / {} max",
                cfg.max_connections
            ),
            format!("   Cap: {} MB/req", cfg.max_request_mb),
        )
    } else {
        (
            format!("{active}/{peak}/{} cur/pk/max", cfg.max_connections),
            format!("  Cap {} MB", cfg.max_request_mb),
        )
    };
    let profile_lines = vec![
        Line::from(vec![
            Span::styled("Listen   ", Style::default().fg(colors.muted)),
            Span::styled(
                bind_disp,
                Style::default()
                    .fg(colors.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("   Uptime: {uptime}"),
                Style::default().fg(colors.muted),
            ),
        ]),
        auth_line,
        Line::from(vec![
            Span::styled("Connect  ", Style::default().fg(colors.muted)),
            Span::styled(primary_cmd, Style::default().fg(colors.white)),
        ]),
        Line::from(vec![
            Span::styled("Streams  ", Style::default().fg(colors.muted)),
            Span::styled(streams_text.0, Style::default().fg(colors.white)),
            Span::styled(streams_text.1, Style::default().fg(colors.muted)),
        ]),
        Line::from(vec![
            Span::styled("Requests ", Style::default().fg(colors.muted)),
            Span::styled(total_reqs.to_string(), Style::default().fg(colors.white)),
            Span::styled(
                format!("   401 rejected: {auth_rej}"),
                Style::default().fg(if auth_rej > 0 {
                    colors.warn
                } else {
                    colors.muted
                }),
            ),
        ]),
    ];
    let profile_block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .padding(Padding::horizontal(1))
        .border_style(Style::default().fg(if exposed && !has_auth {
            colors.warn
        } else {
            colors.accent
        }))
        .title(Span::styled(
            format!(" BLIP SERVER v{VERSION} "),
            Style::default()
                .fg(colors.accent)
                .add_modifier(Modifier::BOLD),
        ));
    f.render_widget(
        Paragraph::new(profile_lines).block(profile_block),
        hdr_cols[1],
    );

    // 2. Live throughput cards (Serving ↓ client download / Receiving ↑ client upload)
    let cards = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(root[1]);

    let render_card = |f: &mut Frame,
                       rect: Rect,
                       title: &str,
                       cur_mbps: f64,
                       peak_mbps: f64,
                       total_bytes: u64,
                       samples: &[f64],
                       col: ratatui::style::Color| {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(border_type)
            .padding(Padding::horizontal(1))
            .border_style(Style::default().fg(col))
            .title(Span::styled(
                to_ascii(title),
                Style::default().fg(col).add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(rect);
        f.render_widget(block, rect);
        if inner.height < 3 {
            return;
        }
        let (num, unit_str) = format_speed_parts(cur_mbps, ui.unit, false);
        let (p_num, p_unit) = format_speed_parts(peak_mbps, ui.unit, false);
        let total_str = format_bytes_human(total_bytes);
        let detail_txt = if inner.width >= 44 {
            format!("   Peak {p_num} {p_unit}   Total {total_str}")
        } else {
            to_ascii(&format!(" · Pk {p_num} {p_unit} · {total_str}"))
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!("{num} {unit_str}"),
                    Style::default().fg(col).add_modifier(Modifier::BOLD),
                ),
                Span::styled(detail_txt, Style::default().fg(colors.muted)),
            ])),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        let spark_w = (inner.width as usize).max(8);
        let tail = if samples.len() > spark_w {
            &samples[samples.len() - spark_w..]
        } else {
            samples
        };
        let spark = render_sparkline_live(tail, Some(peak_mbps.max(10.0)), 0.0);
        f.render_widget(
            Paragraph::new(Span::styled(spark, Style::default().fg(col))),
            Rect::new(inner.x, inner.y + 2.min(inner.height - 1), inner.width, 1),
        );
    };

    render_card(
        f,
        cards[0],
        " ↓ SERVING (CLIENT DOWNLOAD) ",
        ui.cur_down_mbps,
        ui.peak_down_mbps,
        stats.bytes_sent.load(Ordering::Relaxed),
        &ui.down_samples,
        colors.down,
    );
    render_card(
        f,
        cards[1],
        " ↑ RECEIVING (CLIENT UPLOAD) ",
        ui.cur_up_mbps,
        ui.peak_up_mbps,
        stats.bytes_received.load(Ordering::Relaxed),
        &ui.up_samples,
        colors.up,
    );

    // 3. Recent Requests Log Table (smart grouped bursts or bounded raw ring buffer, scrollable)
    let est_vis_h = root[2].height.saturating_sub(3) as usize;
    ui.last_vis_h = est_vis_h.max(1);

    // Copy ONLY the visible window from the bounded ring buffer (O(vis_h) per frame, zero full clones)
    struct DisplayLogRow {
        ts: String,
        client: String,
        method: String,
        endpoint: String,
        bytes: u64,
        duration_ms: f64,
        status: u16,
    }
    let (total_rows, total_ever, page_rows): (usize, u64, Vec<DisplayLogRow>) = if ui.grouped_view {
        let total_ever = stats.grouped_event_seq.load(Ordering::Relaxed);
        if let Ok(q) = stats.grouped_events.lock() {
            let n = q.len();
            ui.clamp_viewport(n);
            let slice = q
                .iter()
                .skip(ui.scroll_offset)
                .take(ui.last_vis_h)
                .map(|g| {
                    let ep = if g.count > 1 {
                        to_ascii(&format!("{} ×{}", g.path, g.count))
                    } else {
                        g.path.clone()
                    };
                    DisplayLogRow {
                        ts: g.ts.clone(),
                        client: g.client.clone(),
                        method: g.method.clone(),
                        endpoint: ep,
                        bytes: g.bytes,
                        duration_ms: g.wall_duration_ms(),
                        status: g.status,
                    }
                })
                .collect();
            (n, total_ever, slice)
        } else {
            (0, total_ever, Vec::new())
        }
    } else {
        let total_ever = stats.raw_event_seq.load(Ordering::Relaxed);
        if let Ok(q) = stats.recent_events.lock() {
            let n = q.len();
            ui.clamp_viewport(n);
            let slice = q
                .iter()
                .skip(ui.scroll_offset)
                .take(ui.last_vis_h)
                .map(|ev| DisplayLogRow {
                    ts: ev.ts.clone(),
                    client: ev.client.clone(),
                    method: ev.method.clone(),
                    endpoint: ev.path.clone(),
                    bytes: ev.bytes,
                    duration_ms: ev.duration_ms,
                    status: ev.status,
                })
                .collect();
            (n, total_ever, slice)
        } else {
            (0, total_ever, Vec::new())
        }
    };

    let mode_lbl = if ui.grouped_view { "Grouped" } else { "Raw" };
    let title_sep = if use_unicode() { " · " } else { " | " };
    let mut log_title_spans = vec![
        Span::styled(
            " RECENT REQUESTS ",
            Style::default()
                .fg(colors.white)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(title_sep, Style::default().fg(colors.muted)),
        Span::styled(
            format!("[V] {mode_lbl} "),
            Style::default()
                .fg(colors.accent)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if ui.is_paused() && total_rows > 0 {
        log_title_spans.push(Span::styled(title_sep, Style::default().fg(colors.muted)));
        log_title_spans.push(Span::styled(
            "PAUSED ([Home] Live) ",
            Style::default()
                .fg(colors.warn)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let mut log_block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .padding(Padding::horizontal(1))
        .border_style(Style::default().fg(if ui.is_paused() && total_rows > 0 {
            colors.accent
        } else {
            colors.muted
        }))
        .title(Line::from(log_title_spans));

    if total_rows > 0 {
        let start_row = (ui.scroll_offset + 1).min(total_rows);
        let end_row = (ui.scroll_offset + page_rows.len()).min(total_rows);
        let cap_note = if total_ever as usize > total_rows {
            format!(" (last {total_rows} of {total_ever})")
        } else {
            String::new()
        };
        let pos_txt = to_ascii(&format!(" {start_row}–{end_row} / {total_rows}{cap_note} "));
        log_block = log_block.title_top(
            Line::from(Span::styled(pos_txt, Style::default().fg(colors.muted)))
                .alignment(Alignment::Right),
        );
    }

    let log_inner = log_block.inner(root[2]);
    f.render_widget(log_block, root[2]);

    if log_inner.height >= 2 {
        let hdr = format!(
            "{:<9} {:<16} {:<5} {:<14} {:>9} {:>9}  {}",
            "Time", "Client", "Verb", "Endpoint", "Size", "Duration", "Status"
        );
        f.render_widget(
            Paragraph::new(Span::styled(
                hdr,
                Style::default()
                    .fg(colors.muted)
                    .add_modifier(Modifier::BOLD),
            )),
            Rect::new(log_inner.x, log_inner.y, log_inner.width, 1),
        );

        let vis_h = log_inner.height.saturating_sub(1) as usize;
        if page_rows.is_empty() {
            let mut wait_lines: Vec<Line<'static>> = Vec::new();
            for (lbl, cmd) in &client_hints {
                wait_lines.push(Line::from(vec![
                    Span::styled(
                        format!("Waiting ({lbl}): "),
                        Style::default().fg(colors.muted),
                    ),
                    Span::styled(cmd.clone(), Style::default().fg(colors.white)),
                ]));
            }
            if wait_lines.is_empty() {
                wait_lines.push(Line::from(Span::styled(
                    format!("Waiting for clients... run `blip --server http://{addr}`"),
                    Style::default().fg(colors.muted),
                )));
            }
            let avail_h = (vis_h as u16).min(wait_lines.len() as u16);
            f.render_widget(
                Paragraph::new(wait_lines),
                Rect::new(log_inner.x, log_inner.y + 1, log_inner.width, avail_h),
            );
        } else {
            let show_selection = ui.is_paused() || total_rows > vis_h;
            for (idx, ev) in page_rows.iter().take(vis_h).enumerate() {
                let abs_idx = ui.scroll_offset + idx;
                let selected = show_selection && abs_idx == ui.selected_idx;
                let client_disp: String = if ui.privacy {
                    MASK_VISUAL.to_string()
                } else {
                    ev.client.chars().take(16).collect()
                };
                let ep_disp: String = ev.endpoint.chars().take(14).collect();
                let dur_disp = format_duration_human(ev.duration_ms);
                let st_col = if ev.status < 400 {
                    colors.down
                } else {
                    colors.warn
                };
                let bg = if selected {
                    Some(colors.select_bg)
                } else {
                    None
                };
                let mk_st = |fg: ratatui::style::Color, bold: bool| -> Style {
                    let mut s = Style::default().fg(fg);
                    if let Some(b) = bg {
                        s = s.bg(b);
                    }
                    if bold {
                        s = s.add_modifier(Modifier::BOLD);
                    }
                    s
                };
                let row_cells = [
                    (format!("{:<9} ", ev.ts), mk_st(colors.muted, false)),
                    (format!("{client_disp:<16} "), mk_st(colors.white, selected)),
                    (format!("{:<5} ", ev.method), mk_st(colors.accent, false)),
                    (format!("{ep_disp:<14} "), mk_st(colors.white, selected)),
                    (
                        format!("{:>9} ", format_bytes_human(ev.bytes)),
                        mk_st(colors.muted, false),
                    ),
                    (format!("{dur_disp:>9}  "), mk_st(colors.muted, false)),
                    (ev.status.to_string(), mk_st(st_col, true)),
                ];
                let used_w: usize = row_cells.iter().map(|(s, _)| s.chars().count()).sum();
                let mut spans: Vec<Span<'static>> = row_cells
                    .into_iter()
                    .map(|(s, st)| Span::styled(s, st))
                    .collect();
                if selected && (log_inner.width as usize) > used_w {
                    spans.push(Span::styled(
                        " ".repeat((log_inner.width as usize) - used_w),
                        Style::default().bg(colors.select_bg),
                    ));
                }
                f.render_widget(
                    Paragraph::new(Line::from(spans)),
                    Rect::new(
                        log_inner.x,
                        log_inner.y + 1 + idx as u16,
                        log_inner.width,
                        1,
                    ),
                );
            }
        }
    }

    // 4. Footer (responsive for 80-col and wide terminals)
    let footer = if area.width >= 96 {
        let priv_lbl = if ui.privacy {
            "P Privacy (ON)"
        } else {
            "P Privacy"
        };
        to_ascii(&format!(
            "↑↓/PgUp/PgDn Scroll   Home Live   V {mode_lbl}   {priv_lbl}   M Units   C Theme   Q Stop"
        ))
    } else {
        let priv_lbl = if ui.privacy { "P Priv(ON)" } else { "P Priv" };
        to_ascii(&format!(
            "↑↓ Scroll  Home Live  V {mode_lbl}  {priv_lbl}  M Unit  C Theme  Q Stop"
        ))
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            footer,
            Style::default().fg(colors.muted),
        )))
        .centered(),
        root[3],
    );
}
