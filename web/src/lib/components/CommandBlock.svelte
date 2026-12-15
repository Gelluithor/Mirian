<script lang="ts">
	import Check from '@lucide/svelte/icons/check';
	import Copy from '@lucide/svelte/icons/copy';
	import { t } from '#lib/i18n/index.svelte.js';

	/** A shell command to run on the server, with a button that copies it. */
	let { command, label }: { command: string; label?: string } = $props();

	let copied = $state(false);
	async function copy() {
		try {
			await navigator.clipboard.writeText(command);
			copied = true;
			setTimeout(() => (copied = false), 2000);
		} catch {
			copied = false;
		}
	}
</script>

<div class="command">
	{#if label}<p class="footnote secondary">{label}</p>{/if}
	<div class="box">
		<code>{command}</code>
		<button type="button" class="copy footnote" onclick={copy} aria-live="polite">
			{#if copied}
				<Check size={16} aria-hidden="true" />{t('common.copied')}
			{:else}
				<Copy size={16} aria-hidden="true" />{t('common.copy')}
			{/if}
		</button>
	</div>
</div>

<style>
	.command {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin-top: var(--space-2);
	}

	.command p {
		margin: 0;
	}

	.box {
		display: flex;
		align-items: flex-start;
		gap: var(--space-2);
		padding: var(--space-2);
		border-radius: var(--radius-sm);
		background: var(--color-fill-secondary);
	}

	code {
		flex: 1;
		font-family: var(--font-mono);
		font-size: 13px;
		line-height: 1.5;
		overflow-wrap: anywhere;
		white-space: pre-wrap;
	}

	.copy {
		flex: none;
		display: inline-flex;
		align-items: center;
		gap: 4px;
		min-height: 32px;
		padding: 0 var(--space-1);
		border: none;
		background: none;
		color: var(--color-accent);
		cursor: pointer;
	}
</style>
