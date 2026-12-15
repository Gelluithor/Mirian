import { expect, test } from '@playwright/test';
import { screenshot, startInCzech, trackErrors } from './helpers';

test.beforeEach(async ({ page }) => {
	await startInCzech(page);
});

test('overview renders without errors under the strict CSP', async ({ page }) => {
	const errors = trackErrors(page);
	const response = await page.goto('/');
	expect(response?.headers()['content-security-policy']).toContain("default-src 'none'");
	await expect(page.getByRole('heading', { level: 1, name: 'Přehled' })).toBeVisible();
	await expect(page.getByText('Node je synchronizovaný')).toBeVisible();
	expect(errors).toEqual([]);
});

test('navigation reaches every section', async ({ page, isMobile }) => {
	const errors = trackErrors(page);
	await page.goto('/');
	const nav = page.getByRole('navigation', { name: 'Hlavní navigace' });
	const sections = isMobile
		? ['Bitcoin Core', 'electrs', 'Logy', 'Další']
		: ['Bitcoin Core', 'electrs', 'Logy', 'Upozornění', 'Nastavení'];
	for (const name of sections) {
		await nav.getByRole('link', { name }).click();
		await expect(page.getByRole('heading', { level: 1, name })).toBeVisible();
		await expect(nav.getByRole('link', { name })).toHaveAttribute('aria-current', 'page');
	}
	expect(errors).toEqual([]);
});

test('deep links load the app shell', async ({ page }) => {
	await page.goto('/settings');
	await expect(page.getByRole('heading', { level: 1, name: 'Nastavení' })).toBeVisible();
	await expect(page.getByText('Běží')).toBeVisible();
});

test('theme and language switches persist', async ({ page }) => {
	await page.goto('/settings');
	await page.getByRole('radio', { name: 'Tmavý' }).check({ force: true });
	await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
	await page.getByRole('radio', { name: 'English' }).check({ force: true });
	await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeVisible();
	await page.reload();
	await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
	await expect(page.locator('html')).toHaveAttribute('lang', 'en');
});

test('screenshots @screenshot', async ({ page }, testInfo) => {
	test.setTimeout(180_000);
	// History is written once a minute; wait until the charts have two points.
	await page.goto('/');
	await expect(page.locator('.plot').first()).toBeVisible({ timeout: 150_000 });
	for (const [route, name] of [
		['/', 'overview'],
		['/bitcoin', 'bitcoin'],
		['/electrs', 'electrs'],
		['/settings', 'settings']
	] as const) {
		await page.goto(route);
		await expect(page.locator('[aria-busy="true"]')).toHaveCount(0);
		await screenshot(page, name, testInfo.project.name);
	}
	expect(true).toBe(true);
});
