#!/usr/bin/env python3
"""Seed a throwaway SQLite database with plausible v0.10.0 demo runs for README recordings.

This is a *recording helper only*. It exists so the VHS tapes in this folder can render
a populated HISTORY table (including Jitter, Bloat, Loss, p95, Hint, and blip Score) and
sparklines without exposing the real user's `~/.blip/history.db`.

Usage:
    python3 assets/seed_demo_db.py assets/demo.db

Never point this at your real history database.
"""

from __future__ import annotations

import sqlite3
import sys
from pathlib import Path

SCHEMA = """
CREATE TABLE IF NOT EXISTS results (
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
)
"""

ISP = "Airtel Xstream Fiber"
LOCATION = "Hyderabad, IN"
IP = "203.0.113.42"  # RFC 5737 TEST-NET-3 — reserved for documentation
IFACE = "Wi-Fi (en0)"

# Ordered oldest -> newest so SQLite AUTOINCREMENT IDs (#1 -> #9) align chronologically
# when displayed newest-first (`ID DESC`) alongside a freshly recorded Run #10.
# (tested_at, ping, down, up, down_mb, up_mb, vpn, edge, server,
#  jitter, loss, d_lat, u_lat, grade, d_p95, u_p95, d_jit, u_jit, gw_idle, gw_d, gw_u, diag)
ROWS = [
    (
        "2026-12-18 22:59", 13.9, 178.91, 151.77, 194.0, 172.0, "", "HYD", "cloudflare",
        2.6, 0.0, 34.5, 54.0, "B", 49.0, 74.0, 6.2, 9.4, None, None, None, None,
    ),
    (
        "2026-12-19 17:44", 18.3, 141.66, 118.20, 162.0, 142.0, "utun4", "BLR", "cloudflare",
        11.4, 1.0, 165.0, 452.0, "F", 240.0, 580.0, 38.5, 74.2, 3.0, 18.0, 24.0,
        "Mixed — both router (+21 ms) and ISP added lag",
    ),
    (
        "2026-12-19 21:26", 12.7, 212.40, 189.85, 226.0, 208.0, "", "HYD", "cloudflare",
        1.2, 0.0, 16.0, 17.1, "A+", 20.0, 23.0, 1.8, 2.1, 1.9, 2.4, 2.6,
        "Clean — neither your router nor ISP added lag under load",
    ),
    (
        "2026-12-20 18:51", 16.9, 155.10, 134.44, 174.0, 156.0, "", "HYD", "cloudflare",
        7.2, 0.5, 118.0, 290.0, "D", 180.0, 365.0, 24.0, 46.8, 2.8, 5.1, 7.2,
        "Likely upstream — ISP/modem lag; router stayed fast (+4 ms)",
    ),
    (
        "2026-12-20 22:42", 12.4, 196.21, 176.14, 210.0, 194.0, "", "HYD", "cloudflare",
        1.8, 0.0, 24.0, 31.5, "A", 31.0, 44.0, 3.9, 5.2, None, None, None, None,
    ),
    (
        "2026-12-21 19:33", 15.6, 168.44, 148.11, 186.0, 168.0, "", "HYD", "cloudflare",
        5.8, 0.0, 72.1, 148.0, "C", 112.0, 210.0, 16.4, 28.1, 2.5, 11.0, 38.0,
        "Likely local — Wi-Fi/router (+36 ms); ISP looks fine, try Ethernet",
    ),
    (
        "2026-12-21 23:05", 13.2, 184.55, 164.08, 202.0, 186.0, "utun4", "BOM", "cloudflare",
        3.4, 0.0, 44.0, 62.5, "B", 61.0, 88.0, 8.7, 12.6, 2.2, 4.0, 5.2,
        "Likely upstream — ISP/modem lag; router stayed fast (+3 ms)",
    ),
    (
        "2026-12-22 20:07", 14.1, 192.77, 171.30, 208.0, 192.0, "", "HYD", "cloudflare",
        2.1, 0.0, 28.4, 39.2, "A", 36.0, 52.0, 4.5, 6.8, 2.4, 3.5, 4.1,
        "Clean — neither your router nor ISP added lag under load",
    ),
    (
        "2026-12-22 22:18", 11.8, 204.03, 184.62, 218.0, 204.0, "", "HYD", "cloudflare",
        1.4, 0.0, 15.2, 16.0, "A+", 19.5, 22.1, 1.6, 1.9, 2.1, 2.8, 3.0,
        "Clean — neither your router nor ISP added lag under load",
    ),
]


def main() -> int:
    db = Path(sys.argv[1] if len(sys.argv) > 1 else "assets/demo.db")
    if db.exists():
        db.unlink()
    db.parent.mkdir(parents=True, exist_ok=True)

    conn = sqlite3.connect(db)
    conn.execute(SCHEMA)
    conn.executemany(
        """
        INSERT INTO results (
            tested_at, ping_ms, download_mbps, upload_mbps,
            isp, location, ip, iface, vpn, down_mb, up_mb, edge, server,
            jitter_ms, packet_loss_pct, ping_min_ms, ping_max_ms, loss_source,
            down_latency_ms, up_latency_ms, bufferbloat_grade,
            down_lat_mean_ms, down_lat_p95_ms, down_lat_max_ms, down_lat_jitter_ms,
            up_lat_mean_ms, up_lat_p95_ms, up_lat_max_ms, up_lat_jitter_ms,
            gw_idle_ms, gw_down_ms, gw_up_ms, diagnosis
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        [
            (
                tested_at, ping, down, up,
                ISP, LOCATION, IP, IFACE, vpn, d_mb, u_mb, edge, server,
                jitter, loss, round(ping * 0.85, 1), round(ping * 1.35, 1), "icmp",
                d_lat, u_lat, grade,
                round(d_lat * 1.08, 1), d_p95, round(d_p95 * 1.18, 1), d_jit,
                round(u_lat * 1.08, 1), u_p95, round(u_p95 * 1.16, 1), u_jit,
                gw_idle, gw_d, gw_u, diag,
            )
            for (
                tested_at, ping, down, up, d_mb, u_mb, vpn, edge, server,
                jitter, loss, d_lat, u_lat, grade, d_p95, u_p95, d_jit, u_jit,
                gw_idle, gw_d, gw_u, diag,
            ) in ROWS
        ],
    )
    conn.commit()
    conn.close()
    print(f"Seeded {len(ROWS)} v0.10.0 demo runs into {db}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
