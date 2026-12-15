import { readFileSync } from 'node:fs';
import { expect, test } from '@playwright/test';
import {
	AUTH_FILE,
	DATA_DIR,
	NODE_DATADIR,
	NODE_ELECTRUM,
	NODE_MONITORING,
	NODE_RPC_PORT,
	PASSWORD
} from '../playwright.config';
import { screenshot, startInCzech, trackErrors } from './helpers';

test('first run: setup code, account creation and sign-in', async ({ page }) => {
	const errors = trackErrors(page);
	await startInCzech(page);

	// Every route leads to setup while no account exists.
	await page.goto('/settings');
	await expect(page).toHaveURL(/\/setup$/);
	await expect(page.getByRole('heading', { level: 1, name: 'Vítej v Mirianu' })).toBeVisible();

	for (const scheme of ['light', 'dark'] as const) {
		await page.emulateMedia({ colorScheme: scheme });
		await screenshot(page, 'setup-code', `desktop-${scheme}`);
	}
	await page.emulateMedia({ colorScheme: 'light' });

	await page.getByLabel('Setup kód').fill('WRONG-CODE-0000');
	await page.getByRole('button', { name: 'Ověřit kód' }).click();
	await expect(page.getByRole('alert')).toContainText('Kód nesouhlasí');

	const code = readFileSync(`${DATA_DIR}/setup-code`, 'utf8').trim();
	expect(code).toMatch(/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/);
	await page.getByLabel('Setup kód').fill(code.toLowerCase());
	await page.getByRole('button', { name: 'Ověřit kód' }).click();
	await expect(page.getByText('Vytvoř si účet')).toBeVisible();

	await page.getByLabel('Uživatelské jméno').fill('satoshi');
	const password = page.getByLabel('Heslo', { exact: true });
	await password.fill('password1234');
	await expect(page.getByRole('meter', { name: 'Síla hesla' })).toHaveAttribute(
		'aria-valuetext',
		/slabé/i
	);
	await expect(page.getByRole('button', { name: 'Vytvořit účet' })).toBeDisabled();

	await page.getByRole('button', { name: 'Navrhnout passphrase' }).click();
	await expect(password).toHaveValue(/^[a-z-]+(-[a-z-]+){5}$/);
	await expect(page.getByText('Navržená passphrase')).toBeVisible();

	await password.fill(PASSWORD);
	await page.getByLabel('Heslo znovu').fill(PASSWORD);
	await expect(page.getByRole('meter', { name: 'Síla hesla' })).toHaveAttribute(
		'aria-valuetext',
		/silné/i
	);
	for (const scheme of ['light', 'dark'] as const) {
		await page.emulateMedia({ colorScheme: scheme });
		await screenshot(page, 'setup-account', `desktop-${scheme}`);
	}
	await page.getByRole('button', { name: 'Vytvořit účet' }).click();

	await expect(page).toHaveURL(/\/$/);
	await expect(page.getByRole('heading', { level: 1, name: 'Přehled' })).toBeVisible();

	// The session cookie is HttpOnly, Secure and SameSite=Strict.
	const cookies = await page.context().cookies();
	const session = cookies.find((c) => c.name === '__Host-mirian_session');
	expect(session).toMatchObject({ httpOnly: true, secure: true, sameSite: 'Strict' });

	// Setup is gone, and the code file was deleted.
	await page.goto('/setup');
	await expect(page).toHaveURL(/\/$/);
	expect(() => readFileSync(`${DATA_DIR}/setup-code`)).toThrow();

	// Connect the regtest node. The password was just entered, so no confirmation is needed.
	await expect(page.getByText('Node zatím není připojený')).toBeVisible();
	await page.getByRole('link', { name: 'Připojit existující node' }).click();
	await expect(page.getByRole('heading', { level: 1, name: 'Připojení k nodu' })).toBeVisible();
	await page.getByRole('radio', { name: 'Regtest' }).check({ force: true });
	await page.getByLabel('Datový adresář Bitcoin Core').fill(NODE_DATADIR);
	await page.getByLabel('RPC port').fill(NODE_RPC_PORT);
	await page.getByLabel('Adresa electrs', { exact: true }).fill(NODE_ELECTRUM);
	await page.getByLabel('Adresa metrik electrs').fill(NODE_MONITORING);
	await page.getByRole('button', { name: 'Vyzkoušet' }).click();
	await expect(page.getByText(/Bitcoin Core · 32\.\d+\.\d+ · regtest/)).toBeVisible();
	await expect(page.getByText(/electrs\/0\.12\.\d+ · výška/)).toBeVisible();
	for (const scheme of ['light', 'dark'] as const) {
		await page.emulateMedia({ colorScheme: scheme });
		await screenshot(page, 'node-connection', `desktop-${scheme}`);
	}
	await page.emulateMedia({ colorScheme: 'light' });
	await page.getByRole('button', { name: 'Uložit připojení' }).click();
	await expect(page).toHaveURL(/\/$/);
	await expect(page.getByText('Node je synchronizovaný')).toBeVisible({ timeout: 20_000 });

	// Restart electrs (through the stand-in systemctl, which really restarts it). This runs
	// here because the other projects run in parallel and expect electrs to be up.
	await page.goto('/electrs');
	await expect(page.locator('.service .headline')).toHaveText('Běží');
	await page.getByRole('button', { name: 'Restartovat' }).click();
	const sheet = page.getByRole('dialog', { name: 'Restartovat electrs?' });
	await expect(sheet).toContainText('Peněženky připojené přes electrs se na chvíli odpojí');
	for (const scheme of ['light', 'dark'] as const) {
		await page.emulateMedia({ colorScheme: scheme });
		await screenshot(page, 'service-restart', `desktop-${scheme}`);
	}
	await page.emulateMedia({ colorScheme: 'light' });
	await sheet.getByRole('button', { name: 'Restartovat' }).click();
	await expect(sheet).toBeHidden();
	await expect(page.locator('.service .headline')).toHaveText('Běží', { timeout: 20_000 });
	await expect(page.getByText('electrs/0.12.1')).toBeVisible({ timeout: 30_000 });

	expect(errors).toEqual([]);
	await page.context().storageState({ path: AUTH_FILE });
});
