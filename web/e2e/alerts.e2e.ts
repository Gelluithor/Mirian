import { createHmac } from 'node:crypto';
import { createServer, type IncomingHttpHeaders, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { devices, expect, test, type Browser, type Page } from '@playwright/test';
import { AUTH_FILE, PASSWORD } from '../playwright.config';
import { screenshot, startInCzech, trackErrors } from './helpers';

// Alert channels against a local receiver: nothing leaves this machine.

interface Received {
	path: string;
	headers: IncomingHttpHeaders;
	body: string;
}

async function receiver(): Promise<{ server: Server; port: number; received: Received[] }> {
	const received: Received[] = [];
	const server = createServer((req, res) => {
		let body = '';
		req.on('data', (chunk: Buffer) => (body += chunk.toString('utf8')));
		req.on('end', () => {
			received.push({ path: req.url ?? '/', headers: req.headers, body });
			res.writeHead(200).end('{}');
		});
	});
	await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
	return { server, port: (server.address() as AddressInfo).port, received };
}

async function confirmIfAsked(page: Page) {
	const dialog = page.getByRole('dialog', { name: 'Potvrď heslo' });
	if (await dialog.isVisible({ timeout: 2_000 }).catch(() => false)) {
		await dialog.getByLabel('Heslo').fill(PASSWORD);
		await dialog.getByRole('button', { name: 'Potvrdit' }).click();
	}
}

async function shoot(page: Page, name: string) {
	for (const scheme of ['light', 'dark'] as const) {
		await page.emulateMedia({ colorScheme: scheme });
		await screenshot(page, name, `desktop-${scheme}`);
	}
	await page.emulateMedia({ colorScheme: 'light' });
}

async function mobile(browser: Browser, name: string) {
	for (const scheme of ['light', 'dark'] as const) {
		const context = await browser.newContext({
			...devices['Pixel 7'],
			colorScheme: scheme,
			baseURL: 'http://127.0.0.1:8137',
			storageState: AUTH_FILE
		});
		const page = await context.newPage();
		await startInCzech(page);
		await page.goto('/alerts');
		await expect(page.getByText('Domácí server')).toBeVisible();
		await screenshot(page, name, `mobile-${scheme}`);
		await context.close();
	}
}

test('alert channels send a signed test message', async ({ page, browser }, testInfo) => {
	test.skip(testInfo.project.name !== 'desktop-light', 'changes shared state');
	const errors = trackErrors(page);
	const { server, port, received } = await receiver();
	try {
		await startInCzech(page);
		await page.goto('/alerts');
		await expect(page.getByRole('heading', { level: 1, name: 'Upozornění' })).toBeVisible();
		await expect(page.getByText('Zatím žádný kanál')).toBeVisible();

		// A webhook with a signing secret.
		await page.getByRole('button', { name: 'Přidat kanál' }).click();
		const sheet = page.getByRole('dialog', { name: 'Přidat kanál' });
		await sheet.getByRole('radio', { name: 'Webhook' }).check({ force: true });
		await sheet.getByLabel('Název').fill('Domácí server');
		await sheet.getByLabel('URL').fill(`http://127.0.0.1:${port}/mirian`);
		await sheet.getByLabel('Podpisový klíč').fill('e2e-signing-secret');
		await shoot(page, 'alerts-channel');
		await sheet.getByRole('button', { name: 'Uložit' }).click();
		await confirmIfAsked(page);
		await expect(sheet).toBeHidden();

		// ntfy, pointed at the same local receiver.
		await page.getByRole('button', { name: 'Přidat kanál' }).click();
		await sheet.getByLabel('Název').fill('Telefon');
		await sheet.getByLabel('Server').fill(`http://127.0.0.1:${port}`);
		await sheet.getByLabel('Téma').fill('muj-node');
		await sheet.getByLabel('Přístupový token').fill('tk_e2e');
		await sheet.getByRole('button', { name: 'Uložit' }).click();
		await confirmIfAsked(page);
		await expect(sheet).toBeHidden();

		// Each channel sends a test message on request.
		const hook = page.locator('li.channel', { hasText: 'Domácí server' });
		await hook.getByRole('button', { name: 'Odeslat testovací zprávu' }).click();
		await expect(hook.getByText('Testovací zpráva odeslána.')).toBeVisible();
		const message = received.find((r) => r.path === '/mirian');
		expect(message).toBeDefined();
		const body = JSON.parse(message?.body ?? '{}') as Record<string, unknown>;
		expect(body.event).toBe('test');
		expect(body.title).toBe('Testovací zpráva z Mirianu');
		const signature = createHmac('sha256', 'e2e-signing-secret')
			.update(message?.body ?? '')
			.digest('hex');
		expect(message?.headers['x-mirian-signature']).toBe(`sha256=${signature}`);

		const phone = page.locator('li.channel', { hasText: 'Telefon' });
		await phone.getByRole('button', { name: 'Odeslat testovací zprávu' }).click();
		await expect(phone.getByText('Testovací zpráva odeslána.')).toBeVisible();
		const push = received.find((r) => r.path === '/');
		expect(push?.headers.authorization).toBe('Bearer tk_e2e');
		expect(JSON.parse(push?.body ?? '{}')).toMatchObject({ topic: 'muj-node' });

		// Secrets never come back to the browser.
		const overview = await page.request.get('/api/alerts');
		const text = await overview.text();
		expect(text).not.toContain('e2e-signing-secret');
		expect(text).not.toContain('tk_e2e');
		expect(text).toContain('"secret_set":true');

		// Rules with thresholds; the messages in Czech.
		await page.getByLabel('Minut bez bloku').fill('abc');
		await page.getByRole('button', { name: 'Uložit' }).click();
		await expect(page.getByText('Zadej hranice jako celá čísla.')).toBeVisible();
		await page.getByLabel('Minut bez bloku').fill('90');
		await page.getByRole('radio', { name: 'Čeština' }).check({ force: true });
		await page.getByRole('button', { name: 'Uložit' }).click();
		await expect(page.getByText('Uloženo', { exact: true })).toBeVisible();
		await page.reload();
		await expect(page.getByLabel('Minut bez bloku')).toHaveValue('90');

		await shoot(page, 'alerts');
		await mobile(browser, 'alerts');

		// A channel that cannot be reached shows why.
		await phone.getByRole('button', { name: 'Upravit' }).click();
		const edit = page.getByRole('dialog', { name: 'Upravit kanál' });
		await expect(edit.getByText('Uloženo. Nech prázdné, ať zůstane.')).toBeVisible();
		await edit.getByLabel('Server').fill('http://127.0.0.1:9');
		await edit.getByRole('button', { name: 'Uložit' }).click();
		await confirmIfAsked(page);
		await expect(edit).toBeHidden();
		await phone.getByRole('button', { name: 'Odeslat testovací zprávu' }).click();
		await expect(phone.getByText(/nepodařilo doručit: could not connect/)).toBeVisible();

		// Remove both channels again.
		for (const name of ['Telefon', 'Domácí server']) {
			await page
				.locator('li.channel', { hasText: name })
				.getByRole('button', { name: 'Upravit' })
				.click();
			await page
				.getByRole('dialog', { name: 'Upravit kanál' })
				.getByRole('button', { name: 'Smazat' })
				.click();
			await expect(page.locator('li.channel', { hasText: name })).toHaveCount(0);
		}
		await expect(page.getByText('Zatím žádný kanál')).toBeVisible();
	} finally {
		server.close();
	}
	expect(errors.filter((e) => !/\b502\b/.test(e))).toEqual([]);
});
