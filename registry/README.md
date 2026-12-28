# `blip` Trusted Server Registry

This directory maintains the curated list of **verified** public speed-test servers used by `blip`'s `[G]` Server Picker, `--list-servers`, and geo-aware `--fastest`.

## How It Works

```text
registry/sources.json (human-reviewed PRs)
        │
        ▼  Daily 04:00 UTC + on merge to main (.github/workflows/server-registry.yml)
scripts/check_server_registry.py
  • Validates HTTPS-only (port 443) + public DNS (Anti-SSRF)
  • Probes ping_url + 64 KB download slice
  • Applies 2-strike failure hysteresis (1 transient failure keeps node; 2 drops it)
  • Signs servers.json with Ed25519 (GitHub Secret: BLIP_REGISTRY_SIGNING_KEY)
        │
        ▼
https://picogeeks.github.io/blip/registry/servers.json (+ .sig)
  Fallback: raw.githubusercontent.com/picogeeks/blip/main/docs/registry/servers.json (+ .sig)
        │
        ▼
blip client (verifies Ed25519 signature via bundled `ring` on fetch & cache load)
```

- **Zero git commit spam:** Daily health-check updates publish to GitHub Pages (`https://picogeeks.github.io/blip/registry/`), so `main` stays clean.
- **No app upgrade needed:** Existing `blip` installations automatically refresh their local verified cache (`~/.blip/verified_servers.json` + `.sig`, 24h TTL; or press `R` in `[G]`).
- **Tamper-proof verification:** `blip` embeds the 32-byte Ed25519 public key (`1b5cab65393b6b5217d16cae95943d2df363e03e5f5dfbd34ba33345c3306567`) and verifies `servers.json.sig` via `ring::signature::ED25519` on every fetch and cache read. Any tampered or unsigned payload is rejected and `blip` safely falls back to its built-in Cloudflare Anycast endpoint.
- **Anti-SSRF protection:** Both the CI publisher and the `blip` client block remote `verified` and `community` servers from resolving to loopback (`127/8`, `::1`), RFC 1918 private networks (`10/8`, `172.16/12`, `192.168/16`), CGNAT (`100.64/10`), link-local / cloud metadata (`169.254/16`, `fe80::/10`), or IPv6 ULA (`fc00::/7`). User-defined `custom` servers remain unrestricted for LAN and homelab testing.
- **2-strike failure hysteresis:** A server that fails a single daily probe stays active (`status: "degraded"`, `strikes: 1`) so temporary network blips do not churn the catalog. Only failing two consecutive runs moves it to `dropped` until it passes again.

## How to Add, Update, or Remove a Server

1. Edit [`registry/sources.json`](sources.json) in a pull request.
2. Each entry must satisfy these requirements:
   - Reputable public speed-test mirror or IXP/university node with clear published link capacity (`capacity`, e.g. `"10G"`, `"25G"`, `"Anycast"`).
   - Valid `https://` URLs on standard port `443` with no credentials or fragments.
   - Public routable DNS (passes Anti-SSRF checks).
   - Unique lowercase `id`, ISO-2 `country` code (or `AUTO` for global Anycast), and `continent` (`EU`, `NA`, `SA`, `AS`, `OC`, `AF`, `GLOBAL`).
3. Verify your edits locally before opening the PR:
   ```bash
   python3 scripts/check_server_registry.py --sources registry/sources.json --output /tmp/test-servers.json
   ```
4. Once your PR is reviewed and merged to `main`, `.github/workflows/server-registry.yml` automatically runs, health-checks the updated list, signs it with `BLIP_REGISTRY_SIGNING_KEY`, and publishes it to GitHub Pages within ~1 minute.

## Verifying the Checked-In Baseline Offline

```bash
python3 scripts/check_server_registry.py \
  --verify docs/registry/servers.json \
  --sig docs/registry/servers.json.sig \
  --pubkey-hex 1b5cab65393b6b5217d16cae95943d2df363e03e5f5dfbd34ba33345c3306567
```

## Key Rotation (Maintainers Only)

The signing key only needs to be generated once. If you ever need to rotate it:
1. Generate a new Ed25519 private key with `openssl genpkey -algorithm ED25519 -out new.pem`.
2. Update the `BLIP_REGISTRY_SIGNING_KEY` secret in GitHub repository settings (**Settings -> Secrets and variables -> Actions**).
3. Update `REGISTRY_PUBLIC_KEY` in `src/servers.rs` with the new 32-byte raw public key (`openssl pkey -in new.pem -pubout -outform DER | tail -c 32`), re-sign `docs/registry/servers.json`, wipe `new.pem`, and ship a `blip` release before removing the old key.
