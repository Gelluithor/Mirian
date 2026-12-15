import { describe, expect, it } from 'vitest';
import { isActive, sidebarItems, tabItems } from './nav';

describe('navigation', () => {
	it('overview is active only on the root', () => {
		expect(isActive('/', '/')).toBe(true);
		expect(isActive('/', '/bitcoin')).toBe(false);
	});

	it('sections match nested routes', () => {
		expect(isActive('/bitcoin', '/bitcoin/peers')).toBe(true);
		expect(isActive('/bitcoin', '/bitcoinx')).toBe(false);
	});

	it('"More" tab is active for sections it contains', () => {
		expect(isActive('/more', '/settings')).toBe(true);
		expect(isActive('/more', '/alerts')).toBe(true);
		expect(isActive('/more', '/logs')).toBe(false);
	});

	it('tab bar has at most five tabs and the sidebar has six sections', () => {
		expect(tabItems.length).toBeLessThanOrEqual(5);
		expect(sidebarItems).toHaveLength(6);
	});
});
