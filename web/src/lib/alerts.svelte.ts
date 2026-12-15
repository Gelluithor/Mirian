import { api, type AlertEvent } from './api.js';

/** How often the open alerts are checked (the server evaluates every 30 s). */
const REFRESH_MS = 30_000;

let open = $state<AlertEvent[]>([]);
let timer: ReturnType<typeof setInterval> | null = null;

async function refresh(): Promise<void> {
	try {
		const overview = await api.alerts();
		open = overview.events.filter((e) => e.resolved_at === null);
	} catch {
		// Keep what we had; the next refresh tries again.
	}
}

const RANK = { critical: 0, warning: 1, info: 2 } as const;

/** Open alerts, shared by the navigation badge and the overview. */
export const activeAlerts = {
	/** Critical first, then the newest. */
	get events(): AlertEvent[] {
		return [...open].sort(
			(a, b) => RANK[a.severity] - RANK[b.severity] || b.started_at - a.started_at
		);
	},

	get count(): number {
		return open.length;
	},

	/** The most severe open alert, for the badge colour. */
	get worst(): AlertEvent['severity'] | null {
		return this.events[0]?.severity ?? null;
	},

	refresh,

	/** Starts checking while signed in; returns the function that stops it. */
	start(): () => void {
		void refresh();
		timer ??= setInterval(() => void refresh(), REFRESH_MS);
		return () => {
			if (timer) clearInterval(timer);
			timer = null;
			open = [];
		};
	}
};
