# Security Policy

## Supported Versions

Security fixes are provided for the **latest stable release** published on the [GitHub Releases](https://github.com/picogeeks/blip/releases) page. Users running older versions should upgrade before reporting an issue.

| Version | Supported |
| :--- | :---: |
| Latest stable release | Yes |
| Older releases | No |

## Scope

This policy covers:
- The `blip` binary (TUI, CLI, network engine, SQLite storage, update checker, and privacy redaction)
- Official installer scripts (`install.sh`, `install.ps1`) and packaging manifests
- Official release artifacts published under `picogeeks/blip`

Issues in third-party speed-test endpoints (such as Cloudflare, Hetzner, or community LibreSpeed servers) should be reported to those respective operators.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue or pull request for security vulnerabilities.

Instead, report vulnerabilities privately via one of the following:
- **GitHub Security Advisories (preferred):** https://github.com/picogeeks/blip/security/advisories/new
- **Email:** `hello@picogeeks.com`

Please include:
- A clear description of the vulnerability and potential impact
- Steps to reproduce (or a minimal proof of concept)
- Output of `blip --version` and your OS / architecture

## Disclosure Process

- **Acknowledgment:** We aim to acknowledge reports within **72 hours**.
- **Triage & fix:** We will investigate, keep you updated on progress, and prepare a patched release.
- **Coordinated disclosure:** Please allow reasonable time for a fix to be released before public disclosure. Credit will be given in the advisory and release notes unless you prefer to remain anonymous.
