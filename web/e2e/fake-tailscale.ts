#!/usr/bin/env node
// Stands in for the tailscale CLI in the end-to-end tests: a connected machine named
// mirian.tail0e2e.ts.net whose `serve` setting lives in <dir>/tailscale-serve.json.
// Reads MIRIAN_E2E_INSTALL_DIR.
//
// Supported: status --json, serve status --json, serve --bg --https=443 <target>,
// serve --https=443 off.
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.env.MIRIAN_E2E_INSTALL_DIR ?? '';
if (!dir) {
	process.stderr.write('MIRIAN_E2E_INSTALL_DIR is not set\n');
	process.exit(1);
}
const state = join(dir, 'tailscale-serve.json');
const args = process.argv.slice(2);
const [command, sub] = args;

if (command === 'status') {
	process.stdout.write(
		JSON.stringify({ BackendState: 'Running', Self: { DNSName: 'mirian.tail0e2e.ts.net.' } })
	);
} else if (command === 'serve' && sub === 'status') {
	process.stdout.write(existsSync(state) ? readFileSync(state, 'utf8') : '{}');
} else if (command === 'serve' && args.at(-1) === 'off') {
	rmSync(state, { force: true });
} else if (command === 'serve' && args.includes('--bg')) {
	const target = args.at(-1) ?? '';
	const config = {
		Web: { 'mirian.tail0e2e.ts.net:443': { Handlers: { '/': { Proxy: target } } } }
	};
	writeFileSync(state, JSON.stringify(config));
} else {
	process.stderr.write(`unsupported: tailscale ${args.join(' ')}\n`);
	process.exit(2);
}
