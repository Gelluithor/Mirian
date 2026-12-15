import { cs, en, type MessageKey, type Messages } from './messages';

export type Locale = 'cs' | 'en';
export const LOCALES: readonly Locale[] = ['cs', 'en'];
export const LOCALE_NAMES: Record<Locale, string> = { cs: 'Čeština', en: 'English' };

const STORAGE_KEY = 'mirian.locale';
const dictionaries: Record<Locale, Messages> = { cs, en };

function initialLocale(): Locale {
	if (typeof document !== 'undefined') {
		const lang = document.documentElement.lang;
		if (lang === 'cs' || lang === 'en') return lang;
	}
	return 'en';
}

let current = $state<Locale>(initialLocale());

export const i18n = {
	get locale(): Locale {
		return current;
	},
	set locale(value: Locale) {
		current = value;
		if (typeof document === 'undefined') return;
		document.documentElement.lang = value;
		try {
			localStorage.setItem(STORAGE_KEY, value);
		} catch {
			// Storage can be unavailable (private mode); the choice then lasts for this visit.
		}
	}
};

/** Translates a key for the current locale. */
export function t(key: MessageKey): string {
	return dictionaries[current][key];
}

/** Formats a number for the current locale. */
export function formatNumber(value: number, options?: Intl.NumberFormatOptions): string {
	return new Intl.NumberFormat(current, options).format(value);
}

/** Formats a date and time for the current locale. */
export function formatDateTime(value: Date, options?: Intl.DateTimeFormatOptions): string {
	return new Intl.DateTimeFormat(
		current,
		options ?? { dateStyle: 'medium', timeStyle: 'short' }
	).format(value);
}

/** Translates a key and fills `{name}` placeholders. */
export function tf(key: MessageKey, params: Record<string, string | number>): string {
	return t(key).replace(/\{(\w+)\}/g, (match, name: string) =>
		name in params ? String(params[name]) : match
	);
}

/** Whether a dynamic string (e.g. a server code) has a translation. */
export function isMessageKey(key: string): key is MessageKey {
	return key in dictionaries[current];
}

/** Translates a dynamic key, falling back to `fallback` when it is unknown. */
export function tDynamic(key: string, fallback: string): string {
	return isMessageKey(key) ? t(key) : fallback;
}

/** Like {@link tDynamic}, filling `{name}` placeholders. */
export function tfDynamic(
	key: string,
	params: Record<string, string | number>,
	fallback: string
): string {
	return isMessageKey(key) ? tf(key, params) : fallback;
}
