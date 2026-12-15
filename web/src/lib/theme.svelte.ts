export type ThemePreference = 'system' | 'light' | 'dark';

const STORAGE_KEY = 'mirian.theme';

function initialPreference(): ThemePreference {
	if (typeof document !== 'undefined') {
		const value = document.documentElement.dataset.theme;
		if (value === 'light' || value === 'dark') return value;
	}
	return 'system';
}

let preference = $state<ThemePreference>(initialPreference());

const darkQuery =
	typeof window !== 'undefined' ? window.matchMedia('(prefers-color-scheme: dark)') : null;
let systemDark = $state(darkQuery?.matches ?? false);
darkQuery?.addEventListener('change', (event) => {
	systemDark = event.matches;
});

/** Theme preference; "system" follows prefers-color-scheme. */
export const theme = {
	get preference(): ThemePreference {
		return preference;
	},
	/** The theme actually shown (for canvas drawing, which cannot use CSS variables). */
	get resolved(): 'light' | 'dark' {
		if (preference === 'system') return systemDark ? 'dark' : 'light';
		return preference;
	},
	set preference(value: ThemePreference) {
		preference = value;
		const root = document.documentElement;
		if (value === 'system') delete root.dataset.theme;
		else root.dataset.theme = value;
		try {
			if (value === 'system') localStorage.removeItem(STORAGE_KEY);
			else localStorage.setItem(STORAGE_KEY, value);
		} catch {
			// Storage can be unavailable (private mode); the choice then lasts for this visit.
		}
	}
};
