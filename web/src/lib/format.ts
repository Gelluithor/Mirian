import { formatNumber, i18n } from './i18n/index.svelte.js';

const BYTE_UNITS = ['byte', 'kilobyte', 'megabyte', 'gigabyte', 'terabyte', 'petabyte'] as const;

/** 1 234 567 890 → "1,2 GB" (decimal units, like disk vendors and Bitcoin Core). */
export function formatBytes(bytes: number): string {
	let value = Math.max(0, bytes);
	let unit = 0;
	while (value >= 1000 && unit < BYTE_UNITS.length - 1) {
		value /= 1000;
		unit += 1;
	}
	if (unit === 0) return `${formatNumber(value, { maximumFractionDigits: 0 })} B`;
	return formatNumber(value, {
		style: 'unit',
		unit: BYTE_UNITS[unit],
		unitDisplay: 'short',
		maximumFractionDigits: value < 10 && unit > 0 ? 1 : 0
	});
}

/** A rough duration in the largest sensible unit: "2 days", "5 hours", "12 minutes". */
export function formatDuration(seconds: number): string {
	const s = Math.max(0, seconds);
	const [value, unit] =
		s >= 2 * 86_400
			? [Math.round(s / 86_400), 'day']
			: s >= 2 * 3_600
				? [Math.round(s / 3_600), 'hour']
				: s >= 2 * 60
					? [Math.round(s / 60), 'minute']
					: [Math.max(1, Math.round(s)), 'second'];
	return formatNumber(value, { style: 'unit', unit, unitDisplay: 'long' });
}

/**
 * "4 minutes ago" for a Unix timestamp in the past. A time slightly ahead of this clock
 * (block times may be, and clocks drift) reads as "now", never "in 2 seconds".
 */
export function formatAgo(unixSeconds: number, nowMs = Date.now()): string {
	return formatRelative(Math.min(unixSeconds, nowMs / 1000), nowMs);
}

/** "in 3 hours" or "4 minutes ago" for a Unix timestamp. */
export function formatRelative(unixSeconds: number, nowMs = Date.now()): string {
	const diff = unixSeconds - nowMs / 1000;
	const abs = Math.abs(diff);
	const rtf = new Intl.RelativeTimeFormat(i18n.locale, { numeric: 'auto' });
	if (abs < 60) return rtf.format(Math.round(diff), 'second');
	if (abs < 3_600) return rtf.format(Math.round(diff / 60), 'minute');
	if (abs < 86_400) return rtf.format(Math.round(diff / 3_600), 'hour');
	return rtf.format(Math.round(diff / 86_400), 'day');
}

/** Fee rate in sat/vB. */
export function formatFee(satPerVb: number): string {
	const digits = satPerVb < 10 ? 1 : 0;
	return `${formatNumber(satPerVb, { maximumFractionDigits: digits, minimumFractionDigits: 0 })} sat/vB`;
}

/** 0.4231 → "42,3 %". */
export function formatPercent(fraction: number, digits = 1): string {
	return formatNumber(fraction, { style: 'percent', maximumFractionDigits: digits });
}

/** Names of peer networks as people know them. */
export function networkLabel(name: string): string {
	switch (name) {
		case 'ipv4':
			return 'IPv4';
		case 'ipv6':
			return 'IPv6';
		case 'onion':
			return 'Tor';
		case 'i2p':
			return 'I2P';
		case 'cjdns':
			return 'CJDNS';
		default:
			return name;
	}
}

/** Bitcoin Core calls its releases 32.1, while the node reports 32.1.0. */
export function bitcoinVersion(version: string): string {
	return version.replace(/^(\d+\.\d+)\.0$/, '$1');
}
