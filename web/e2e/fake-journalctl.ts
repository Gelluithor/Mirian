#!/usr/bin/env node
// Stands in for journalctl in the end-to-end tests: prints the regtest node's log files as
// `journalctl --output=json` would and follows them. Reads MIRIAN_E2E_NODE_DIR.
import { closeSync, openSync, readFileSync, readSync, statSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.env.MIRIAN_E2E_NODE_DIR ?? '';
const unit = process.argv.find((a) => a.startsWith('--unit='))?.slice('--unit='.length) ?? '';
const lines = Number(process.argv.find((a) => a.startsWith('--lines='))?.slice(8) ?? '100');
const file =
	unit === 'bitcoind.service'
		? join(dir, 'bitcoin/regtest/debug.log')
		: unit === 'electrs.service'
			? join(dir, 'electrs.log')
			: null;
if (!file) process.exit(0);

function emit(line: string) {
	if (!line.trim()) return;
	const entry = {
		__REALTIME_TIMESTAMP: String(Date.now() * 1000),
		PRIORITY: /\b(ERROR|error)\b/.test(line) ? '3' : /\b(WARN|warning)\b/.test(line) ? '4' : '6',
		_SYSTEMD_UNIT: unit,
		MESSAGE: line
	};
	process.stdout.write(`${JSON.stringify(entry)}\n`);
}

let text = '';
try {
	text = readFileSync(file, 'utf8');
} catch {
	// Not written yet.
}
for (const line of text.split('\n').slice(-lines - 1)) emit(line);

let position = Buffer.byteLength(text);
let partial = '';
setInterval(() => {
	let size: number;
	try {
		size = statSync(file).size;
	} catch {
		return;
	}
	if (size < position) position = 0;
	if (size === position) return;
	const buffer = Buffer.alloc(size - position);
	const fd = openSync(file, 'r');
	readSync(fd, buffer, 0, buffer.length, position);
	closeSync(fd);
	position = size;
	const chunk = partial + buffer.toString('utf8');
	const parts = chunk.split('\n');
	partial = parts.pop() ?? '';
	for (const line of parts) emit(line);
}, 500);
