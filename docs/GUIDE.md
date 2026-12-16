# Mirian guide

How to use Mirian once it is installed. For installation, see the [README](../README.md#install).

- [Mirian OS](#mirian-os)
- [First sign-in](#first-sign-in)
- [Install a node](#install-a-node)
- [Alerts](#alerts)
- [Updates](#updates)
- [Two-factor authentication](#two-factor-authentication)
- [Remote access](#remote-access)
- [Connect your node](#connect-your-node)
- [Operate the node (Linux with systemd)](#operate-the-node-linux-with-systemd)
- [Command-line options](#command-line-options)
- [Run from source](#run-from-source)
- [Try it with a regtest node](#try-it-with-a-regtest-node)

## Mirian OS

Mirian OS is a ready system for an empty machine. Each release has two images:

| Image | For |
| --- | --- |
| `mirian-<version>-pc-amd64.img.xz` | 64-bit PCs and mini PCs (Intel or AMD, BIOS or UEFI); Debian 13 |
| `mirian-<version>-rpi-arm64.img.xz` | Raspberry Pi 4 and 5; Raspberry Pi OS Lite (Debian 13) |

Each one is the official base system with Mirian, mDNS (`mirian.local`) and nothing
else. The base image is checked against a pinned hash when the image is built. The
images are listed in the release's `SHA256SUMS`, which is signed with Mirian's release
key (see the README).

1. **Write the image** with [Raspberry Pi Imager](https://www.raspberrypi.com/software/)
   (*Choose OS → Use custom*) or [balenaEtcher](https://etcher.balena.io/). For a node,
   use an SSD of at least 1 TB. For the Raspberry Pi, Imager can also set a user, Wi-Fi
   and SSH. Do that, because the image itself has no user for the Raspberry Pi.
2. **Start the machine** connected to your network with a cable (or with the Wi-Fi from
   Imager). The first start takes a minute or two: the system grows to the whole disk and
   creates its own keys and certificate.
3. **Open `https://mirian.local:8443`** (or `https://<name>.local:8443` if you gave the
   Raspberry Pi another host name in Imager). If the name does not resolve, look up
   the address in your router, or read it on the machine's screen. The browser warns
   about the self-signed certificate once.
4. **Enter the setup code.** The screen shows it below the address. On a Raspberry Pi
   without a screen, put the SD card into another computer: the file
   `mirian-setup-code.txt` on its boot partition holds the code. The code disappears
   from both places once the account exists.
5. **Install the node** with the wizard ([Install a node](#install-a-node)).

On the PC image the administrator account is `admin`. It has no password until you
choose one at the first login on the machine's screen (SSH accepts it only after that).
Mirian itself updates from the panel. The system updates like any Debian:
`sudo apt update && sudo apt upgrade`.

## First sign-in

Open `https://<server>:8443`. On first start no account exists, so the panel shows a
one-time **setup code** in its log and writes it to `/var/lib/mirian/setup-code`
(`sudo cat /var/lib/mirian/setup-code`). Enter it, then create your account; after that
the code stops working. The panel uses a self-signed certificate and logs its SHA-256
fingerprint; the sign-in page shows it too, so you can compare before typing your
password.

Forgot the password? Run `sudo mirian reset-password` on the server (add `--generate` for
a random passphrase).

## Install a node

*Overview → Install a node* opens the wizard (it needs `mirian-helper`, which
`install.sh` sets up):

1. **Existing node** – if Bitcoin Core already runs on the server, you can connect it
   instead.
2. **This server** – processor, memory and the current blockchain size (looked up online,
   with a built-in estimate as fallback).
3. **Network** – mainnet, testnet4, signet or regtest; electrs on or off; pruning (only
   without electrs, which needs the full chain).
4. **Data directory** – free space against what the node needs for a year, with a clear
   stop when it does not fit and a warning for SD cards and spinning disks.
5. **Bitcoin Core** – the latest release and how many trusted builders must have signed
   it (3 by default).
6. **Review** – then *Install*, after confirming your password.

The helper (as root) verifies the downloaded `SHA256SUMS` against the builders' keys
pinned in the binary and every file against `SHA256SUMS` before anything runs; a release
with too few valid signatures is refused and nothing is installed. Bitcoin Core goes to
`/opt/mirian`, its configuration to `/etc/bitcoin/bitcoin.conf` (`server=1`, cookie
authentication, RPC on 127.0.0.1 only, a larger `dbcache` for the first sync) and its
data below the chosen directory, run by a `bitcoin` account under a hardened
`bitcoind.service`. electrs is built from source with a Rust toolchain that is verified
the same way (with an estimate of the build time) and runs as `electrs`. The progress
screen then follows the first sync with time left and, once it is done, offers to lower
the database cache again.

## Alerts

*Alerts* checks the node every 30 seconds. Each rule can be switched off, and the
thresholds are yours:

| Rule | Default |
| --- | --- |
| A service stopped (crashed, failed or restarting) | after 1 minute |
| The node is behind the best known header | 6 blocks, for 10 minutes |
| No new block | 120 minutes (not on regtest) |
| Little free space on the node's disk | below 10 % |
| Few peers | fewer than 4 (not on regtest) |
| A new Bitcoin Core or electrs release | checked every 6 hours |

An alert is sent once when it starts and once more when it clears ("Resolved: …"); open
alerts survive a restart of the panel, so nothing is sent twice. Messages go out in
English or Czech.

Channels (adding or changing one asks for your password again; secrets are never shown
or exported):

- **ntfy** – push notifications to the ntfy phone app, on ntfy.sh or your own server,
  optionally with an access token.
- **E-mail** – any SMTP server with TLS (port 465) or STARTTLS (587); plain SMTP only to
  a mail server on the same machine.
- **Webhook** – a JSON `POST`:

  ```json
  { "source": "mirian", "event": "firing", "rule": "service_down", "severity": "critical",
    "title": "Bitcoin Core is down", "message": "…", "at": 1767225600 }
  ```

  `event` is `firing`, `resolved` or `test`. With a signing secret, each request carries
  `X-Mirian-Signature: sha256=<hex>`, the HMAC-SHA256 of the raw body.

*Send test message* tries a channel right away and shows the error if it fails.

## Updates

The Bitcoin Core and electrs pages show the running and the latest version. If Mirian
installed the program, *Update to …* downloads the release and checks it exactly like the
installation (SHA256SUMS signed by at least three pinned builder keys; electrs rebuilt
from source with a verified toolchain), switches to it and restarts the service. The
previous version stays installed: *Return to …* switches back and restarts. Both need the
password again and appear in the audit log.

A Bitcoin Core or electrs that you installed yourself is updated where it runs. The
helper finds the binary of the running `bitcoind` or `electrs`, verifies the new release
the same way, keeps the current binaries for *Return to …*, replaces them (Bitcoin Core
also replaces `bitcoin-cli` and the other tools next to it) and restarts the systemd
service that runs the program. If the program does not run as a service, restart it
yourself. A binary owned by an account is replaced as that account. A binary owned by
root is replaced only when nobody else may write to its folder or any folder above it.
The panel refuses a program from a package (apt, dnf, snap, nix) or from a container,
because those have their own way to update.

Mirian itself is updated under Settings → Mirian. The panel checks GitHub for the newest
release (every few hours, or with *Check now*), downloads the file that fits the way you
installed Mirian (the archive from `install.sh`, or the `.deb`/`.rpm`) and hands it to
mirian-helper. The helper installs it only if `SHA256SUMS.asc` is signed by Mirian's
release key built into it and the file matches `SHA256SUMS`, and never an older version
than the running one. Both services then restart; the page waits and reloads in the new
version. Packages are installed with apt or dnf, so the package manager stays in charge.

## Two-factor authentication

Settings → *Two-factor authentication* → *Turn on* (asks for the password again) shows a
QR code for any authenticator app (Aegis, 2FAS, Google Authenticator, 1Password …) and the
key for typing by hand. Once a code from the app is confirmed, signing in asks for the
password and then a six-digit code; each code works once. Ten backup codes are shown
once – copy or download them – and each replaces a code from the app a single time.
Turning it on signs out your other sessions. If you lose both the phone and the backup
codes, run `sudo mirian reset-password --disable-totp` on the server.

A sign-in from a device or IP address the account has not used before sends the *New
sign-in* alert (Alerts → rules) to your channels.

## Remote access

Off until you switch it on in Settings → *Remote access*. Each way in first explains its
risks and asks for the password again; while any is on, the header says so on every page
with a *Turn off* button that ends all of them at once. Bitcoin Core RPC always stays on
127.0.0.1, electrs leaves the local network only over Tor, and Mirian never opens a
port on the router.

1. **Tailscale (recommended).** Install Tailscale on the server and sign in
   (`sudo tailscale up`). *Turn on* runs `tailscale serve` for the panel, so devices in
   your tailnet open it at `https://<machine>.<tailnet>.ts.net` with a valid certificate.
2. **Tor.** Install the `tor` package. The helper adds onion services for the panel and,
   if you want, for electrs (`torrc.d/mirian.conf`), and the page shows the `.onion`
   addresses with QR codes – the panel for Tor Browser, electrs for wallets such as
   Sparrow (`<address>.onion:50001` with Tor as the proxy).
3. **Public domain (advanced).** Only after two-factor authentication is on. Enter the
   domain and the page shows a Caddyfile block that forwards to the panel and trusts only
   its own certificate; Caddy gets the Let's Encrypt certificate. You forward ports 80 and
   443 yourself. While this is on, one failed sign-in blocks the address with a delay
   that grows up to an hour (normally three free attempts and at most 15 minutes).

The helper's `[remote]` section in `/etc/mirian/helper.toml` sets the ports and paths
(defaults: panel 8443, electrs 50001, `/usr/bin/tailscale`, `/etc/tor`, `/var/lib/tor`).

## Connect your node

Settings → *Node connection* lists the Bitcoin Core and electrs instances the panel found
(running processes, systemd units, `bitcoin.conf` and `electrs.toml` in the usual places).
Pick one with *Use*, or fill in the data directory and ports, press *Test*, then *Save*.
Saving asks for your password again.

What the panel needs from the node:

- Bitcoin Core RPC on 127.0.0.1 with **cookie authentication**. The panel only reads the
  `.cookie` file; it never uses `rpcuser`/`rpcpassword` and warns if one is set. When the
  panel runs as its own user, let it read the cookie with `rpccookieperms=group` and add
  the panel's user to the node's group.
- electrs 0.12 needs `rest=1` and an unpruned node; the panel warns if either is missing.
  The electrs monitoring port (Prometheus) is optional and adds request counts.

The Bitcoin Core and electrs pages edit the configuration files. With mirian-helper
installed, the panel saves the files listed in `/etc/mirian/helper.toml` and the files of
a running `bitcoind` or `electrs` (from `-conf`, `-datadir` or `--conf`). The helper
writes such a file as the account that owns it, and only if that account also runs the
process, so the editor cannot be used to change anyone else's files.


## Operate the node (Linux with systemd)

Starting and stopping services and saving configuration files need two small pieces of
setup on the server, both in [`packaging/`](../packaging):

- a **polkit rule** that lets the panel's account start, stop and restart exactly
  `bitcoind.service` and `electrs.service`, and nothing else;
- **`mirian-helper`**, a small root service that replaces `bitcoin.conf` and the electrs
  configuration atomically (keeping owner and permissions). It serves only the panel's
  account and writes only the files listed in the root-owned `/etc/mirian/helper.toml`.

```sh
sudo install -m 0755 target/release/mirian target/release/mirian-helper /usr/local/bin/
sudo useradd --system --home-dir /var/lib/mirian --shell /usr/sbin/nologin mirian
sudo usermod -aG bitcoin,systemd-journal mirian     # read the cookie and the logs
sudo install -D -m 0644 packaging/helper.toml /etc/mirian/helper.toml   # edit the paths
sudo install -m 0644 packaging/polkit/50-mirian.rules /etc/polkit-1/rules.d/
sudo install -m 0644 packaging/systemd/mirian.service packaging/systemd/mirian-helper.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now mirian-helper mirian
```

Without the helper the editor still shows the files and checks them, but saves only files
the panel itself may write. Logs of Bitcoin Core come from its `debug.log` when the panel
can read it, otherwise from journald. Stopping, restarting, saving a configuration and
banning a peer ask for the password again; everything is in the audit log.

## Command-line options

| Option | Environment | Default | Meaning |
| --- | --- | --- | --- |
| `--listen` | `MIRIAN_LISTEN` | `0.0.0.0:8443` | Address and port |
| `--data-dir` | `MIRIAN_DATA_DIR` | `/var/lib/mirian` | Database, TLS certificate, setup code |
| `--tls` | `MIRIAN_TLS` | `auto` | `auto`: HTTPS unless listening on loopback; `on`; `off` (only behind a TLS proxy) |
| `--helper-socket` | `MIRIAN_HELPER_SOCKET` | `/run/mirian-helper/helper.sock` | Socket of `mirian-helper` |
| | `MIRIAN_LOG` | `mirian=info` | Log level, e.g. `debug` |

With HTTPS the panel generates a self-signed certificate on first start and logs its
SHA-256 fingerprint; the sign-in page shows it too, so you can compare before typing your
password.

## Run from source

```sh
git clone https://github.com/Gelluithor/Mirian.git
cd mirian
(cd web && npm ci && npm run build)
cargo run -p mirian -- --listen 127.0.0.1:8080 --data-dir ./data
```

Open http://127.0.0.1:8080. On first start no account exists, so the panel prints a
one-time **setup code** to its log and writes it to `<data-dir>/setup-code` (mode 0600).
Enter it in the browser, then create your account. After that the code stops working.

What to try:

- First run: setup code → username and password with a strength meter (zxcvbn) →
  *Suggest a passphrase* (six words from the EFF wordlist).
- Sign out and in again; five wrong passwords in a row make the panel ask you to wait.
- Settings → *Sign out all devices*, and Settings → *Audit log* (who, when, from where).
- Theme (System / Light / Dark) and language (Čeština / English).
- Forgot the password? `mirian reset-password --data-dir ./data` (as root on a real
  server: `sudo mirian reset-password`), or `--generate` for a random passphrase.

## Try it with a regtest node

You need `bitcoind` (Bitcoin Core 31 or newer) and `electrs` 0.12 on your `PATH` or in
`target/tools/bin` (see [CONTRIBUTING.md](../CONTRIBUTING.md#regtest-tools)). This starts a
throw-away regtest node in a temporary folder that mines a block every 30 seconds:

```sh
node web/e2e/regtest-node.ts /tmp/mirian-regtest
```

Then, in Settings → *Node connection*, choose **Regtest**, data directory
`/tmp/mirian-regtest/bitcoin`, RPC port `18543`, electrs address `127.0.0.1:60511` and
metrics address `127.0.0.1:24511`. The overview fills in within seconds; charts appear
after two minutes of history. *Logs* shows the node's `debug.log`, and *Bitcoin Core →
Edit configuration* opens its `bitcoin.conf`: try adding `rpcpassword=x` or a duplicate
option, then *Review and save* to see the checks and the diff.

To try the installation wizard without root or systemd, run the end-to-end environment
the tests use: it serves releases signed by throw-away keys, runs the real helper as your
user and installs a regtest node below `/tmp/mirian-e2e`:

```sh
(cd web && npx playwright test --project=install --headed)
```

To try the service buttons without systemd, start the panel with the stand-ins the
end-to-end tests use (they control the regtest node instead of systemd):

```sh
MIRIAN_SYSTEMCTL=$PWD/web/e2e/fake-systemctl.ts \
MIRIAN_JOURNALCTL=$PWD/web/e2e/fake-journalctl.ts \
MIRIAN_E2E_NODE_DIR=/tmp/mirian-regtest \
cargo run -p mirian -- --listen 127.0.0.1:8080 --data-dir ./data
```
