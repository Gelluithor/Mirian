#!/usr/bin/env node
// Stands in for systemctl in the end-to-end tests: talks to e2e/regtest-node.ts instead of
// systemd. Supports what the panel runs: `show ... <unit>` and
// `--no-ask-password <start|stop|restart> <unit>`.
const CONTROL = 'http://127.0.0.1:8138/service';

const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
const [verb, unit] = args;
const name = (unit ?? '').replace(/\.service$/, '');

if (name !== 'bitcoind' && name !== 'electrs') {
	process.stderr.write(`Unit ${unit ?? ''} not found.\n`);
	process.exit(5);
}

if (verb === 'show') {
	const status = (await (await fetch(`${CONTROL}/${name}`)).json()) as {
		active: boolean;
		since: number;
		pid: number;
	};
	process.stdout.write(
		[
			'LoadState=loaded',
			`ActiveState=${status.active ? 'active' : 'inactive'}`,
			`SubState=${status.active ? 'running' : 'dead'}`,
			`ActiveEnterTimestamp=${status.active ? `@${status.since}` : ''}`,
			`MainPID=${status.pid}`,
			'UnitFileState=enabled',
			''
		].join('\n')
	);
} else if (verb === 'start' || verb === 'stop' || verb === 'restart') {
	const response = await fetch(`${CONTROL}/${name}/${verb}`, { method: 'POST' });
	if (!response.ok) {
		process.stderr.write(`Job for ${unit} failed: ${await response.text()}\n`);
		process.exit(1);
	}
} else {
	process.stderr.write(`Unknown command ${verb ?? ''}\n`);
	process.exit(1);
}
