# Contributing to Mirian

Thank you for your interest!

## Before you start

- For bugs, open an issue with the bug report form.
- For new features, open an issue or discussion first so we can agree on the approach.
- Security issues go through [SECURITY.md](SECURITY.md), never public issues.

## Development setup

Requirements: Rust (the version in `rust-toolchain.toml` is installed automatically by
rustup) and Node.js 26 LTS.

```sh
cd web && npm ci && npm run build && cd ..   # build the frontend once
cargo run -p mirian -- --listen 127.0.0.1:8080 --data-dir ./data   # http://127.0.0.1:8080
```

The setup code for the first start is in `./data/setup-code`.

For frontend work with hot reload, keep `cargo run` running and start `npm run dev` in
`web/`; API calls are proxied to the Rust server.

**Never run development builds against mainnet.** Use regtest or signet.

### Code layout

```
crates/mirian               axum server, API, embedded frontend
crates/mirian/src/node      Bitcoin Core RPC, Electrum and metrics clients, detection
crates/mirian/src/control   services, logs, configuration editor, peers, settings export
crates/mirian-helper        privileged helper: socket protocol, allow-listed file writes
packaging/                  install.sh, package.sh (.deb/.rpm), systemd units, polkit rule, helper.toml
web/                        SvelteKit frontend (static adapter, TypeScript)
web/src/lib/styles          design tokens (HIG text styles, colours, spacing)
web/e2e                     Playwright end-to-end tests; they also write docs/screenshots/
```

### Regtest tools

The integration tests (`crates/mirian/tests/regtest.rs`) and the end-to-end tests run a
real Bitcoin Core and electrs in regtest. They look for the binaries in
`MIRIAN_BITCOIND` / `MIRIAN_ELECTRS`, then `target/tools/bin`, then `PATH`. Without
them the Rust regtest tests are skipped (CI sets `MIRIAN_REQUIRE_REGTEST=1`, so there
they must run).

- Bitcoin Core 31 or newer: from [bitcoincore.org](https://bitcoincore.org/en/download/)
  (verify `SHA256SUMS` and its signatures) or your package manager.
- electrs 0.12 has no official binaries; build it (needs clang):

  ```sh
  cargo install electrs --version 0.12.1 --locked --root target/tools
  ```

  On macOS with only the Command Line Tools, prefix the command with
  `LIBCLANG_PATH=/Library/Developer/CommandLineTools/usr/lib
  DYLD_FALLBACK_LIBRARY_PATH=/Library/Developer/CommandLineTools/usr/lib`.

The end-to-end tests do not need systemd: the panel runs with `web/e2e/fake-systemctl.ts`
and `web/e2e/fake-journalctl.ts`, which control the regtest node started by
`web/e2e/regtest-node.ts` and read its log files.

The installation wizard's end-to-end test (`web/e2e/install.e2e.ts`) runs a second panel
without a node against `web/e2e/install-env.ts`: a local release server with your regtest
`bitcoind` and `electrs` packed and signed like real releases by keys made for each run
(`cargo run -p mirian-helper --features test-support --example e2e-dist`), the real
helper as your own user, and `web/e2e/fake-systemctl-install.ts`, which starts what the
helper installed.

### Installer in containers

`scripts/container-test/run.sh` boots a systemd container of a supported distribution,
runs `packaging/install.sh` on a release archive and then the whole wizard through the API
with the real Bitcoin Core release and an electrs build (regtest). CI runs it for Rocky
Linux 9, Debian 12 and Ubuntu 24.04. Locally (Docker, about 20 minutes per distribution
with electrs):

```sh
scripts/container-test/run.sh debian:12 <dir with mirian-v*-<target>.tar.gz and SHA256SUMS> --electrs
```

## Checks

All of these run in CI and must pass:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check
cargo audit
cd web && npm run lint && npm run check && npm test && npm run test:e2e
```

## Code rules

- No `unwrap()`, `expect()` or `panic!` in production code (Clippy enforces this); errors
  must reach the user as a clear message.
- Never log secrets (passwords, cookies, tokens, RPC credentials).
- Every UI string goes through the i18n dictionaries in `web/src/lib/i18n/messages.ts`,
  in both Czech and English.
- Use the design tokens in `web/src/lib/styles/tokens.css` instead of hard-coded values.
- Avoid inline `style="…"` attributes in components; the Content-Security-Policy does not
  allow them.

## Commits and pull requests

- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
  (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `ci:`, `chore:`).
- Keep pull requests focused; update `CHANGELOG.md` under *Unreleased*.
- Add screenshots (light and dark) for UI changes.
- Pull requests are squash-merged.

## License

By contributing, you agree that your contributions are licensed under
AGPL-3.0-or-later, the license of this project.
