// The installation wizard's end-to-end environment (regtest only, never mainnet).
//
//   node e2e/install-env.ts <directory>
//
// Builds a release server tree with e2e-dist (the regtest bitcoind and electrs binaries,
// packed like real releases and signed by keys made for this run), serves it on
// http://127.0.0.1:8140/ and runs the real mirian-helper as the current user, with
// everything it installs below <directory>. e2e/fake-systemctl-install.ts starts the
// installed services. GET /ready answers once the helper listens.
//
// Layout of <directory>: release/ (dist + keys), helper.toml, helper.sock, etc/, opt/,
// units/, runtime/, work/, pids/, logs/, tor/ (etc and lib of the stand-in Tor), panel/ (data of the second panel) and node/ (the
// data directory the test enters in the wizard).
//
// POST /publish makes the held-back Bitcoin Core 32.2 appear in the listing (for the update
// test), and /api/v1/crates/electrs stands in for crates.io.
import { spawn, spawnSync } from 'node:child_process';
import {
	cpSync,
	createReadStream,
	existsSync,
	mkdirSync,
	readdirSync,
	readFileSync,
	statSync,
	writeFileSync
} from 'node:fs';
import { createServer } from 'node:http';
import { delimiter, join, normalize, resolve } from 'node:path';

const PORT = 8140;
const root = resolve(import.meta.dirname, '../..');
const dir = resolve(process.argv[2] ?? join(root, 'target/e2e-data/install'));
mkdirSync(dir, { recursive: true });

function find(env: string, name: string): string {
	const fromEnv = process.env[env];
	if (fromEnv) return fromEnv;
	const tools = join(root, 'target/tools/bin', name);
	if (existsSync(tools)) return tools;
	for (const d of (process.env.PATH ?? '').split(delimiter)) {
		if (d && existsSync(join(d, name))) return join(d, name);
	}
	throw new Error(`${name} not found: set ${env} or put it in target/tools/bin`);
}

const built = spawnSync(
	'cargo',
	[
		'run',
		'--quiet',
		'-p',
		'mirian-helper',
		'--features',
		'test-support',
		'--example',
		'e2e-dist',
		'--',
		join(dir, 'release'),
		find('MIRIAN_BITCOIND', 'bitcoind'),
		find('MIRIAN_ELECTRS', 'electrs')
	],
	{ cwd: root, stdio: ['ignore', 'ignore', 'inherit'] }
);
if (built.status !== 0) throw new Error('e2e-dist failed');
const dist = join(dir, 'release/dist');

const toml = (path: string) => JSON.stringify(path);
writeFileSync(
	join(dir, 'helper.toml'),
	[
		`socket = ${toml(join(dir, 'helper.sock'))}`,
		`bitcoin_conf = ${toml(join(dir, 'etc/bitcoin/bitcoin.conf'))}`,
		`electrs_conf = ${toml(join(dir, 'etc/electrs/config.toml'))}`,
		'',
		'[install]',
		`downloads = ${toml(join(dir, 'panel/downloads'))}`,
		`work_dir = ${toml(join(dir, 'work'))}`,
		`prefix = ${toml(join(dir, 'opt'))}`,
		`unit_dir = ${toml(join(dir, 'units'))}`,
		`runtime_dir = ${toml(join(dir, 'runtime'))}`,
		'accounts = "current"',
		`bitcoin_keys = ${toml(join(dir, 'release/keys.asc'))}`,
		`rust_keys = ${toml(join(dir, 'release/keys.asc'))}`,
		'',
		'[install.commands]',
		`systemctl = ${toml(resolve(import.meta.dirname, 'fake-systemctl-install.ts'))}`,
		'',
		// Remote access against stand-ins: e2e/fake-tailscale.ts, and a Tor whose
		// "reload" (fake-systemctl-install.ts) writes the onion hostnames.
		'[remote]',
		'panel_port = 8139',
		`tailscale = ${toml(resolve(import.meta.dirname, 'fake-tailscale.ts'))}`,
		`tor_config_dir = ${toml(join(dir, 'tor/etc'))}`,
		`tor_data_dir = ${toml(join(dir, 'tor/lib'))}`,
		'tor_wait_secs = 10',
		''
	].join('\n')
);
mkdirSync(join(dir, 'tor/etc'), { recursive: true });
mkdirSync(join(dir, 'tor/lib'), { recursive: true });
writeFileSync(join(dir, 'tor/etc/torrc'), 'SocksPort 0\n');

const helper = spawn(
	'cargo',
	['run', '--quiet', '-p', 'mirian-helper', '--', '--config', join(dir, 'helper.toml')],
	{
		cwd: root,
		stdio: ['ignore', 'inherit', 'inherit'],
		env: { ...process.env, MIRIAN_E2E_INSTALL_DIR: dir }
	}
);

const server = createServer((req, res) => {
	const path = decodeURIComponent(new URL(req.url ?? '/', 'http://x').pathname);
	if (path === '/ready') {
		res.writeHead(existsSync(join(dir, 'helper.sock')) ? 200 : 503).end();
		return;
	}
	if (path === '/publish' && req.method === 'POST') {
		cpSync(join(dir, 'release/later'), join(dist, 'bin'), { recursive: true });
		res.writeHead(204).end();
		return;
	}
	if (path === '/api/v1/crates/electrs') {
		res
			.writeHead(200, { 'content-type': 'application/json' })
			.end(JSON.stringify({ crate: { max_stable_version: '0.12.1' } }));
		return;
	}
	if (path === '/bin/') {
		const listing = readdirSync(join(dist, 'bin'))
			.map((n) => `<a href="${n}/">${n}/</a>`)
			.join('\n');
		res.writeHead(200, { 'content-type': 'text/html' }).end(listing);
		return;
	}
	const file = normalize(join(dist, path));
	if (!file.startsWith(dist) || !existsSync(file) || !statSync(file).isFile()) {
		res.writeHead(404).end();
		return;
	}
	res.writeHead(200, { 'content-length': statSync(file).size });
	if (req.method === 'HEAD') res.end();
	else createReadStream(file).pipe(res);
});
server.listen(PORT, '127.0.0.1');

function shutdown() {
	helper.kill('SIGTERM');
	// Stop whatever the wizard installed and started.
	const pids = join(dir, 'pids');
	if (existsSync(pids)) {
		for (const name of readdirSync(pids)) {
			try {
				process.kill(Number(readFileSync(join(pids, name), 'utf8')), 'SIGTERM');
			} catch {
				// already gone
			}
		}
	}
	server.close();
	setTimeout(() => process.exit(0), 3000).unref();
}
process.on('SIGTERM', shutdown);
process.on('SIGINT', shutdown);
helper.on('exit', (code) => {
	if (code !== null && code !== 0) process.stderr.write(`mirian-helper exited with ${code}\n`);
});
