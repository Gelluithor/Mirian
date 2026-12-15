import { describe, expect, it } from 'vitest';
import { cs, en } from './messages';

describe('messages', () => {
	it('Czech and English have the same keys', () => {
		expect(Object.keys(cs).sort()).toEqual(Object.keys(en).sort());
	});

	it('no message is empty', () => {
		for (const [key, value] of [...Object.entries(cs), ...Object.entries(en)]) {
			expect(value.trim(), key).not.toBe('');
		}
	});
});
