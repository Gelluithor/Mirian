import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import { NODE_DATADIR } from '../playwright.config';
import { screenshot, startInCzech, trackErrors } from './helpers';

test.beforeEach(async ({ page }) => {
	await startInCzech(page);
});

test('logs follow debug.log and the journal', async ({ page }, testInfo) => {
	const errors = trackErrors(page);
	await page.goto('/logs');
	await expect(page.getByText(/Ze souboru .*regtest\/debug\.log/)).toBeVisible();
	const log = page.getByRole('log');
	await expect(log.locator('.line').first()).toBeVisible();
	expect(await log.locator('.line').count()).toBeGreaterThan(10);

	await page.getByPlaceholder('Hledat v logu').fill('UpdateTip');
	await expect(log.locator('.line').first()).toContainText('UpdateTip');
	await page.getByPlaceholder('Hledat v logu').fill('');
	await screenshot(page, 'logs', testInfo.project.name);

	await page.getByRole('radio', { name: 'electrs' }).check({ force: true });
	await expect(page.getByText('Ze systémového žurnálu (journald)')).toBeVisible();
	await expect(log).toContainText('electrs', { timeout: 15_000 });
	expect(errors).toEqual([]);
});

test('config editor checks the file and shows a diff', async ({ page }, testInfo) => {
	const errors = trackErrors(page);
	await page.goto('/bitcoin/config');
	const editor = page.getByRole('textbox', { name: 'Obsah souboru bitcoin.conf' });
	await expect(editor).toHaveValue(/regtest=1/);
	await expect(page.getByText('panel ukládá přímo')).toBeVisible();

	const original = await editor.inputValue();
	await editor.fill(`${original}rpcpassword=hunter2\n`);
	await expect(page.getByText(/rpcpassword není povolené/)).toBeVisible();
	await expect(page.getByRole('button', { name: 'Zkontrolovat a uložit' })).toBeDisabled();

	await editor.fill(`${original}dbcache=300\ndbcache=400\n`);
	await expect(page.getByText(/dbcache je nastavený víckrát/)).toBeVisible();
	await page.getByRole('button', { name: 'Zkontrolovat a uložit' }).click();
	const sheet = page.getByRole('dialog', { name: 'Uložit bitcoin.conf?' });
	await expect(sheet.getByRole('table', { name: 'Změny' })).toContainText('dbcache=400');
	await expect(sheet).toContainText('Změněné řádky: 2.');
	await screenshot(page, 'config-review', testInfo.project.name);
	await sheet.getByRole('button', { name: 'Zrušit' }).click();
	await page.getByRole('button', { name: 'Zahodit změny' }).click();
	await expect(editor).toHaveValue(original);
	await page.evaluate(() => window.scrollTo(0, 0));
	await screenshot(page, 'config-bitcoin', testInfo.project.name);
	expect(errors).toEqual([]);
});

test('saving a config keeps the earlier version', async ({ page }, testInfo) => {
	// Writes the shared regtest bitcoin.conf, so only one project does it.
	test.skip(testInfo.project.name !== 'desktop-light', 'changes shared state');
	const errors = trackErrors(page);
	await page.goto('/bitcoin/config');
	const editor = page.getByRole('textbox', { name: 'Obsah souboru bitcoin.conf' });
	await expect(editor).toHaveValue(/regtest=1/);
	const original = await editor.inputValue();
	await editor.fill(`${original}# saved from the end-to-end test\n`);
	await page.getByRole('button', { name: 'Zkontrolovat a uložit' }).click();
	const sheet = page.getByRole('dialog', { name: 'Uložit bitcoin.conf?' });
	await sheet.getByRole('checkbox').uncheck();
	await sheet.getByRole('button', { name: 'Uložit', exact: true }).click();

	// The session may be older than ten minutes by now: confirm the password if asked.
	const reauth = page.getByRole('dialog', { name: 'Potvrď heslo' });
	if (await reauth.isVisible().catch(() => false)) {
		await reauth.getByLabel('Heslo').fill('velvet-quarry-otter-lantern');
		await reauth.getByRole('button', { name: 'Potvrdit' }).click();
	}
	await expect(page.getByText('Uloženo. Změny se projeví po příštím restartu.')).toBeVisible();
	expect(readFileSync(`${NODE_DATADIR}/bitcoin.conf`, 'utf8')).toContain(
		'# saved from the end-to-end test'
	);
	await expect(page.getByRole('heading', { name: 'Dřívější verze' })).toBeVisible();
	await page.getByRole('button', { name: 'Načíst do editoru' }).first().click();
	await expect(editor).toHaveValue(original);
	expect(errors).toEqual([]);
});

test('services show their state and settings can be exported', async ({ page }) => {
	const errors = trackErrors(page);
	await page.goto('/bitcoin');
	await expect(page.getByText('bitcoind.service')).toBeVisible();
	await expect(page.locator('.service .headline')).toHaveText('Běží');
	await page.getByRole('button', { name: 'Zastavit' }).click();
	const sheet = page.getByRole('dialog', { name: 'Zastavit Bitcoin Core?' });
	await expect(sheet).toContainText('bezpečně ukončí');
	await sheet.getByRole('button', { name: 'Zrušit' }).click();

	await page.goto('/settings');
	const download = page.waitForEvent('download');
	await page.getByRole('button', { name: 'Exportovat nastavení' }).click();
	const file = await download;
	expect(file.suggestedFilename()).toBe('mirian-settings.json');
	const exported = JSON.parse(readFileSync(await file.path(), 'utf8')) as {
		format: string;
		settings: Record<string, { network: string }>;
	};
	expect(exported.format).toBe('mirian-settings');
	expect(exported.settings['node.connection']?.network).toBe('regtest');
	expect(errors).toEqual([]);
});
