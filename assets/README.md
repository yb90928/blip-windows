# `assets/` — README demo recordings

These files exist **only** to generate the GIFs and preview screenshot embedded in the
top-level [`README.md`](../README.md). Nothing here is required to build or run `blip`.

| File | Tracked | Purpose |
| :--- | :---: | :--- |
| `demo-tui.gif` | yes | Interactive TUI recording (live bufferbloat soak, details modal, export preview, server picker, themes) |
| `demo-tui.png` | yes | Static `1280×790` hero screenshot of the `v0.10.0` interactive TUI |
| `demo-cli.gif` | yes | CLI mode recording (`--cli --bufferbloat` with `BLIP SUMMARY`) |
| `demo-formats.gif` | yes | Scriptable output formats recording (`--simple`, `--csv`, `--json`) |
| `demo-tui.tape` | yes | [VHS](https://github.com/charmbracelet/vhs) script for `demo-tui.gif` + `demo-tui.png` |
| `demo-cli.tape` | yes | VHS script for `demo-cli.gif` |
| `demo-formats.tape` | yes | VHS script for `demo-formats.gif` |
| `seed_demo_db.py` | yes | Seeds a throwaway SQLite DB with chronological `v0.10.0` demo runs |
| `record.sh` | yes | One-command regeneration wrapper |
| `demo.db` | **no** | Throwaway seeded database; created by `record.sh`, covered by `*.db` in `.gitignore` |

## Regenerating the GIFs

```bash
./assets/record.sh
```

Requires `vhs`, `ttyd`, `ffmpeg`, `JetBrainsMono Nerd Font`, and `python3` on `PATH`:

```bash
# macOS
brew install vhs
brew install --cask font-jetbrains-mono-nerd-font
```

## Privacy

All tapes pass `--privacy`, so published GIFs redact ISP, location, public/LAN IP,
interface device name, VPN, and edge node. The seeded rows in `seed_demo_db.py` use a
documentation-reserved IP (`203.0.113.42`, RFC 5737) and fictional ISP/location metadata.

> **Never** point `seed_demo_db.py` at your real `~/.blip/history.db`, and never let a
> tape run against the default DB path — the live speed test performed during the TUI
> recording saves a real result row.

## Tape notes

- **Consistent framing:** All three tapes use `JetBrainsMono Nerd Font` (`FontSize 14`),
  `WindowBar Colorful`, `BorderRadius 12`, `Width 1280`, and the `blip-dark` palette.
- **Timing budgets:** `demo-tui.tape` and `demo-cli.tape` allow `34–35s` for a full
  `--bufferbloat` soak (`12s` down + `12s` up + ICMP/ping); `demo-formats.tape` passes
  `--duration 4` so all three formats (`--simple`, `--csv`, `--json`) finish cleanly
  without overlapping.
- **When to re-record:** Re-run `./assets/record.sh` after any change that alters the
  TUI layout, CLI output format, color palette, keybindings, or branding.
