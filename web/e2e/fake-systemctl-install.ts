#!/usr/bin/env node
// Stands in for systemctl in the installation wizard's end-to-end test; both the helper
// and the second panel instance use it. Units are read from the directory the helper writes
// them to, and `enable --now` / `start` really run their ExecStart (without systemd's
// notify hooks), detached, logging to <dir>/logs/<name>.log. Reads MIRIAN_E2E_INSTALL_DIR.
//
// Supported: daemon-reload, enable [--now] <units>, start|stop|restart <unit>,
// show ... <unit>, and reload-or-restart tor, which writes a made-up onion hostname
// for every HiddenServiceDir in <dir>/tor/etc/torrc.d/mirian.conf.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.env.MIRIAN_E2E_INSTALL_DIR ?? '';
if (!dir) fail(1, 'MIRIAN_E2E_INSTALL_DIR is not set');
const unitDir = join(dir, 'units');
const pidDir = join(dir, 'pids');
const logDir = join(dir, 'logs');
const runtimeDir = join(dir, 'runtime');

const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
const now = process.argv.includes('--now');
const [verb, ...units] = args;

function fail(code: number, message: string): never {
	process.stderr.write(`${message}\n`);
	process.exit(code);
}

function name(unit: string) {
	return unit.replace(/\.service$/, '');
}

function unitText(unit: string): string | null {
	const path = join(unitDir, `${name(unit)}.service`);
	return existsSync(path) ? readFileSync(path, 'utf8') : null;
}

function pid(unit: string): number | null {
	try {
		const value = Number(readFileSync(join(pidDir, `${name(unit)}.pid`), 'utf8'));
		process.kill(value, 0);
		return value;
	} catch {
		return null;
	}
}

function execStart(text: string): string {
	const line = text
		.replace(/\\\n\s*/g, ' ')
		.split('\n')
		.find((l) => l.startsWith('ExecStart='));
	if (!line) fail(1, 'no ExecStart');
	// systemd-notify does not exist outside systemd.
	return line
		.slice('ExecStart='.length)
		.replace(/-(startup|shutdown)notify='[^']*'/g, '')
		.trim();
}

function start(unit: string) {
	const text = unitText(unit);
	if (text === null) fail(5, `Unit ${unit} not found.`);
	if (pid(unit)) return;
	mkdirSync(pidDir, { recursive: true });
	mkdirSync(logDir, { recursive: true });
	const runtime = /^RuntimeDirectory=(.+)$/m.exec(text)?.[1];
	if (runtime) mkdirSync(join(runtimeDir, runtime), { recursive: true });
	const log = openSync(join(logDir, `${name(unit)}.log`), 'a');
	// Never inherit our stdout: the caller waits for it to close.
	const child = spawn('/bin/sh', ['-c', `exec ${execStart(text)}`], {
		detached: true,
		stdio: ['ignore', log, log]
	});
	child.unref();
	writeFileSync(join(pidDir, `${name(unit)}.pid`), String(child.pid));
}

async function stop(unit: string) {
	const value = pid(unit);
	if (!value) return;
	process.kill(value, 'SIGTERM');
	const deadline = Date.now() + 60_000;
	while (pid(unit) && Date.now() < deadline) await new Promise((r) => setTimeout(r, 200));
	if (pid(unit)) process.kill(value, 'SIGKILL');
}

/** What Tor does on reload: a v3-looking address for each configured service. */
function reloadTor() {
	const dropIn = join(dir, 'tor/etc/torrc.d/mirian.conf');
	const text = existsSync(dropIn) ? readFileSync(dropIn, 'utf8') : '';
	for (const [, service] of text.matchAll(/^HiddenServiceDir (.+)$/gm)) {
		const alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
		const digest = createHash('sha512').update(service).digest();
		const address = Array.from(digest.subarray(0, 56), (b) => alphabet[b % 32]).join('');
		mkdirSync(service, { recursive: true });
		writeFileSync(join(service, 'hostname'), `${address}.onion\n`);
	}
}

switch (verb) {
	case 'daemon-reload':
		break;
	case 'reload-or-restart':
		if (units[0] !== 'tor') fail(1, `Unknown unit ${units[0] ?? ''}`);
		reloadTor();
		break;
	case 'enable':
		for (const unit of units) {
			if (unitText(unit) === null) fail(1, `Unit ${unit} not found.`);
			if (now) start(unit);
		}
		break;
	case 'start':
		start(units[0] ?? '');
		break;
	case 'stop':
		await stop(units[0] ?? '');
		break;
	case 'restart':
		await stop(units[0] ?? '');
		start(units[0] ?? '');
		break;
	case 'show': {
		const unit = units[units.length - 1] ?? '';
		const running = unitText(unit) === null ? null : pid(unit);
		const since = running
			? Math.floor(statSync(join(pidDir, `${name(unit)}.pid`)).mtimeMs / 1000)
			: 0;
		process.stdout.write(
			[
				`LoadState=${unitText(unit) === null ? 'not-found' : 'loaded'}`,
				`ActiveState=${running ? 'active' : 'inactive'}`,
				`SubState=${running ? 'running' : 'dead'}`,
				`ActiveEnterTimestamp=${running ? `@${since}` : ''}`,
				`MainPID=${running ?? 0}`,
				`UnitFileState=${unitText(unit) === null ? '' : 'enabled'}`,
				''
			].join('\n')
		);
		break;
	}
	default:
		fail(1, `Unknown command ${verb ?? ''}`);
}
