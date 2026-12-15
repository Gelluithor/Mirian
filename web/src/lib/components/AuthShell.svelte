<script lang="ts">
	import type { Snippet } from 'svelte';
	import { i18n, LOCALE_NAMES, LOCALES, type Locale } from '#lib/i18n/index.svelte.js';
	import Logo from './Logo.svelte';
	import SegmentedControl from './SegmentedControl.svelte';

	let { children }: { children: Snippet } = $props();
	const localeOptions: { value: Locale; label: string }[] = LOCALES.map((value) => ({
		value,
		label: LOCALE_NAMES[value]
	}));
	function setLocale(value: Locale) {
		i18n.locale = value;
	}
</script>

<main class="auth" id="main">
	<div class="column">
		<div class="logo"><Logo size={56} /></div>
		{@render children()}
		<div class="locale">
			<SegmentedControl
				label="Language / Jazyk"
				options={localeOptions}
				value={i18n.locale}
				onchange={setLocale}
			/>
		</div>
	</div>
</main>

<style>
	.auth {
		min-height: 100dvh;
		display: grid;
		place-items: center;
		padding: var(--space-4) var(--space-2);
	}

	.column {
		width: min(420px, 100%);
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
	}

	.logo {
		display: flex;
		justify-content: center;
	}

	.locale {
		display: flex;
		justify-content: center;
	}
</style>
