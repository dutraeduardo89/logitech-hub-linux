# Security Policy

## Supported Versions

Only the latest release on the `main` branch receives security updates.

| Version | Supported |
| ------- | --------- |
| `0.5.x` | Yes       |
| `< 0.5` | No        |

## Security Model

Logitech Hub Linux interacts with local USB/HID hardware via `udev` (`hidraw`) and communicates between the background daemon (`logihub`) and GUI/CLI clients over a local Unix Domain Socket (`$XDG_RUNTIME_DIR`).

- No telemetry or external network requests are performed at runtime.
- Hardware access should be scoped to the active local session via `TAG+="uaccess"` in `udev` rules.

## Reporting a Vulnerability

If you discover a security vulnerability (such as privilege escalation, unsafe `udev` rules, or IPC socket permission issues), please do **not** open a public issue.

Instead, report it privately using **GitHub Security Advisories** (**Security** tab → **Report a vulnerability**) on this repository. Include steps to reproduce and the affected version. We will review and respond as soon as possible.
