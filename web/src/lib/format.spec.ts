import { describe, expect, it } from 'vitest';
import { i18n } from './i18n/index.svelte.js';
import {
	bitcoinVersion,
	formatAgo,
	formatRelative,
	formatBytes,
	formatDuration,
	formatFee,
	networkLabel
} from './format.js';

describe('format', () => {
	it('names Bitcoin Core versions like its releases', () => {
		expect(bitcoinVersion('32.1.0')).toBe('32.1');
		expect(bitcoinVersion('32.1')).toBe('32.1');
		expect(bitcoinVersion('32.1.1')).toBe('32.1.1');
		expect(bitcoinVersion('32.0.0rc1')).toBe('32.0.0rc1');
	});

	it('formats sizes, durations and fees in English', () => {
		i18n.locale = 'en';
		expect(formatBytes(0)).toBe('0 B');
		expect(formatBytes(999)).toBe('999 B');
		expect(formatBytes(1_234_567_890)).toBe('1.2 GB');
		expect(formatBytes(650_000_000_000)).toBe('650 GB');
		expect(formatDuration(3 * 86_400)).toBe('3 days');
		expect(formatDuration(5 * 3_600 + 10)).toBe('5 hours');
		expect(formatDuration(90)).toBe('90 seconds');
		expect(formatFee(1.234)).toBe('1.2 sat/vB');
		expect(formatFee(25.4)).toBe('25 sat/vB');
		expect(formatAgo(1000 - 240, 1000 * 1000)).toBe('4 minutes ago');
		expect(formatAgo(1000 + 2, 1000 * 1000)).toBe('now');
		expect(formatRelative(1000 + 3 * 3600, 1000 * 1000)).toBe('in 3 hours');
		expect(networkLabel('onion')).toBe('Tor');
	});

	it('uses Czech plural forms', () => {
		i18n.locale = 'cs';
		expect(formatDuration(2 * 86_400)).toBe('2 dny');
		expect(formatDuration(6 * 86_400)).toBe('6 dnů');
		expect(formatAgo(1000 - 240, 1000 * 1000)).toBe('před 4 minutami');
		i18n.locale = 'en';
	});
});
