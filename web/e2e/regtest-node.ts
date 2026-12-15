// Starts Bitcoin Core and electrs in regtest for the end-to-end tests (never mainnet).
//
//   node e2e/regtest-node.ts <directory>
//
// Binaries come from MIRIAN_BITCOIND / MIRIAN_ELECTRS, target/tools/bin or PATH.
// When both are running and electrs has indexed the chain, a readiness endpoint answers on
// http://127.0.0.1:8138/ (Playwright waits for it). A block with a few transactions is
// mined every 30 s so the overview has something live to show.
//
// The same port lets e2e/fake-systemctl.ts start, stop and restart the two services
// (GET /service/<name>, POST /service/<name>/<start|stop|restart>); electrs logs to
// <directory>/electrs.log, which e2e/fake-journalctl.ts reads.
import { spawn, type ChildProcess } from 'node:child_process';
import { createWriteStream, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { Socket } from 'node:net';
import { delimiter, join, resolve } from 'node:path';

const RPC_PORT = 18543;
const ELECTRUM_PORT = 60511;
const MONITORING_PORT = 24511;
const READY_PORT = 8138;

const root = resolve(import.meta.dirname, '../..');

function find(env: string, name: string): string {
	const fromEnv = process.env[env];
	if (fromEnv) return fromEnv;
	const tools = join(root, 'target/tools/bin', name);
	if (existsSync(tools)) return tools;
	for (const dir of (process.env.PATH ?? '').split(delimiter)) {
		if (dir && existsSync(join(dir, name))) return join(dir, name);
	}
	throw new Error(`${name} not found: set ${env} or put it in target/tools/bin`);
}

const dir = resolve(process.argv[2] ?? join(root, 'target/e2e-data/node'));
const datadir = join(dir, 'bitcoin');
mkdirSync(datadir, { recursive: true });
writeFileSync(
	join(datadir, 'bitcoin.conf'),
	[
		'regtest=1',
		'server=1',
		'rest=1',
		'listen=0',
		'fallbackfee=0.0002',
		'[regtest]',
		`rpcport=${RPC_PORT}`,
		'rpcbind=127.0.0.1',
		''
	].join('\n')
);

type Name = 'bitcoind' | 'electrs';

interface Service {
	child: ChildProcess | null;
	since: number;
	/** Stopped on purpose (through the fake systemctl), so exiting is fine. */
	expectedExit: boolean;
}

const services: Record<Name, Service> = {
	bitcoind: { child: null, since: 0, expectedExit: false },
	electrs: { child: null, since: 0, expectedExit: false }
};
let stopping = false;

function running(): ChildProcess[] {
	return Object.values(services)
		.map((s) => s.child)
		.filter((c): c is ChildProcess => c !== null);
}

function shutdown(code = 0) {
	stopping = true;
	const children = running();
	for (const child of children) child.kill('SIGTERM');
	setTimeout(() => process.exit(code), 5000).unref();
	void Promise.all(children.map((c) => new Promise((r) => c.once('exit', r)))).then(() =>
		process.exit(code)
	);
}
process.on('SIGTERM', () => shutdown());
process.on('SIGINT', () => shutdown());

const electrsLog = createWriteStream(join(dir, 'electrs.log'), { flags: 'a' });

function start(name: Name, cmd: string, args: string[]): ChildProcess {
	const child = spawn(cmd, args, {
		stdio: ['ignore', 'ignore', name === 'electrs' ? 'pipe' : 'inherit']
	});
	if (name === 'electrs') child.stderr?.pipe(electrsLog, { end: false });
	const service = services[name];
	service.child = child;
	service.since = Math.floor(Date.now() / 1000);
	service.expectedExit = false;
	child.on('exit', (code, signal) => {
		if (services[name].child === child) services[name].child = null;
		if (!stopping && !service.expectedExit) {
			console.error(`${cmd} exited (${code ?? signal})`);
			if (name === 'electrs') {
				// Show why (electrs logs to stderr, which goes to electrs.log).
				setTimeout(() => {
					const log = readFileSync(join(dir, 'electrs.log'), 'utf8').split('\n');
					console.error(log.slice(-30).join('\n'));
					shutdown(1);
				}, 200);
				return;
			}
			shutdown(1);
		}
	});
	return child;
}

async function stop(name: Name) {
	const service = services[name];
	const child = service.child;
	if (!child) return;
	service.expectedExit = true;
	const exited = new Promise((r) => child.once('exit', r));
	if (name === 'bitcoind') await rpc('stop').catch(() => child.kill('SIGTERM'));
	else child.kill('SIGTERM');
	await exited;
}

async function rpc<T = unknown>(
	method: string,
	params: unknown[] = [],
	wallet?: string
): Promise<T> {
	const cookie = readFileSync(join(datadir, 'regtest/.cookie'), 'utf8').trim();
	const url = `http://127.0.0.1:${RPC_PORT}/${wallet ? `wallet/${wallet}` : ''}`;
	const response = await fetch(url, {
		method: 'POST',
		headers: {
			authorization: `Basic ${Buffer.from(cookie).toString('base64')}`,
			'content-type': 'application/json'
		},
		body: JSON.stringify({ jsonrpc: '1.0', id: 1, method, params })
	});
	const body = (await response.json()) as { result: T; error: { message: string } | null };
	if (body.error) throw new Error(`${method}: ${body.error.message}`);
	return body.result;
}

async function until(what: string, check: () => Promise<boolean>, timeoutMs = 120_000) {
	const deadline = Date.now() + timeoutMs;
	for (;;) {
		try {
			if (await check()) return;
		} catch {
			// not yet
		}
		if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
		await new Promise((r) => setTimeout(r, 250));
	}
}

// electrs 0.12 accepts connections before its first sync and panics if a client asks for
// the tip then, so wait until its metrics show a finished sync step.
async function electrsSynced(): Promise<boolean> {
	const response = await fetch(`http://127.0.0.1:${MONITORING_PORT}/metrics`);
	const text = await response.text();
	return /^electrs_server_loop_duration_count\{step="sync"\} [1-9]/m.test(text);
}

function electrumHeight(): Promise<number> {
	return new Promise((resolvePromise, reject) => {
		const socket = new Socket();
		let buffer = '';
		socket.setTimeout(3000, () => socket.destroy(new Error('timeout')));
		socket.on('error', reject);
		socket.on('data', (chunk: Buffer) => {
			buffer += chunk.toString();
			const line = buffer.split('\n').find((l) => l.includes('"id":1'));
			if (line) {
				resolvePromise((JSON.parse(line) as { result: { height: number } }).result.height);
				socket.end();
			}
		});
		socket.connect(ELECTRUM_PORT, '127.0.0.1', () =>
			socket.write('{"jsonrpc":"2.0","id":1,"method":"blockchain.headers.subscribe","params":[]}\n')
		);
	});
}

async function startBitcoind() {
	start('bitcoind', find('MIRIAN_BITCOIND', 'bitcoind'), [
		`-datadir=${datadir}`,
		'-printtoconsole=0'
	]);
	await until(
		'bitcoind',
		async () => (await rpc<{ chain: string }>('getblockchaininfo')).chain === 'regtest'
	);
}

await startBitcoind();

// A wallet makes real transactions for the mempool; without one the mempool stays empty.
let wallet: string | null = null;
try {
	await rpc('createwallet', ['e2e']);
	wallet = 'e2e';
} catch (err) {
	if (/already exists/.test(String(err))) {
		await rpc('loadwallet', ['e2e']).catch(() => {});
		wallet = 'e2e';
	} else {
		console.error(`no wallet, the mempool stays empty: ${String(err)}`);
	}
}
const address = wallet ? await rpc<string>('getnewaddress', [], wallet) : null;

function mine(n: number) {
	return address
		? rpc('generatetoaddress', [n, address])
		: rpc('generatetodescriptor', [n, 'raw(51)']);
}

async function sendSome(count: number) {
	if (!wallet) return;
	for (let i = 0; i < count; i++) {
		const to = await rpc<string>('getnewaddress', [], wallet);
		// Different fee rates (sat/vB) so the mempool looks like a real one.
		await rpc(
			'sendtoaddress',
			[to, 0.01 * (i + 1), '', '', false, true, null, 'unset', null, 2 + i * 3],
			wallet
		);
	}
}

if ((await rpc<number>('getblockcount')) < 120) await mine(120);
await sendSome(5);

const startElectrs = () =>
	start('electrs', find('MIRIAN_ELECTRS', 'electrs'), [
		'--skip-default-conf-files',
		'--network',
		'regtest',
		'--daemon-dir',
		datadir,
		'--db-dir',
		join(dir, 'electrs'),
		'--daemon-rpc-addr',
		`127.0.0.1:${RPC_PORT}`,
		'--electrum-rpc-addr',
		`127.0.0.1:${ELECTRUM_PORT}`,
		'--monitoring-addr',
		`127.0.0.1:${MONITORING_PORT}`,
		'--wait-duration-secs',
		'1'
	]);
startElectrs();
const height = await rpc<number>('getblockcount');
await until('electrs', async () => (await electrsSynced()) && (await electrumHeight()) >= height);

setInterval(() => {
	if (!services.bitcoind.child) return;
	mine(1)
		.then(() => sendSome(3))
		.catch((err: unknown) => console.error(`mining failed: ${String(err)}`));
}, 30_000);

async function control(name: Name, action: string) {
	if (action === 'stop' || action === 'restart') await stop(name);
	if (action === 'start' || action === 'restart') {
		if (services[name].child) return;
		if (name === 'bitcoind') {
			await startBitcoind();
			if (wallet) await rpc('loadwallet', [wallet]).catch(() => {});
		} else {
			startElectrs();
		}
	}
}

createServer((req, res) => {
	const [, kind, name, action] = (req.url ?? '/').split('/');
	if (kind !== 'service') {
		res.writeHead(200, { 'content-type': 'text/plain' });
		res.end('ready\n');
		return;
	}
	if (name !== 'bitcoind' && name !== 'electrs') {
		res.writeHead(404).end();
		return;
	}
	if (req.method === 'GET') {
		const service = services[name];
		res.writeHead(200, { 'content-type': 'application/json' });
		res.end(
			JSON.stringify({
				active: service.child !== null,
				since: service.since,
				pid: service.child?.pid ?? 0
			})
		);
		return;
	}
	if (!['start', 'stop', 'restart'].includes(action ?? '')) {
		res.writeHead(400).end();
		return;
	}
	control(name, action ?? '').then(
		() => res.writeHead(204).end(),
		(err: unknown) => {
			res.writeHead(500, { 'content-type': 'text/plain' });
			res.end(String(err));
		}
	);
}).listen(READY_PORT, '127.0.0.1');
console.error(`regtest node ready in ${datadir}`);
