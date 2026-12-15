<script lang="ts">
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import { t } from '#lib/i18n/index.svelte.js';

	let { value }: { value: string } = $props();
</script>

<details class="fingerprint">
	<summary class="footnote secondary">
		<ShieldCheck size={16} aria-hidden="true" />
		{t('tls.fingerprint')}
	</summary>
	<p class="footnote secondary">{t('tls.fingerprintHint')}</p>
	<code>{value}</code>
</details>

<style>
	.fingerprint {
		padding: 0 var(--space-0-5);
	}

	summary {
		display: inline-flex;
		align-items: center;
		gap: var(--space-0-5);
		min-height: var(--hit-target);
		cursor: pointer;
	}

	p {
		margin-bottom: var(--space-1);
	}

	code {
		display: block;
		font: var(--text-caption1);
		font-family: var(--font-mono);
		word-break: break-all;
		padding: var(--space-1) var(--space-1-5);
		border-radius: var(--radius-sm);
		background: var(--color-fill-secondary);
	}
</style>
