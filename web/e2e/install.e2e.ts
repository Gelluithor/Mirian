import { createHmac } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { devices, expect, test, type Browser, type Page } from '@playwright/test';
import { INSTALL_AUTH_FILE, INSTALL_DIR, PASSWORD } from '../playwright.config';
import { screenshot, startInCzech, trackErrors } from './helpers';

// The wizard on a second panel that has no node yet. Releases come from the local server
// in e2e/install-env.ts, signed by keys made for this run; the real helper verifies and
// installs them below INSTALL_DIR and the stand-in systemctl starts them in regtest.

const NODE_DIR = `${INSTALL_DIR}/node`;
const COOKIE = `${INSTALL_DIR}/runtime/bitcoind/bitcoind.cookie`;

async function rpc(method: string, params: unknown[] = []): Promise<unknown> {
	const auth = Buffer.from(readFileSync(COOKIE, 'utf8').trim()).toString('base64');
	const response = await fetch('http://127.0.0.1:18443/', {
		method: 'POST',
		headers: { authorization: `Basic ${auth}`, 'content-type': 'application/json' },
		body: JSON.stringify({ jsonrpc: '1.0', id: 'e2e', method, params })
	});
	const body = (await response.json()) as { result: unknown; error: unknown };
	if (body.error) throw new Error(JSON.stringify(body.error));
	return body.result;
}

async function shoot(page: Page, name: string) {
	for (const scheme of ['light', 'dark'] as const) {
		await page.emulateMedia({ colorScheme: scheme });
		await screenshot(page, name, `desktop-${scheme}`);
	}
	await page.emulateMedia({ colorScheme: 'light' });
}

async function mobile(
	browser: Browser,
	path: string,
	name: string,
	prepare: (p: Page) => Promise<void>
) {
	for (const scheme of ['light', 'dark'] as const) {
		const context = await browser.newContext({
			...devices['Pixel 7'],
			colorScheme: scheme,
			baseURL: 'http://127.0.0.1:8139',
			storageState: INSTALL_AUTH_FILE
		});
		const page = await context.newPage();
		await startInCzech(page);
		await page.goto(path);
		await prepare(page);
		await screenshot(page, name, `mobile-${scheme}`);
		await context.close();
	}
}

const next = (page: Page) => page.getByRole('button', { name: 'Pokračovat' });

test('wizard, verified install and first sync', async ({ page, browser }) => {
	test.setTimeout(300_000);
	const errors = trackErrors(page);
	await startInCzech(page);

	// The second panel gets its account first.
	await page.goto('/setup');
	const code = readFileSync(`${INSTALL_DIR}/panel/setup-code`, 'utf8').trim();
	await page.getByLabel('Setup kód').fill(code);
	await page.getByRole('button', { name: 'Ověřit kód' }).click();
	await page.getByLabel('Uživatelské jméno').fill('satoshi');
	await page.getByLabel('Heslo', { exact: true }).fill(PASSWORD);
	await page.getByLabel('Heslo znovu').fill(PASSWORD);
	await page.getByRole('button', { name: 'Vytvořit účet' }).click();
	await expect(page.getByRole('heading', { level: 1, name: 'Přehled' })).toBeVisible();
	await page.context().storageState({ path: INSTALL_AUTH_FILE });

	// The overview offers the wizard while no node is connected.
	await page.getByRole('link', { name: 'Nainstalovat node' }).click();
	await expect(page.getByRole('heading', { level: 1, name: 'Instalace nodu' })).toBeVisible();

	// 1. The regtest node of the other tests runs on this machine, so the wizard offers it.
	await expect(page.getByText('Na tomto serveru už Bitcoin Core běží')).toBeVisible();
	await expect(page.getByRole('link', { name: 'Připojit existující' })).toBeVisible();
	await shoot(page, 'install-detect');
	await mobile(browser, '/install', 'install-detect', async (p) => {
		await expect(p.getByText('Na tomto serveru už Bitcoin Core běží')).toBeVisible();
	});
	await page.getByRole('button', { name: 'Přesto nainstalovat nový node' }).click();

	// 2. Hardware.
	await expect(page.getByRole('heading', { level: 2, name: 'Tento server' })).toBeVisible();
	await expect(page.getByText('Blockchain dnes')).toBeVisible();
	await shoot(page, 'install-hardware');
	await next(page).click();

	// 3. Network: pruning turns electrs off.
	await expect(page.getByRole('heading', { level: 2, name: 'Síť' })).toBeVisible();
	await page.getByRole('radio', { name: 'Regtest' }).check({ force: true });
	await shoot(page, 'install-network');
	await mobile(browser, '/install', 'install-network', async (p) => {
		await p.getByRole('button', { name: 'Přesto nainstalovat nový node' }).click();
		await p.getByRole('button', { name: 'Pokračovat' }).click();
		await expect(p.getByRole('heading', { level: 2, name: 'Síť' })).toBeVisible();
	});
	await next(page).click();

	// 4. Data directory.
	await expect(page.getByRole('heading', { level: 2, name: 'Datový adresář' })).toBeVisible();
	const dir = page.getByLabel('Datový adresář');
	await dir.fill('relative/path');
	await expect(next(page)).toBeDisabled();
	await dir.fill(NODE_DIR);
	await expect(page.getByText(/^volno .+ z .+ · /)).toBeVisible();
	await expect(next(page)).toBeEnabled();
	await shoot(page, 'install-storage');
	await next(page).click();

	// 5. Bitcoin Core: the release and the signature threshold.
	await expect(page.getByText('Verze 32.1 z bitcoincore.org')).toBeVisible();
	await page.getByRole('button', { name: '+' }).click();
	await page.getByRole('button', { name: '−' }).click();
	await shoot(page, 'install-bitcoin');
	await next(page).click();

	// 6. Review and start.
	await expect(page.getByRole('heading', { level: 2, name: 'Shrnutí' })).toBeVisible();
	await expect(page.getByText(NODE_DIR)).toBeVisible();
	await shoot(page, 'install-review');
	await page.getByRole('button', { name: 'Nainstalovat' }).click();

	// Progress: every step through to electrs.
	await expect(page.getByText('Instaluji')).toBeVisible();
	await expect(page.getByText(/Podepsalo 3 důvěryhodných builderů/)).toBeVisible({
		timeout: 60_000
	});
	await expect(page.getByText(/přeloženo \d+ z asi \d+ částí/)).toBeVisible({ timeout: 90_000 });
	await shoot(page, 'install-progress');
	await expect(page.getByText('Nainstalováno')).toBeVisible({ timeout: 120_000 });

	// First sync: regtest has no blocks yet, so Bitcoin Core is still in initial download.
	await expect(page.getByText('První synchronizace')).toBeVisible();
	await shoot(page, 'install-sync');

	// One block ends the initial download; then the panel offers to lower the cache.
	const info = (await rpc('getdescriptorinfo', ['raw(51)'])) as { descriptor: string };
	await rpc('generatetodescriptor', [1, info.descriptor]);
	await expect(page.getByText('Bitcoin Core je synchronizovaný.')).toBeVisible({
		timeout: 30_000
	});
	await shoot(page, 'install-done');
	await mobile(browser, '/install', 'install-done', async (p) => {
		await expect(p.getByText('Bitcoin Core je synchronizovaný.')).toBeVisible({
			timeout: 30_000
		});
		await p.getByRole('link', { name: 'Na přehled' }).scrollIntoViewIfNeeded();
	});

	await page.getByRole('button', { name: 'Snížit a restartovat' }).click();
	await expect(page.getByText(/Databázová cache snížena na \d+ MiB/)).toBeVisible({
		timeout: 60_000
	});

	// The panel is connected to the new node.
	await page.goto('/');
	await expect(page.getByText(/regtest/i).first()).toBeVisible({ timeout: 30_000 });

	expect(errors).toEqual([]);
});

/** The code an authenticator app shows for a base32 secret (RFC 6238). */
function totp(secret: string, at = Date.now()): string {
	const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
	let bits = '';
	for (const ch of secret) bits += alphabet.indexOf(ch).toString(2).padStart(5, '0');
	const key = Buffer.from(bits.match(/.{8}/g)?.map((b) => parseInt(b, 2)) ?? []);
	const counter = Buffer.alloc(8);
	counter.writeBigUInt64BE(BigInt(Math.floor(at / 1000 / 30)));
	const digest = createHmac('sha1', key).update(counter).digest();
	const offset = digest[digest.length - 1] & 0x0f;
	return String((digest.readUInt32BE(offset) & 0x7fffffff) % 1_000_000).padStart(6, '0');
}

/** Confirms the password if the panel asks for it again. */
async function confirmIfAsked(page: Page) {
	const dialog = page.getByRole('dialog', { name: 'Potvrď heslo' });
	if (await dialog.isVisible({ timeout: 2_000 }).catch(() => false)) {
		await dialog.getByLabel('Heslo').fill(PASSWORD);
		await dialog.getByRole('button', { name: 'Potvrdit' }).click();
	}
}

// Runs after the installation above, signed in with the account it created.
test.describe('after the installation', () => {
	test.use({ storageState: INSTALL_AUTH_FILE });

	test('update Bitcoin Core with verified signatures and roll back', async ({ page, browser }) => {
		test.setTimeout(240_000);
		const errors = trackErrors(page);
		await startInCzech(page);
		await page.goto('/bitcoin');
		const card = page.locator('section.card', {
			has: page.getByRole('heading', { name: 'Verze' })
		});
		await expect(card.getByText('Máš nejnovější verzi.')).toBeVisible({ timeout: 30_000 });

		// A newer release appears on the release server.
		const published = await fetch('http://127.0.0.1:8140/publish', { method: 'POST' });
		expect(published.status).toBe(204);
		await card.getByRole('button', { name: 'Zkontrolovat' }).click();
		await expect(card.getByText('Je k dispozici verze 32.2.')).toBeVisible();
		await card.scrollIntoViewIfNeeded();
		await shoot(page, 'update-available');
		await mobile(browser, '/bitcoin', 'update-available', async (p) => {
			const c = p.getByText('Je k dispozici verze 32.2.');
			await expect(c).toBeVisible({ timeout: 30_000 });
			await c.scrollIntoViewIfNeeded();
		});

		// The update checks the builders' signatures like the installation did.
		await card.getByRole('button', { name: 'Aktualizovat na 32.2' }).click();
		await confirmIfAsked(page);
		await expect(card.getByText('Aktualizace na 32.2')).toBeVisible();
		await expect(card.getByText(/Podepsalo 3 důvěryhodných builderů/)).toBeVisible({
			timeout: 60_000
		});
		await expect(card.getByText('Aktualizováno na 32.2.')).toBeVisible({ timeout: 60_000 });
		await expect(card.getByText('32.2', { exact: true }).first()).toBeVisible();
		await shoot(page, 'update-done');

		// Back to the previous version.
		await card.getByRole('button', { name: 'Vrátit verzi 32.1' }).click();
		const sheet = page.getByRole('dialog', { name: 'Vrátit verzi 32.1?' });
		await expect(sheet).toBeVisible();
		await shoot(page, 'update-rollback');
		await sheet.getByRole('button', { name: 'Vrátit verzi 32.1' }).click();
		await confirmIfAsked(page);
		await expect(card.getByText('Vráceno na verzi 32.1.')).toBeVisible({ timeout: 30_000 });
		await expect(card.getByText('Vrátit verzi 32.2')).toBeVisible();

		// The node runs again.
		await expect
			.poll(
				async () =>
					((await rpc('getblockchaininfo').catch(() => null)) as { chain?: string } | null)?.chain,
				{
					timeout: 60_000
				}
			)
			.toBe('regtest');

		// The audit log tells what happened.
		await page.goto('/settings/audit');
		await expect(page.getByText('Aktualizace programu').first()).toBeVisible();
		await expect(page.getByText('Návrat k předchozí verzi').first()).toBeVisible();

		// While the node restarts, its RPC answers 502 for a moment; that is expected.
		expect(errors.filter((e) => !/\b502\b/.test(e))).toEqual([]);
	});

	test('two-factor authentication with an app and backup codes', async ({ page, browser }) => {
		test.setTimeout(180_000);
		const errors = trackErrors(page);
		await startInCzech(page);
		await page.goto('/settings');
		await expect(page.getByRole('link', { name: /Dvoufázové ověření/ })).toContainText('Vypnuto');
		await page.getByRole('link', { name: /Dvoufázové ověření/ }).click();
		await expect(page.getByText('Dvoufázové ověření je vypnuté')).toBeVisible();
		await page.getByRole('button', { name: 'Zapnout' }).click();
		await confirmIfAsked(page);

		// The QR code and the key for typing by hand.
		await expect(page.getByRole('img', { name: 'QR kód pro ověřovací aplikaci' })).toBeVisible();
		const secret = ((await page.locator('code.secret').textContent()) ?? '').replace(/\s/g, '');
		expect(secret).toMatch(/^[A-Z2-7]{32}$/);
		await shoot(page, 'totp-setup');
		await page.getByLabel('Šestimístný kód').fill('000000');
		await page.getByRole('button', { name: 'Potvrdit a zapnout' }).click();
		await expect(page.getByText('Kód není správný.')).toBeVisible();
		await page.getByLabel('Šestimístný kód').fill(totp(secret));
		await page.getByRole('button', { name: 'Potvrdit a zapnout' }).click();

		// Ten backup codes, shown once.
		const codes = page.getByRole('list', { name: 'Záložní kódy' }).getByRole('listitem');
		await expect(codes).toHaveCount(10);
		const backup = (await codes.first().textContent())?.trim() ?? '';
		expect(backup).toMatch(/^[a-z2-9]{5}-[a-z2-9]{5}$/);
		await shoot(page, 'totp-codes');
		await page.getByRole('button', { name: 'Mám je uložené' }).click();
		await expect(page.getByText('Dvoufázové ověření je zapnuté')).toBeVisible();
		await expect(page.getByText('Zbývá 10 nepoužitých záložních kódů')).toBeVisible();

		// Signing in now asks for a code; a backup code works too.
		// Without the session the describe block would otherwise give every new context.
		const context = await browser.newContext({
			baseURL: 'http://127.0.0.1:8139',
			storageState: { cookies: [], origins: [] }
		});
		const fresh = await context.newPage();
		await startInCzech(fresh);
		await fresh.goto('/login');
		await fresh.getByLabel('Uživatelské jméno').fill('satoshi');
		await fresh.getByLabel('Heslo', { exact: true }).fill(PASSWORD);
		await fresh.getByRole('button', { name: 'Přihlásit se' }).click();
		await expect(fresh.getByText('Zadej kód z ověřovací aplikace.')).toBeVisible();
		await screenshot(fresh, 'totp-login', 'desktop-light');
		await fresh.getByRole('button', { name: 'Použít záložní kód' }).click();
		await fresh.getByLabel('Záložní kód').fill(backup.toUpperCase());
		await fresh.getByRole('button', { name: 'Ověřit' }).click();
		await expect(fresh.getByRole('heading', { level: 1, name: 'Přehled' })).toBeVisible();
		await context.close();

		await page.reload();
		await expect(page.getByText('Zbývá 9 nepoužitých záložních kódů')).toBeVisible();

		// Turned off again with a fresh code, so the other tests sign in with the password.
		await page.getByRole('button', { name: 'Vypnout' }).click();
		const sheet = page.getByRole('dialog', { name: 'Vypnout dvoufázové ověření?' });
		await sheet
			.getByLabel('Kód z aplikace nebo záložní kód')
			.fill(totp(secret, Date.now() + 30_000));
		await sheet.getByRole('button', { name: 'Vypnout' }).click();
		await confirmIfAsked(page);
		await expect(page.getByText('Dvoufázové ověření je vypnuté')).toBeVisible();

		await page.goto('/settings/audit');
		await expect(page.getByText('Zapnuto dvoufázové ověření').first()).toBeVisible();
		expect(errors.filter((e) => !/\b400\b/.test(e))).toEqual([]);
	});

	test('remote access through Tailscale and Tor, off with one click', async ({ page, browser }) => {
		test.setTimeout(180_000);
		const errors = trackErrors(page);
		await startInCzech(page);
		await page.goto('/settings');
		const row = page.getByRole('link', { name: /Vzdálený přístup/ });
		await expect(row).toContainText('Vypnuto');
		await row.click();
		await expect(page.getByRole('heading', { level: 1, name: 'Vzdálený přístup' })).toBeVisible();
		await expect(page.getByTestId('remote-banner')).toHaveCount(0);

		// The recommended way first: Tailscale, after the risks and the password.
		const tailscale = page.getByTestId('remote-tailscale');
		await expect(tailscale.getByText('Doporučeno')).toBeVisible();
		await shoot(page, 'remote-off');
		await tailscale.getByRole('button', { name: 'Zapnout' }).click();
		const confirm = page.getByRole('dialog', { name: 'Zapnout Tailscale?' });
		await expect(confirm).toBeVisible();
		await shoot(page, 'remote-confirm');
		await confirm.getByRole('button', { name: 'Zapnout' }).click();
		await confirmIfAsked(page);
		await expect(tailscale.getByText('https://mirian.tail0e2e.ts.net')).toBeVisible();
		await expect(tailscale.getByText('Zapnuto', { exact: true })).toBeVisible();

		// Tor: the panel and electrs as onion services.
		const tor = page.getByTestId('remote-tor');
		await tor.getByRole('button', { name: 'Zapnout' }).first().click();
		await page
			.getByRole('dialog', { name: 'Zapnout Tor?' })
			.getByRole('button', { name: 'Zapnout' })
			.click();
		await confirmIfAsked(page);
		await expect(tor.getByText(/^https:\/\/[a-z2-7]{56}\.onion$/)).toBeVisible({ timeout: 20_000 });
		await tor.getByRole('button', { name: 'Zapnout' }).click();
		await page
			.getByRole('dialog', { name: 'Zapnout Tor?' })
			.getByRole('button', { name: 'Zapnout' })
			.click();
		await confirmIfAsked(page);
		await expect(tor.getByText(/^[a-z2-7]{56}\.onion:50001$/)).toBeVisible({ timeout: 20_000 });

		// The public domain needs two-factor authentication; its proxy setup is shown anyway.
		const proxy = page.getByTestId('remote-proxy');
		await expect(proxy.getByText(/Nejdřív zapni dvoufázové ověření/)).toBeVisible();
		await expect(proxy.getByRole('button', { name: 'Zapnout' })).toBeDisabled();
		await proxy.getByLabel('Doména').fill('node.example.org');
		await proxy.getByRole('button', { name: 'Uložit doménu' }).click();
		await expect(proxy.getByText(/reverse_proxy 127\.0\.0\.1:8139/)).toBeVisible();

		// The header says so everywhere.
		const banner = page.getByTestId('remote-banner');
		await expect(banner).toContainText('Vzdálený přístup je zapnutý: Tailscale, Tor');
		await page.evaluate(() => window.scrollTo(0, 0));
		await shoot(page, 'remote-on');
		await tor.scrollIntoViewIfNeeded();
		await shoot(page, 'remote-tor');
		await mobile(browser, '/', 'remote-banner', async (p) => {
			await expect(p.getByTestId('remote-banner')).toBeVisible({ timeout: 30_000 });
		});

		// One click turns everything off.
		await page.goto('/');
		await banner.getByRole('button', { name: 'Vypnout' }).click();
		await expect(banner).toHaveCount(0);
		await page.goto('/settings/remote');
		await expect(tailscale.getByText('Vypnuto', { exact: true })).toBeVisible();
		await expect(tor.getByText('Vypnuto', { exact: true })).toBeVisible();

		await page.goto('/settings/audit');
		await expect(page.getByText('Zapnut vzdálený přístup').first()).toBeVisible();
		await expect(page.getByText('Vypnut vzdálený přístup').first()).toBeVisible();
		expect(errors).toEqual([]);
	});
});
