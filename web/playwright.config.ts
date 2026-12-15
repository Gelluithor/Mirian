import { resolve } from 'node:path';
import { defineConfig, devices } from '@playwright/test';

// E2E tests run against the real Rust binary with the embedded frontend
// (`npm run build` first). Each run uses a fresh data directory under target/, so the
// `first-run` project exercises the setup flow and stores the signed-in session for the
// other projects. Workers inherit the run id through the environment.
process.env.MIRIAN_E2E_RUN ??= String(Date.now());
const port = 8137;
const dataDir = `target/e2e-data/${process.env.MIRIAN_E2E_RUN}`;
export const DATA_DIR = `../${dataDir}`;
export const AUTH_FILE = 'test-results/.auth/session.json';
export const PASSWORD = 'velvet-quarry-otter-lantern';
// Regtest Bitcoin Core + electrs started by e2e/regtest-node.ts (ports are fixed there).
// Kept outside the checkout so screenshots never show a personal path.
const nodeDir = `/tmp/mirian-e2e/${process.env.MIRIAN_E2E_RUN}`;
export const NODE_DATADIR = `${nodeDir}/bitcoin`;
export const NODE_RPC_PORT = '18543';
export const NODE_ELECTRUM = '127.0.0.1:60511';
export const NODE_MONITORING = '127.0.0.1:24511';
// The installation wizard runs against a second panel with no node, a real helper (as the
// current user) and a local release server, all set up by e2e/install-env.ts.
export const INSTALL_DIR = `${nodeDir}/install`;
export const INSTALL_URL = 'http://127.0.0.1:8139';
export const INSTALL_AUTH_FILE = 'test-results/.auth/install-session.json';

export default defineConfig({
	testDir: 'e2e',
	testMatch: '**/*.e2e.ts',
	outputDir: 'test-results/output',
	use: { baseURL: `http://127.0.0.1:${port}` },
	webServer: [
		{
			command: `node web/e2e/regtest-node.ts ${nodeDir}`,
			url: 'http://127.0.0.1:8138/',
			cwd: '..',
			timeout: 180_000,
			reuseExistingServer: false,
			gracefulShutdown: { signal: 'SIGTERM', timeout: 10_000 }
		},
		{
			command: `cargo run --quiet -p mirian -- serve --listen 127.0.0.1:${port} --data-dir ${dataDir}`,
			url: `http://127.0.0.1:${port}/api/health`,
			cwd: '..',
			// Service control and logs go to the regtest node instead of systemd.
			env: {
				MIRIAN_SYSTEMCTL: resolve('e2e/fake-systemctl.ts'),
				MIRIAN_JOURNALCTL: resolve('e2e/fake-journalctl.ts'),
				MIRIAN_HELPER_SOCKET: `${nodeDir}/no-helper.sock`,
				// Release checks ask the local stand-in of e2e/install-env.ts, never the internet.
				MIRIAN_BITCOIN_DIST: 'http://127.0.0.1:8140',
				MIRIAN_CRATES_URL: 'http://127.0.0.1:8140',
				MIRIAN_RELEASES_URL: 'none',
				MIRIAN_E2E_NODE_DIR: nodeDir
			},
			timeout: 300_000,
			reuseExistingServer: false
		},
		{
			command: `node web/e2e/install-env.ts ${nodeDir}/install`,
			url: 'http://127.0.0.1:8140/ready',
			cwd: '..',
			timeout: 300_000,
			reuseExistingServer: false,
			gracefulShutdown: { signal: 'SIGTERM', timeout: 10_000 }
		},
		{
			command: `cargo run --quiet -p mirian -- serve --listen 127.0.0.1:8139 --data-dir ${nodeDir}/install/panel`,
			url: 'http://127.0.0.1:8139/api/health',
			cwd: '..',
			env: {
				MIRIAN_SYSTEMCTL: resolve('e2e/fake-systemctl-install.ts'),
				MIRIAN_JOURNALCTL: resolve('e2e/fake-journalctl.ts'),
				MIRIAN_HELPER_SOCKET: `${nodeDir}/install/helper.sock`,
				MIRIAN_BITCOIN_DIST: 'http://127.0.0.1:8140',
				MIRIAN_RUST_DIST: 'http://127.0.0.1:8140',
				MIRIAN_CRATES_URL: 'http://127.0.0.1:8140',
				MIRIAN_CHAIN_SIZE_URL: 'none',
				MIRIAN_RELEASES_URL: 'none',
				MIRIAN_E2E_INSTALL_DIR: `${nodeDir}/install`,
				MIRIAN_E2E_NODE_DIR: `${nodeDir}/install/node`
			},
			timeout: 300_000,
			reuseExistingServer: false
		}
	],
	projects: [
		{
			name: 'first-run',
			testMatch: 'first-run.e2e.ts',
			use: { ...devices['Desktop Chrome'] }
		},
		{
			name: 'install',
			testMatch: 'install.e2e.ts',
			use: { ...devices['Desktop Chrome'], baseURL: 'http://127.0.0.1:8139' }
		},
		...(
			[
				['desktop-light', 'Desktop Chrome', 'light'],
				['desktop-dark', 'Desktop Chrome', 'dark'],
				['mobile-light', 'Pixel 7', 'light'],
				['mobile-dark', 'Pixel 7', 'dark']
			] as const
		).map(([name, device, colorScheme]) => ({
			name,
			testIgnore: ['first-run.e2e.ts', 'install.e2e.ts'],
			dependencies: ['first-run'],
			use: { ...devices[device], colorScheme, storageState: AUTH_FILE }
		}))
	]
});
