#!/usr/bin/env python3
"""Health-check, apply 2-strike hysteresis, and Ed25519-sign the blip trusted server registry.

Zero third-party Python packages required (uses stdlib + `openssl` CLI for Ed25519).
"""

from __future__ import annotations

import argparse
import base64
import concurrent.futures
import datetime as dt
import ipaddress
import json
import pathlib
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from typing import Any

USER_AGENT = "blip-registry-healthcheck/1.0"
ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")
REQUIRED_FIELDS = ("id", "name", "country", "location", "provider", "host", "ping_url", "down_url")
VALID_PROVIDERS = {"cloudflare", "http", "librespeed", "blip"}


def is_public_ip(ip_str: str) -> bool:
    ip = ipaddress.ip_address(ip_str)
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped is not None:
        ip = ip.ipv4_mapped
    if isinstance(ip, ipaddress.IPv4Address):
        octets = ip.packed
        is_cgnat = octets[0] == 100 and (octets[1] & 0b1100_0000) == 64
        is_bench = octets[0] == 198 and octets[1] in (18, 19)
        is_reserved = octets[0] == 0 or octets[0] >= 240
        return not (
            ip.is_private
            or ip.is_loopback
            or ip.is_link_local
            or ip.is_multicast
            or ip.is_unspecified
            or ip.is_reserved
            or is_cgnat
            or is_bench
            or is_reserved
        )
    return not (
        ip.is_private
        or ip.is_loopback
        or ip.is_link_local
        or ip.is_multicast
        or ip.is_unspecified
        or ip.is_reserved
        or ip.is_site_local
    )


def validate_https_url(url: str, field_name: str) -> str:
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme != "https":
        raise ValueError(f"{field_name} must use https:// (got {url!r})")
    if not parsed.hostname:
        raise ValueError(f"{field_name} missing hostname ({url!r})")
    if parsed.username or parsed.password or parsed.fragment:
        raise ValueError(f"{field_name} must not contain userinfo or fragments ({url!r})")
    if parsed.port not in (None, 443):
        raise ValueError(f"{field_name} must use standard HTTPS port 443 (got {parsed.port})")
    return parsed.hostname


def resolve_and_check_public_dns(hostname: str) -> None:
    infos = socket.getaddrinfo(hostname, 443, type=socket.SOCK_STREAM)
    if not infos:
        raise ValueError(f"DNS returned no records for {hostname}")
    for info in infos:
        ip_str = info[4][0]
        if not is_public_ip(ip_str):
            raise ValueError(f"SSRF guard blocked non-public IP {ip_str} for {hostname}")


def probe_entry(entry: dict[str, Any], timeout: float) -> tuple[bool, float | None, str | None]:
    """Validate URLs, Anti-SSRF DNS resolution, TLS, ping_url, and down_url."""
    try:
        for f in REQUIRED_FIELDS:
            if not str(entry.get(f, "")).strip():
                return False, None, f"missing required field '{f}'"
        if entry["provider"] not in VALID_PROVIDERS:
            return False, None, f"invalid provider {entry['provider']!r}"

        hosts = {
            validate_https_url(entry["ping_url"], "ping_url"),
            validate_https_url(entry["down_url"], "down_url"),
        }
        up_url = str(entry.get("up_url", "")).strip()
        if up_url:
            hosts.add(validate_https_url(up_url, "up_url"))
        for h in hosts:
            resolve_and_check_public_dns(h)

        ctx = ssl.create_default_context()
        # 1. Ping probe
        t0 = time.monotonic()
        ping_req = urllib.request.Request(
            entry["ping_url"],
            headers={"User-Agent": USER_AGENT, "Cache-Control": "no-cache"},
        )
        with urllib.request.urlopen(ping_req, timeout=timeout, context=ctx) as resp:
            if resp.status not in (200, 204):
                return False, None, f"ping HTTP {resp.status}"
            resp.read(1024)
        rtt_ms = round((time.monotonic() - t0) * 1000.0, 1)

        # 2. Download sanity probe (small slice so we never waste mirror bandwidth)
        down_url = entry["down_url"]
        if entry["provider"] == "cloudflare":
            probe_url = f"{down_url}?bytes=65536"
            headers = {"User-Agent": USER_AGENT, "Cache-Control": "no-cache"}
        else:
            probe_url = down_url
            headers = {
                "User-Agent": USER_AGENT,
                "Range": "bytes=0-65535",
                "Cache-Control": "no-cache",
            }
        dl_req = urllib.request.Request(probe_url, headers=headers)
        with urllib.request.urlopen(dl_req, timeout=timeout, context=ctx) as resp:
            if resp.status not in (200, 206):
                return False, None, f"down HTTP {resp.status}"
            chunk = resp.read(8192)
            if len(chunk) < 1024:
                return False, None, f"down payload too small ({len(chunk)} bytes)"
        return True, rtt_ms, None
    except Exception as exc:
        return False, None, str(exc)


def apply_hysteresis(
    sources: list[dict[str, Any]],
    probe_results: dict[str, tuple[bool, float | None, str | None]],
    prior_strikes: dict[str, int],
    max_strikes: int = 2,
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """Apply 2-strike failure hysteresis so a single transient blip never drops a mirror."""
    active: list[dict[str, Any]] = []
    dropped: list[dict[str, Any]] = []

    for src in sources:
        sid = src["id"]
        ok, rtt_ms, err = probe_results.get(sid, (False, None, "no probe result"))
        prev = int(prior_strikes.get(sid, 0))

        clean_entry: dict[str, Any] = {
            "id": sid,
            "name": src["name"],
            "country": src["country"].upper(),
            "continent": src.get("continent", "GLOBAL").upper(),
            "location": src["location"],
            "provider": src["provider"],
            "host": src["host"],
            "ping_url": src["ping_url"],
            "down_url": src["down_url"],
            "up_url": src.get("up_url", ""),
        }
        if src.get("capacity"):
            clean_entry["capacity"] = str(src["capacity"])

        if ok:
            clean_entry["strikes"] = 0
            clean_entry["status"] = "healthy"
            if rtt_ms is not None:
                clean_entry["ci_rtt_ms"] = rtt_ms
            active.append(clean_entry)
        else:
            strikes = prev + 1
            if strikes < max_strikes:
                clean_entry["strikes"] = strikes
                clean_entry["status"] = "degraded"
                active.append(clean_entry)
            else:
                dropped.append(
                    {
                        "id": sid,
                        "strikes": strikes,
                        "last_error": (err or "probe failed")[:200],
                    }
                )
    return active, dropped


def load_prior_strikes(prior_file: pathlib.Path | None, prior_url: str | None) -> dict[str, int]:
    raw_text: str | None = None
    if prior_file and prior_file.is_file():
        raw_text = prior_file.read_text(encoding="utf-8")
    elif prior_url:
        try:
            req = urllib.request.Request(prior_url, headers={"User-Agent": USER_AGENT})
            with urllib.request.urlopen(req, timeout=8) as resp:
                if resp.status == 200:
                    raw_text = resp.read(2 * 1024 * 1024).decode("utf-8", errors="replace")
        except Exception as exc:
            print(f"note: prior registry unavailable at {prior_url} ({exc}); starting fresh", file=sys.stderr)
    if not raw_text:
        return {}
    try:
        data = json.loads(raw_text)
    except Exception:
        return {}
    strikes: dict[str, int] = {}
    for item in data.get("servers", []):
        if isinstance(item, dict) and item.get("id"):
            strikes[str(item["id"])] = int(item.get("strikes", 0))
    for item in data.get("dropped", []):
        if isinstance(item, dict) and item.get("id"):
            strikes[str(item["id"])] = int(item.get("strikes", 2))
    return strikes


def find_openssl() -> str:
    found = shutil.which("openssl")
    if found:
        return found
    for candidate in (
        r"C:\Program Files\Git\usr\bin\openssl.exe",
        r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe",
    ):
        if pathlib.Path(candidate).is_file():
            return candidate
    return "openssl"


def pubkey_hex_from_private_pem(key_pem: pathlib.Path) -> str:
    der = subprocess.check_output(
        [find_openssl(), "pkey", "-in", str(key_pem), "-pubout", "-outform", "DER"],
        stderr=subprocess.PIPE,
    )
    if len(der) != 44 or der[:12] != ED25519_SPKI_PREFIX:
        raise ValueError("signing key is not a valid Ed25519 private key")
    return der[12:].hex()


def pubkey_pem_from_hex(pubkey_hex: str) -> bytes:
    raw = bytes.fromhex(pubkey_hex.strip())
    if len(raw) != 32:
        raise ValueError("Ed25519 public key must be 32 bytes (64 hex chars)")
    der = ED25519_SPKI_PREFIX + raw
    b64 = base64.b64encode(der).decode("ascii")
    return f"-----BEGIN PUBLIC KEY-----\n{b64}\n-----END PUBLIC KEY-----\n".encode("ascii")


def sign_file_ed25519(payload_path: pathlib.Path, key_pem: pathlib.Path, sig_path: pathlib.Path) -> str:
    pub_hex = pubkey_hex_from_private_pem(key_pem)
    with tempfile.TemporaryDirectory() as tmp:
        raw_sig = pathlib.Path(tmp) / "sig.bin"
        subprocess.check_call(
            [
                find_openssl(),
                "pkeyutl",
                "-sign",
                "-rawin",
                "-inkey",
                str(key_pem),
                "-in",
                str(payload_path),
                "-out",
                str(raw_sig),
            ],
            stderr=subprocess.PIPE,
        )
        sig_bytes = raw_sig.read_bytes()
        if len(sig_bytes) != 64:
            raise ValueError(f"unexpected Ed25519 signature length: {len(sig_bytes)}")
        sig_b64 = base64.b64encode(sig_bytes).decode("ascii") + "\n"
        sig_path.write_bytes(sig_b64.encode("ascii"))
    verify_file_ed25519(payload_path, sig_path, pub_hex)
    return pub_hex


def verify_file_ed25519(payload_path: pathlib.Path, sig_path: pathlib.Path, pubkey_hex: str) -> None:
    sig_bytes = base64.b64decode(sig_path.read_text(encoding="utf-8").strip())
    if len(sig_bytes) != 64:
        raise ValueError(f"invalid Ed25519 signature length: {len(sig_bytes)}")
    with tempfile.TemporaryDirectory() as tmp:
        pub_pem = pathlib.Path(tmp) / "pub.pem"
        raw_sig = pathlib.Path(tmp) / "sig.bin"
        pub_pem.write_bytes(pubkey_pem_from_hex(pubkey_hex))
        raw_sig.write_bytes(sig_bytes)
        subprocess.check_call(
            [
                find_openssl(),
                "pkeyutl",
                "-verify",
                "-rawin",
                "-pubin",
                "-inkey",
                str(pub_pem),
                "-sigfile",
                str(raw_sig),
                "-in",
                str(payload_path),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Health-check and Ed25519-sign blip server registry.")
    parser.add_argument("--sources", type=pathlib.Path, default=pathlib.Path("registry/sources.json"))
    parser.add_argument("--output", type=pathlib.Path, default=pathlib.Path("docs/registry/servers.json"))
    parser.add_argument("--sig-output", type=pathlib.Path, default=None)
    parser.add_argument("--prior-file", type=pathlib.Path, default=None)
    parser.add_argument("--prior-url", type=str, default=None)
    parser.add_argument("--sign-key", type=pathlib.Path, default=None)
    parser.add_argument("--timeout", type=float, default=6.0)
    parser.add_argument("--workers", type=int, default=12)
    parser.add_argument("--allow-degraded", action="store_true")
    parser.add_argument("--verify", type=pathlib.Path, default=None, help="Verify an existing servers.json file")
    parser.add_argument("--sig", type=pathlib.Path, default=None, help="Signature file for --verify")
    parser.add_argument("--pubkey-hex", type=str, default=None, help="Expected 64-hex Ed25519 public key")
    args = parser.parse_args()

    if args.verify:
        sig_path = args.sig or args.verify.with_suffix(args.verify.suffix + ".sig")
        if not args.pubkey_hex:
            data = json.loads(args.verify.read_text(encoding="utf-8"))
            pub_hex = data.get("public_key_hex")
        else:
            pub_hex = args.pubkey_hex
        if not pub_hex:
            print("error: --pubkey-hex required", file=sys.stderr)
            return 2
        verify_file_ed25519(args.verify, sig_path, pub_hex)
        print(f"OK: verified Ed25519 signature for {args.verify}")
        return 0

    src_doc = json.loads(args.sources.read_text(encoding="utf-8"))
    sources = src_doc.get("servers", [])
    if not sources:
        print("error: registry sources list is empty", file=sys.stderr)
        return 1

    # Ensure unique IDs
    seen_ids: set[str] = set()
    for s in sources:
        sid = s["id"]
        if sid in seen_ids:
            print(f"error: duplicate server id '{sid}' in {args.sources}", file=sys.stderr)
            return 1
        seen_ids.add(sid)

    prior_strikes = load_prior_strikes(args.prior_file, args.prior_url)

    probe_results: dict[str, tuple[bool, float | None, str | None]] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.workers)) as pool:
        futs = {pool.submit(probe_entry, s, args.timeout): s["id"] for s in sources}
        for fut in concurrent.futures.as_completed(futs):
            sid = futs[fut]
            probe_results[sid] = fut.result()

    healthy_count = sum(1 for ok, _, _ in probe_results.values() if ok)
    for s in sources:
        sid = s["id"]
        ok, rtt, err = probe_results[sid]
        if ok:
            print(f"  [OK]   {sid:<16} {s['country']:<4} {s.get('capacity', '--'):<7} {rtt:>6.1f} ms")
        else:
            print(f"  [FAIL] {sid:<16} {s['country']:<4} {err}")

    if not args.allow_degraded and healthy_count < max(1, int(len(sources) * 0.4)):
        print(
            f"error: only {healthy_count}/{len(sources)} servers passed; aborting to avoid publishing degraded registry",
            file=sys.stderr,
        )
        return 1

    active, dropped = apply_hysteresis(sources, probe_results, prior_strikes, max_strikes=2)
    pub_hex = pubkey_hex_from_private_pem(args.sign_key) if args.sign_key else None

    out_doc: dict[str, Any] = {
        "schema_version": 1,
        "generated_at": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "healthy_count": healthy_count,
        "total_sources": len(sources),
        "servers": active,
        "dropped": dropped,
    }
    if pub_hex:
        out_doc["public_key_hex"] = pub_hex

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes((json.dumps(out_doc, indent=2) + "\n").encode("utf-8"))

    sig_path = args.sig_output or args.output.with_suffix(args.output.suffix + ".sig")
    if args.sign_key:
        sign_file_ed25519(args.output, args.sign_key, sig_path)
        print(
            f"Published {len(active)} active ({healthy_count} healthy, {len(dropped)} dropped) -> {args.output} + {sig_path}"
        )
    else:
        print(
            f"Published unsigned {len(active)} active ({healthy_count} healthy, {len(dropped)} dropped) -> {args.output}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
