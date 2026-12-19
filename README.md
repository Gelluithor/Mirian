<p align="center">
  <img src="web/static/favicon.svg" alt="Mirian logo: a gold coin" width="96" height="96">
</p>

<h1 align="center">Mirian</h1>

<p align="center">
  <strong>A calm, self-hosted panel for your own Bitcoin node.</strong><br>
  Install, watch and run Bitcoin Core and electrs on any Linux server, from one small binary.
</p>

<p align="center">
  <a href="https://github.com/Gelluithor/Mirian/actions/workflows/ci.yml"><img src="https://github.com/Gelluithor/Mirian/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/Gelluithor/Mirian/releases"><img src="https://img.shields.io/github/v/release/Gelluithor/Mirian?include_prereleases&sort=semver" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-blue" alt="License: AGPL-3.0-or-later"></a>
  <a href="#support"><img src="https://img.shields.io/badge/support-Bitcoin-f7931a?logo=bitcoin&logoColor=white" alt="Support with Bitcoin"></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.png">
  <img src="docs/assets/hero-light.png" alt="Mirian's overview on a laptop and a phone: the node is in sync, with block height, peers, mempool, fees, electrs index and disk space">
</picture>

## Quick install

On Debian 12+, Ubuntu 24.04+ or Rocky / RHEL 9+ (x86_64 or arm64, with systemd):

```sh
curl -fsSL https://github.com/Gelluithor/Mirian/releases/latest/download/install.sh | sudo sh
```

Then open `https://<your-server>:8443` and enter the setup code from
`sudo cat /var/lib/mirian/setup-code`. [Packages and other ways to install](#install)

Starting from an empty machine? Write **Mirian OS** to its disk or SD card: a ready
system for 64-bit PCs and the Raspberry Pi 4/5 with Mirian already installed.
[Mirian OS](docs/GUIDE.md#mirian-os)

## Why Mirian

- **Fits the server you already have.** No Docker stack. Mirian runs as two small
  services next to your other software. It finds a node that is already running, or
  installs Bitcoin Core and electrs for you. For an empty machine there is Mirian OS, a
  ready image built from plain Debian or Raspberry Pi OS.
- **Verified, not trusted.** Every Bitcoin Core download is checked against
  `SHA256SUMS` signed by the project's builders, with keys pinned in the binary, before
  anything runs. electrs is built from source with a verified Rust toolchain.
- **Tells you when something is wrong.** A service stops, the node falls behind, the disk
  fills up or a new release is out: you get a message by ntfy, e-mail or webhook.
- **Never holds your keys.** No wallet, no payments, no private keys. Bitcoin Core RPC
  stays on 127.0.0.1 with cookie authentication, and Mirian never opens ports on your
  router.

## Features

| | |
| --- | --- |
| **Overview** | Sync progress with time left, peers, mempool and fee estimates, electrs index, disk with a "full in" estimate, CPU, RAM and temperature; history for 24 h, 7 days and 30 days |
| **Wallet connection** | Address and QR code for Sparrow or Electrum, on your network or over Tor |
| **Operation** | Start, stop and restart services, with an explanation of the impact; live logs with filters; configuration editor with checks, a diff before saving and earlier versions; disconnect and ban peers |
| **Installation** | Wizard that checks hardware and free space against the current chain size, verifies signatures, writes hardened systemd units with separate accounts and follows the first sync |
| **Updates** | Bitcoin Core and electrs updates with the same checks as the installation, and a way back to the previous version |
| **Alerts** | Service down, node behind, no new block, low disk space, few peers, new release, sign-in from a new device; by ntfy, SMTP e-mail or a signed webhook |
| **Remote access** | Optional and off by default: Tailscale (recommended), Tor for the panel and electrs, or a public domain behind Caddy |
| **Security** | Setup code on first start, Argon2id passwords, optional two-factor authentication with backup codes, login throttling, CSRF protection, strict Content-Security-Policy, audit log, HTTPS |
| **Design** | Light and dark mode, increased contrast, desktop sidebar and mobile tab bar, English and Czech; no external CDNs or fonts |

<details>
<summary>More screenshots</summary>

| | Light | Dark |
| --- | --- | --- |
| Bitcoin Core | <img src="docs/screenshots/bitcoin-desktop-light.png" width="400"> | <img src="docs/screenshots/bitcoin-desktop-dark.png" width="400"> |
| electrs and wallet | <img src="docs/screenshots/electrs-desktop-light.png" width="400"> | <img src="docs/screenshots/electrs-desktop-dark.png" width="400"> |
| Installation wizard | <img src="docs/screenshots/install-storage-desktop-light.png" width="400"> | <img src="docs/screenshots/install-storage-desktop-dark.png" width="400"> |
| Installing | <img src="docs/screenshots/install-progress-desktop-light.png" width="400"> | <img src="docs/screenshots/install-progress-desktop-dark.png" width="400"> |
| First sync | <img src="docs/screenshots/install-done-desktop-light.png" width="400"> | <img src="docs/screenshots/install-done-desktop-dark.png" width="400"> |
| Alerts | <img src="docs/screenshots/alerts-desktop-light.png" width="400"> | <img src="docs/screenshots/alerts-desktop-dark.png" width="400"> |
| Alert channel | <img src="docs/screenshots/alerts-channel-desktop-light.png" width="400"> | <img src="docs/screenshots/alerts-channel-desktop-dark.png" width="400"> |
| Update available | <img src="docs/screenshots/update-available-desktop-light.png" width="400"> | <img src="docs/screenshots/update-available-desktop-dark.png" width="400"> |
| Updated | <img src="docs/screenshots/update-done-desktop-light.png" width="400"> | <img src="docs/screenshots/update-done-desktop-dark.png" width="400"> |
| Two-factor setup | <img src="docs/screenshots/totp-setup-desktop-light.png" width="400"> | <img src="docs/screenshots/totp-setup-desktop-dark.png" width="400"> |
| Remote access | <img src="docs/screenshots/remote-on-desktop-light.png" width="400"> | <img src="docs/screenshots/remote-on-desktop-dark.png" width="400"> |
| Tor addresses | <img src="docs/screenshots/remote-tor-desktop-light.png" width="400"> | <img src="docs/screenshots/remote-tor-desktop-dark.png" width="400"> |
| Node connection | <img src="docs/screenshots/node-connection-desktop-light.png" width="400"> | <img src="docs/screenshots/node-connection-desktop-dark.png" width="400"> |
| Logs | <img src="docs/screenshots/logs-desktop-light.png" width="400"> | <img src="docs/screenshots/logs-desktop-dark.png" width="400"> |
| Configuration review | <img src="docs/screenshots/config-review-desktop-light.png" width="400"> | <img src="docs/screenshots/config-review-desktop-dark.png" width="400"> |
| Restarting a service | <img src="docs/screenshots/service-restart-desktop-light.png" width="400"> | <img src="docs/screenshots/service-restart-desktop-dark.png" width="400"> |
| Phone | <img src="docs/screenshots/overview-mobile-light.png" width="200"> | <img src="docs/screenshots/overview-mobile-dark.png" width="200"> |

</details>

## Install

### Requirements

- Linux x86_64 or arm64 (including Raspberry Pi 5)
- Rocky / RHEL 9+, Debian 12+ or Ubuntu 24.04+
- systemd

### What the installer does

[`install.sh`](packaging/install.sh) downloads the release for your processor, checks it
against the release's `SHA256SUMS` before unpacking anything, installs `mirian` and
`mirian-helper` to `/usr/local/bin`, creates the `mirian` account (plus the `bitcoin`
and `electrs` groups the node will use), installs the systemd units, the polkit rule and
`/etc/mirian/helper.toml`, and starts both services. Then open
`https://<server>:8443` and enter the setup code from `sudo cat /var/lib/mirian/setup-code`.
Running it again upgrades and keeps your configuration. Options (after `sudo sh -s --`):
`--version v0.x.y`, `--from <dir>` (archives you downloaded yourself), `--sha256 <hash>`
(pin the archive's hash from a source you trust), `--no-start`. Release archives also carry
a GitHub build attestation (`gh attestation verify <archive> -R Gelluithor/Mirian`).

From version 0.2.0 on, `SHA256SUMS.asc` signs the checksums with Mirian's release key
(fingerprint `94B9 7B3B ADF1 1332 7339  DC80 CB3C C9EE E352 FB7C`, also in
[`keys/mirian-release.asc`](crates/mirian-helper/keys/mirian-release.asc)). The panel
updates itself only with a release this key signed (Settings → Mirian):

```sh
gpg --import mirian-release.asc && gpg --verify SHA256SUMS.asc SHA256SUMS
```

### Packages

Each release also has `.deb` (Debian, Ubuntu) and `.rpm` (Rocky, RHEL,
Fedora) packages for x86_64 and arm64, listed in the same `SHA256SUMS` and attested the
same way. Check the checksum, then install with the system's package manager:

```sh
sha256sum --ignore-missing -c SHA256SUMS
sudo apt install ./mirian_<version>_amd64.deb      # Debian, Ubuntu
sudo dnf install ./mirian-<version>-1.x86_64.rpm   # Rocky, RHEL, Fedora
```

The packages put the binaries in `/usr/bin`, the units in `/usr/lib/systemd/system` and
the polkit rule in `/usr/share/polkit-1/rules.d`, keep `/etc/mirian/helper.toml` across
upgrades, and start both services on the first installation. Removing the package stops
them; the panel's data in `/var/lib/mirian` stays (a .deb *purge* deletes it) and the
node is never touched. Use either the packages or `install.sh`, not both.

## Documentation

The [guide](docs/GUIDE.md) covers everything after the installation:
[first sign-in](docs/GUIDE.md#first-sign-in),
[installing a node](docs/GUIDE.md#install-a-node),
[alerts](docs/GUIDE.md#alerts),
[updates](docs/GUIDE.md#updates),
[two-factor authentication](docs/GUIDE.md#two-factor-authentication),
[remote access](docs/GUIDE.md#remote-access),
[connecting an existing node](docs/GUIDE.md#connect-your-node),
[running services and editing configuration](docs/GUIDE.md#operate-the-node-linux-with-systemd)
and [command-line options](docs/GUIDE.md#command-line-options).

## Security model

- The panel runs as an unprivileged `mirian` user. Anything that needs root
  (installation, unit files) goes through the small `mirian-helper` with a fixed
  allow-list of operations; polkit allows start/stop/restart only for `bitcoind.service`
  and `electrs.service`.
- Bitcoin Core RPC is used only on 127.0.0.1 with cookie authentication; never an
  `rpcpassword` in a config file.
- First start requires a one-time setup code from the server log before an admin account
  can be created. Passwords are hashed with Argon2id; sessions are random 256-bit tokens
  stored only as hashes.
- Strict CSP (scripts and the few static inline styles are allowed by exact SHA-256 hash
  only), `X-Frame-Options: DENY`, CSRF protection, audit log.
- Remote access is off by default; the panel never opens router ports (no UPnP). Behind
  Tailscale or a local proxy the client's address is taken from `X-Forwarded-For` only
  when the connection comes from the loopback interface.
- Optional TOTP (RFC 6238, ±30 s, each code once) with hashed one-time backup codes;
  required before the panel can be exposed on a public domain.

Report vulnerabilities privately: see [SECURITY.md](SECURITY.md).

## Status

Mirian is young software (0.x). Everything above works and is tested in CI against real
Bitcoin Core and electrs on regtest, and by installing the packages on Debian, Ubuntu and
Rocky Linux. It has not had an outside security review yet. Try it on signet or on a node
you can afford to restart before you rely on it. Feedback and bug reports are welcome in
[issues](https://github.com/Gelluithor/Mirian/issues).

## Contributing

Build and run it from source with the steps in the
[guide](docs/GUIDE.md#run-from-source), and try it without a real node using a
[throw-away regtest node](docs/GUIDE.md#try-it-with-a-regtest-node). See
[CONTRIBUTING.md](CONTRIBUTING.md) for the development setup, checks and commit
conventions. Never run development builds against mainnet; use regtest or signet.

## The name

*Mirian* is the Sindarin (Elvish) word for a coin. The project is not affiliated with the
Tolkien Estate or Middle-earth Enterprises.

## Support

<img src="https://gelluithor.dev/assets/bitcoin.svg" alt="" width="20" height="20" align="top"> Mirian is free. If it is useful to you, you can support its development with Bitcoin:

```text
bc1qz9mavyjmezm4ea58qvsqgsz64d0f86x980cx2x
```

## License

Copyright © Mirian contributors.

Mirian is free software: you can redistribute it and/or modify it under the terms of the
[GNU Affero General Public License](LICENSE) as published by the Free Software Foundation,
either version 3 of the License, or (at your option) any later version.
