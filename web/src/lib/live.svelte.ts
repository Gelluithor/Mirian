import { api, type Snapshot } from './api.js';
import { auth } from './auth.svelte.js';

let snapshot = $state<Snapshot | null>(null);
let streaming = $state(false);
let source: EventSource | null = null;
let retry: ReturnType<typeof setTimeout> | undefined;
let users = 0;

function open() {
	source = new EventSource('/api/live');
	source.addEventListener('snapshot', (event) => {
		snapshot = JSON.parse((event as MessageEvent<string>).data) as Snapshot;
		streaming = true;
	});
	source.onerror = () => {
		streaming = false;
		// While CONNECTING the browser retries by itself. CLOSED means the server refused the
		// stream (for example after "sign out all devices"): check the session, then retry.
		if (source?.readyState !== EventSource.CLOSED) return;
		source.close();
		source = null;
		retry = setTimeout(() => void reconnect(), 3000);
	};
}

async function reconnect() {
	if (users === 0) return;
	try {
		await auth.refresh();
	} catch {
		retry = setTimeout(() => void reconnect(), 5000);
		return;
	}
	if (auth.user) open();
	else auth.signedOut();
}

/** Live snapshots from the server (SSE), shared by all pages that show node data. */
export const live = {
	get snapshot(): Snapshot | null {
		return snapshot;
	},
	/** Whether the stream is connected (false while reconnecting). */
	get streaming(): boolean {
		return streaming;
	},
	/** Starts the stream; returns a function that stops it (for `onMount`). */
	use(): () => void {
		users += 1;
		if (users === 1) {
			api
				.overview()
				.then((s) => {
					snapshot ??= s;
				})
				.catch(() => {
					// The stream delivers the snapshot anyway.
				});
			open();
		}
		return () => {
			users -= 1;
			if (users === 0) {
				clearTimeout(retry);
				source?.close();
				source = null;
				streaming = false;
			}
		};
	}
};
