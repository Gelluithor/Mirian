import { expect, type Page } from '@playwright/test';

/** Collects console errors and CSP violations so a test can assert there were none. */
export function trackErrors(page: Page): string[] {
	const errors: string[] = [];
	page.on('console', (msg) => {
		// Rejected sign-in attempts are expected 4xx responses in some tests.
		if (msg.type() === 'error' && !/\b(400|401)\b/.test(msg.text())) errors.push(msg.text());
	});
	page.on('pageerror', (err) => errors.push(err.message));
	return errors;
}

/** Starts the page in Czech, but keeps a language chosen during the test across reloads. */
export async function startInCzech(page: Page) {
	await page.addInitScript(() => {
		if (!sessionStorage.getItem('e2e.init')) {
			sessionStorage.setItem('e2e.init', '1');
			localStorage.setItem('mirian.locale', 'cs');
		}
	});
}

export async function screenshot(page: Page, name: string, project: string) {
	// Pages with live data keep an SSE stream open, so "networkidle" never comes.
	await page.waitForLoadState('load');
	await expect(page.locator('.boot')).toHaveCount(0);
	await expect(page.locator('.skeleton')).toHaveCount(0, { timeout: 15_000 });
	await page.evaluate(() => document.fonts.ready);
	await page.screenshot({
		path: `../docs/screenshots/${name}-${project}.png`,
		fullPage: !project.startsWith('mobile'),
		animations: 'disabled'
	});
}
