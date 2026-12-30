# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security

- Release signatures are verified with `pgp` 0.23, which replaces the older
  `rsa`, `crypto-bigint` and `curve25519-dalek` crates. Their known
  vulnerabilities (RUSTSEC-2023-0071, RUSTSEC-2026-0387, RUSTSEC-2026-0620) did
  not affect Mirian, and the exceptions for them are gone.

## [0.3.1] - 2026-12-17

### Fixed

- After updating itself from the panel, an installation from `install.sh`
  restarted only `mirian-helper`, and the panel kept running the old version:
  the page stayed on "The panel is restarting" for good. The helper now
  restarts the panel first, and at start-up it restarts a panel that still runs
  a replaced binary, so an update started from 0.3.0 or older finishes as well.
  If the panel keeps answering in the old version, the page says so and shows
  `sudo systemctl restart mirian`.

## [0.3.0] - 2026-12-16

### Added

- Mirian OS: ready disk images for 64-bit PCs (Debian 13) and the Raspberry Pi
  4 and 5 (Raspberry Pi OS Lite) with Mirian installed. After the first start the
  panel is on `https://mirian.local:8443`, and the setup code is shown on the
  screen (on a Raspberry Pi also on the boot partition). The base images are
  checked against pinned hashes. Each release tests the images: the PC image
  boots in QEMU and must accept the setup code it shows, and the Raspberry Pi
  image boots as a container.

## [0.2.1] - 2026-12-16

### Fixed

- *Confirm* in the password sheet did nothing on pages with more than one card
  that asks for it (Bitcoin Core, electrs, settings): the button submitted the
  form of another, closed sheet. This blocked updates, restarts and saving the
  configuration whenever the password had to be confirmed again.
- electrs for a node Mirian did not install is built as its own
  `mirian-build` account, never as the account that may own that node's data.

## [0.2.0] - 2026-12-15

### Added

- Mirian updates itself from the panel (Settings → Mirian): it finds the newest
  release, downloads it and mirian-helper installs it only if `SHA256SUMS.asc` is
  signed by Mirian's release key and the file matches; then both services restart
  and the page reloads in the new version. Archive installations are updated in
  place, `.deb` and `.rpm` installations through apt or dnf.
- Releases include `SHA256SUMS.asc`, signed with Mirian's release key.
- Bitcoin Core and electrs that Mirian did not install are updated from the panel
  too: the helper verifies the release like an installation, replaces the
  binaries of the running program, keeps the old ones for going back and
  restarts its systemd service. Programs from packages or containers are left
  to their package manager.
- When the panel cannot read the cookie, it shows the one command that gives it
  access, with the real group and paths of the node.

### Fixed

- mirian-helper sees home folders (`ProtectHome` removed from its unit), so the
  configuration of a node kept in a user's home can be edited; it changes those
  files only as their owner.
- The configuration editor now edits the files the running node really uses
  (for example `/mnt/node/bitcoin.conf` or `~/.electrs/electrs.conf`), not only
  the paths in `/etc/mirian/helper.toml`. mirian-helper finds them from the
  running `bitcoind` and `electrs` and reads and writes them as the account
  that owns them, never as root.
- When the panel may not read `bitcoin.conf`, it reads it through
  mirian-helper, and otherwise says so instead of warning about a missing
  `rest=1`.
- The electrs configuration may end in `.conf` as well as `.toml`.

## [0.1.1] - 2026-12-15

### Fixed

- Signing in and every other form failed over HTTPS with "The request was
  blocked for security reasons". Browsers use HTTP/2 there and send no `Host`
  header, so the same-origin check now reads the requested authority instead.
- The last progress lines of an install step (such as the final "Compiling"
  lines of an electrs build) could be lost when the step finished.

## [0.1.0] - 2026-12-15

The first public release of Mirian.

### Added

- Two-factor authentication (TOTP) with ten hashed one-time backup codes; a second
  sign-in step with its own throttling; `mirian reset-password --disable-totp` for
  recovery. Sign-ins from a new device or IP address raise an alert.
- Remote access, off by default: `tailscale serve` for the panel, Tor onion services for
  the panel and electrs (with QR codes), or a public domain behind Caddy (only with
  two-factor authentication, with a Caddyfile pinned to the panel's certificate and much
  stricter sign-in throttling). The header shows when any is on and turns all of them off
  with one click.
- `.deb` and `.rpm` packages (x86_64, arm64), built with cargo-deb and cargo-generate-rpm
  and tested by installing, upgrading and removing them in Debian 12, Ubuntu 24.04 and
  Rocky Linux 9 containers.
- Alerts: service stopped, node behind, no new block (adjustable), low disk space, few
  peers and new versions, delivered by ntfy, SMTP e-mail or an HMAC-signed webhook; each
  channel has a test message. Alerts fire once after a hold time, send a "resolved"
  notice and are not repeated after a restart. Rules and channels (without secrets) are
  part of the settings export.
- Updates of Bitcoin Core and electrs with the installation's signature checks; the
  previous version stays installed and can be restored with one click.
- Installation wizard: detects an existing node, checks the hardware and free space against
  the current chain size (online, with a fallback), offers mainnet, testnet4, signet or
  regtest with or without electrs (pruning only without), downloads Bitcoin Core and
  verifies SHA256SUMS plus the builders' signatures against keys pinned from guix.sigs
  (minimum number configurable), builds electrs from source with a verified Rust
  toolchain, writes `bitcoin.conf` (cookie only, RPC on 127.0.0.1, larger `dbcache` for
  the first sync) and the electrs configuration, creates `bitcoin` and `electrs` accounts
  and hardened systemd units, and follows the first sync with time left.
- `install.sh`: one-line installer that checks the release against `SHA256SUMS` before
  unpacking, sets up accounts, units, polkit and the helper; tested in Rocky Linux 9,
  Debian 12 and Ubuntu 24.04 containers, including a full wizard run.
- `mirian-helper`: root service on a Unix socket that checks the caller's uid, accepts
  only a closed set of requests and replaces `bitcoin.conf` or the electrs configuration
  atomically; the files it may write come from a root-owned `/etc/mirian/helper.toml`.
- Service control: start, stop and restart `bitcoind.service` and `electrs.service` through
  systemctl and a polkit rule, with a confirmation that explains the impact; stopping and
  restarting need the password again.
- Live logs from journald or Bitcoin Core's `debug.log` with level and text filters.
- Configuration editor for `bitcoin.conf` and electrs `config.toml`: checks (rpcpassword,
  RPC outside loopback, REST and pruning with electrs, port mapping, syntax, duplicates,
  network), a diff before saving, protection against overwriting concurrent changes,
  optional restart, the last 20 versions for restoring.
- Peers: disconnect, ban for 24 hours, list and lift bans.
- Export and import of the panel's settings (never accounts, passwords or history).
- Packaging: hardened systemd units for the panel and the helper, the polkit rule
  (unit-tested) and an example `helper.toml`.

- Node connection: finds running Bitcoin Core and electrs instances (processes, systemd
  units, config files), or takes a data directory and ports by hand; tests the connection
  before saving and asks for the password again.
- Bitcoin Core RPC client (127.0.0.1 only, cookie authentication), Electrum protocol and
  electrs Prometheus metrics clients.
- Live overview over Server-Sent Events: sync progress with time left, peers, mempool,
  fee estimates, electrs index height and lag, disk with a "full in" estimate, CPU, RAM,
  temperature, uptime.
- Warnings for risky node settings: `rpcpassword` set, RPC bound outside loopback, REST
  disabled or pruning while electrs is used.
- Metric history (1-minute, 10-minute and hourly averages, kept 2, 8 and 400 days) with
  24 h / 7 d / 30 d charts.
- Bitcoin Core and electrs detail pages, peer list.
- "Connect wallet" card with the electrs address and a QR code.
- Regtest integration tests with real Bitcoin Core and electrs, also in CI and the
  end-to-end tests.

- First-run setup: a one-time code from the server log (and `setup-code` file, mode 0600)
  is required before the first account can be created.
- Accounts with Argon2id password hashes (OWASP parameters: 19 MiB, 2 iterations), a
  minimum of 12 characters, a zxcvbn strength check and a passphrase generator (EFF
  wordlist).
- Sessions: 256-bit random tokens stored only as SHA-256 hashes, `__Host-` cookie with
  `HttpOnly`, `Secure` and `SameSite=Strict`, 7-day lifetime extended on activity,
  "sign out all devices".
- Login throttling with a growing delay per IP address and per account.
- CSRF protection for all state-changing requests.
- Password re-confirmation endpoint for dangerous actions (10-minute window).
- Audit log of sign-ins and account actions, visible in Settings.
- `mirian reset-password` for password recovery on the server.
- HTTPS with a self-signed certificate generated on first start; its SHA-256 fingerprint
  is shown on the sign-in page and in Settings.
- SQLite database (`--data-dir`).
- Cargo workspace with the `mirian` server and the `mirian-helper` skeleton.
- axum HTTP server with the SvelteKit frontend embedded in the binary.
- `GET /api/health` endpoint.
- Strict Content-Security-Policy (hash-based, no `unsafe-inline`), `X-Frame-Options: DENY`
  and other security headers on every response.
- Design tokens modelled on Apple HIG: text styles, semantic colours (light, dark, increased
  contrast), 8 px spacing grid.
- App layout: translucent sidebar on desktop, tab bar on mobile; light and dark mode
  following the system, with a manual switch.
- Czech and English localization.
- CI: formatting, Clippy, tests, `cargo audit`, `cargo deny`, frontend lint, type check,
  unit and end-to-end tests.

[Unreleased]: https://github.com/Gelluithor/Mirian/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/Gelluithor/Mirian/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Gelluithor/Mirian/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/Gelluithor/Mirian/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/Gelluithor/Mirian/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/Gelluithor/Mirian/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Gelluithor/Mirian/releases/tag/v0.1.0
