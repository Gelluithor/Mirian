import { expect, test } from '@playwright/test';
import { PASSWORD } from '../playwright.config';
import { screenshot, startInCzech, trackErrors } from './helpers';

test.describe('signed out', () => {
	test.use({ storageState: { cookies: [], origins: [] } });

	test('sign-in page, wrong password and sign-in', async ({ page }, testInfo) => {
		const errors = trackErrors(page);
		await startInCzech(page);
		await page.goto('/bitcoin');
		await expect(page).toHaveURL(/\/login$/);
		await expect(page.getByRole('heading', { level: 1, name: 'Přihlášení' })).toBeVisible();
		await screenshot(page, 'login', testInfo.project.name);

		if (testInfo.project.name === 'desktop-light') {
			await page.getByLabel('Uživatelské jméno').fill('satoshi');
			await page.getByLabel('Heslo', { exact: true }).fill('not the password');
			await page.getByRole('button', { name: 'Přihlásit se' }).click();
			await expect(page.getByRole('alert')).toContainText('Nesprávné uživatelské jméno');
		}

		await page.getByLabel('Uživatelské jméno').fill('satoshi');
		await page.getByLabel('Heslo', { exact: true }).fill(PASSWORD);
		await page.getByRole('button', { name: 'Přihlásit se' }).click();
		await expect(page.getByRole('heading', { level: 1, name: 'Přehled' })).toBeVisible();

		// Signing out from settings ends this session only.
		await page.goto('/settings');
		await page.getByRole('button', { name: 'Odhlásit se', exact: true }).click();
		await expect(page).toHaveURL(/\/login$/);
		await page.goto('/');
		await expect(page).toHaveURL(/\/login$/);
		expect(errors).toEqual([]);
	});
});

test('audit log lists sign-ins', async ({ page }, testInfo) => {
	await startInCzech(page);
	await page.goto('/settings');
	await page.getByRole('link', { name: 'Audit log' }).click();
	await expect(page.getByRole('heading', { level: 1, name: 'Audit log' })).toBeVisible();
	await expect(page.getByText('Vytvoření účtu')).toBeVisible();
	await expect(page.getByText('Změna připojení k nodu')).toBeVisible();
	await screenshot(page, 'audit', testInfo.project.name);
});

test('"sign out all devices" asks for confirmation', async ({ page }) => {
	await startInCzech(page);
	await page.goto('/settings');
	await page.getByRole('button', { name: 'Odhlásit všechna zařízení' }).click();
	const dialog = page.getByRole('dialog', { name: 'Odhlásit všechna zařízení?' });
	await expect(dialog).toBeVisible();
	await dialog.getByRole('button', { name: 'Zrušit' }).click();
	await expect(dialog).toBeHidden();
	await expect(page.getByRole('heading', { level: 1, name: 'Nastavení' })).toBeVisible();
});
