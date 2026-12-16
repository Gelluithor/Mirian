import { expect, test } from '@playwright/test';
import { startInCzech, trackErrors } from './helpers';

test.beforeEach(async ({ page }) => {
	await startInCzech(page);
});

test('overview shows the regtest node and updates live', async ({ page }) => {
	// Waits for the next block, which can be up to a whole mining interval away.
	test.setTimeout(90_000);
	const errors = trackErrors(page);
	await page.goto('/');
	await expect(page.getByText('Node je synchronizovaný')).toBeVisible();
	await expect(page.getByText('regtest', { exact: true })).toBeVisible();

	const blocks = page.locator('.grid > *').first().locator('.title1');
	const before = Number((await blocks.innerText()).replace(/\D/g, ''));
	expect(before).toBeGreaterThanOrEqual(120);
	// The test node mines a block every 30 seconds; the page gets it over SSE.
	await expect
		.poll(async () => Number((await blocks.innerText()).replace(/\D/g, '')), { timeout: 60_000 })
		.toBeGreaterThan(before);

	await expect(page.getByText('Drží krok s nodem').first()).toBeVisible();
	await expect(page.getByText('Živě')).toBeVisible();
	// electrs listens on loopback here: no code a phone could not use, a way to change it.
	await expect(page.getByText('127.0.0.1:60511')).toBeVisible();
	await expect(page.getByRole('img', { name: /QR kód s adresou/ })).toHaveCount(0);
	await expect(page.getByRole('link', { name: 'Upravit konfiguraci electrs' })).toBeVisible();
	expect(errors).toEqual([]);
});

test('Bitcoin Core and electrs pages show details', async ({ page }) => {
	const errors = trackErrors(page);
	await page.goto('/bitcoin');
	await expect(page.getByText('Blockchain')).toBeVisible();
	await expect(page.getByText(/^32\.\d+(\.\d+)?$/).first()).toBeVisible();
	await expect(page.getByText('Žádné peery')).toBeVisible();

	await page.goto('/electrs');
	await expect(page.getByText('electrs/0.12.1')).toBeVisible();
	await expect(page.getByText('Obsloužené požadavky')).toBeVisible();
	expect(errors).toEqual([]);
});

test('history range can be switched', async ({ page }) => {
	await page.goto('/');
	await page.getByRole('radio', { name: '7 dní' }).check({ force: true });
	await expect(page.getByRole('radio', { name: '7 dní' })).toBeChecked();
	await page.getByRole('radio', { name: '30 dní' }).check({ force: true });
	await expect(page.getByRole('radio', { name: '30 dní' })).toBeChecked();
});
