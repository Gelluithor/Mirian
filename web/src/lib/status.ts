import type { BitcoinSnapshot, ServiceState, Snapshot } from './api.js';

/** What the overview's main card shows. */
export type Hero =
	| { kind: 'loading' }
	| { kind: 'not_connected' }
	| { kind: 'problem'; state: ServiceState; message: string | null; fix: string | null }
	| {
			kind: 'syncing';
			progress: number;
			eta: number | null;
			blocks: number;
			headers: number;
	  }
	| { kind: 'synced'; blocks: number; lastBlock: number | null; version: string | null };

/** Bitcoin Core is still catching up with the network. */
export function isSyncing(b: BitcoinSnapshot): boolean {
	return (b.initial_block_download ?? false) || (b.headers ?? 0) > (b.blocks ?? 0);
}

export function heroState(snapshot: Snapshot | null): Hero {
	if (snapshot === null) return { kind: 'loading' };
	const b = snapshot.bitcoin;
	if (!snapshot.configured || b === null) return { kind: 'not_connected' };
	if (b.state !== 'ok') {
		return { kind: 'problem', state: b.state, message: b.message, fix: b.access_fix ?? null };
	}
	const blocks = b.blocks ?? 0;
	if (isSyncing(b)) {
		return {
			kind: 'syncing',
			progress: b.progress ?? 0,
			eta: b.eta_seconds,
			blocks,
			headers: b.headers ?? blocks
		};
	}
	return { kind: 'synced', blocks, lastBlock: b.last_block_time, version: b.version };
}
