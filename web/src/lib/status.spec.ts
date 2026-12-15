import { describe, expect, it } from 'vitest';
import type { BitcoinSnapshot, Snapshot } from './api.js';
import { heroState } from './status.js';

const system = {
	hostname: null,
	os: null,
	arch: 'x86_64',
	cpus: 4,
	cpu_percent: 3,
	load_average: [0, 0, 0] as [number, number, number],
	memory_total: 1,
	memory_used: 1,
	swap_total: 0,
	swap_used: 0,
	disk: null,
	temperature_c: null,
	uptime_seconds: 1
};

function bitcoin(patch: Partial<BitcoinSnapshot>): BitcoinSnapshot {
	return {
		state: 'ok',
		message: null,
		version: '32.1.0',
		subversion: null,
		chain: 'regtest',
		blocks: 100,
		headers: 100,
		progress: 1,
		initial_block_download: false,
		eta_seconds: null,
		last_block_time: 1_700_000_000,
		size_on_disk: 1,
		pruned: false,
		uptime_seconds: 1,
		warnings: [],
		peers: null,
		mempool: null,
		config_warnings: [],
		...patch
	};
}

function snapshot(b: BitcoinSnapshot | null, configured = true): Snapshot {
	return { at: 0, configured, network: 'regtest', bitcoin: b, electrs: null, system };
}

describe('heroState', () => {
	it('covers every state of the main card', () => {
		expect(heroState(null).kind).toBe('loading');
		expect(heroState(snapshot(null, false)).kind).toBe('not_connected');
		expect(heroState(snapshot(bitcoin({ state: 'unreachable', message: 'x' })))).toEqual({
			kind: 'problem',
			state: 'unreachable',
			message: 'x',
			fix: null
		});
		expect(heroState(snapshot(bitcoin({})))).toMatchObject({ kind: 'synced', blocks: 100 });
	});

	it('treats missing blocks as syncing even outside initial block download', () => {
		const hero = heroState(snapshot(bitcoin({ headers: 120, progress: 0.9, eta_seconds: 60 })));
		expect(hero).toEqual({ kind: 'syncing', progress: 0.9, eta: 60, blocks: 100, headers: 120 });
	});
});
