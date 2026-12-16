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
		await reauth.getByLabel('Heslo', { exact: true }).fill('velvet-quarry-otter-lantern');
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

test('an update asks for the password and goes on after it', async ({ page }) => {
	// The Bitcoin page holds several password sheets (services, configuration,
	// updates): confirming in the update card must submit that card's form.
	await page.route(
		(url) => url.pathname === '/api/updates',
		(route) =>
			route.fulfill({
				json: {
					bitcoin: {
						running: '28.1.0',
						managed: null,
						latest: '99.0',
						update_available: true,
						external: { exe: '/home/node/bin/bitcoind', units: ['bitcoind.service'] }
					},
					electrs: { running: '0.12.1', managed: null, latest: '0.12.1', update_available: false },
					checked_at: Math.floor(Date.now() / 1000)
				}
			})
	);
	let posts = 0;
	await page.route('**/api/updates/bitcoin', (route) => {
		posts += 1;
		if (posts === 1) {
			return route.fulfill({
				status: 403,
				json: {
					error: {
						code: 'reauth_required',
						message: 'Please confirm your password to continue.'
					}
				}
			});
		}
		return route.fulfill({
			status: 202,
			json: {
				kind: 'update',
				state: 'done',
				plan: null,
				update: { software: 'bitcoin', from: '28.1.0', to: '99.0', external: true },
				steps: [],
				bitcoin_version: '99.0',
				electrs_version: '0.12.1',
				rust_version: '1.0.0',
				signers: [],
				error: null,
				started_at: 1,
				finished_at: 2
			}
		});
	});

	await page.goto('/bitcoin');
	await expect(page.getByText(/nahradí \/home\/node\/bin\/bitcoind/)).toBeVisible();
	await page.getByRole('button', { name: /Aktualizovat na 99\.0/ }).click();
	const reauth = page.getByRole('dialog', { name: 'Potvrď heslo' });
	await expect(reauth).toBeVisible();
	await reauth.getByLabel('Heslo', { exact: true }).fill('velvet-quarry-otter-lantern');
	await reauth.getByRole('button', { name: 'Potvrdit' }).click();
	await expect(reauth).toBeHidden();
	await expect(page.getByText('Aktualizováno na 99.0.')).toBeVisible();
	expect(posts).toBe(2);
});

test('a panel that keeps running the old version after its update says how to finish', async ({
	page
}) => {
	// Helpers up to 0.3.0 restarted only themselves: the old panel kept
	// answering, and the page waited for the new version forever.
	await page.clock.install();
	await page.route(
		(url) => url.pathname === '/api/mirian/update',
		(route) =>
			route.fulfill({
				json: {
					current: '0.2.1',
					latest: '0.3.0',
					update_available: true,
					checked_at: Math.floor(Date.now() / 1000),
					install: 'archive',
					job: {
						state: 'restarting',
						version: '0.3.0',
						stage: null,
						done: 0,
						total: 0,
						error: null
					}
				}
			})
	);
	await page.route(
		(url) => url.pathname === '/api/health',
		(route) => route.fulfill({ json: { status: 'ok', version: '0.2.1' } })
	);
	await page.goto('/settings');
	await expect(page.getByText('Mirian 0.3.0 je nainstalovaný. Panel se restartuje…')).toBeVisible();
	await expect(page.getByText('sudo systemctl restart mirian')).toHaveCount(0);

	// The page polls every 2 s and needs to see the old version for 30 s; each
	// jump fires the poll once, and the mocked answer needs a moment of real time.
	const stale = page.getByText(/pořád běží ve verzi 0\.2\.1/);
	await expect(async () => {
		await page.clock.fastForward(10_000);
		await expect(stale).toBeVisible({ timeout: 500 });
	}).toPass({ timeout: 20_000 });
	await expect(page.getByText('sudo systemctl restart mirian')).toBeVisible();
});
