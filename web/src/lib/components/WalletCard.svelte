<script lang="ts">
	import Copy from '@lucide/svelte/icons/copy';
	import Check from '@lucide/svelte/icons/check';
	import Wallet from '@lucide/svelte/icons/wallet';
	import { resolve } from '$app/paths';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import Button from './Button.svelte';
	import Card from './Card.svelte';
	import QrCode from './QrCode.svelte';

	/** electrs address as the server reports it, e.g. `0.0.0.0:50001`. */
	let { address }: { address: string } = $props();

	const parsed = $derived.by(() => {
		const match = /^\[?(.+?)\]?:(\d+)$/.exec(address);
		return match ? { host: match[1] ?? '', port: match[2] ?? '' } : null;
	});
	const loopback = $derived(
		parsed !== null && (parsed.host.startsWith('127.') || parsed.host === '::1')
	);
	const host = $derived.by(() => {
		if (!parsed) return '';
		const unspecified = parsed.host === '0.0.0.0' || parsed.host === '::';
		return unspecified ? window.location.hostname : parsed.host;
	});
	const server = $derived(
		parsed ? `${host.includes(':') ? `[${host}]` : host}:${parsed.port}` : address
	);

	let copied = $state(false);
	async function copy() {
		try {
			await navigator.clipboard.writeText(server);
			copied = true;
			setTimeout(() => (copied = false), 2000);
		} catch {
			copied = false;
		}
	}
</script>

<Card>
	<div class="wallet">
		<div class="text">
			<h3 class="headline"><Wallet size={18} aria-hidden="true" /> {t('wallet.title')}</h3>
			<p class="callout secondary">{t('wallet.body')}</p>
			<p class="server title3 numeric">{server}</p>
			<p class="footnote secondary">{t('wallet.protocol')}</p>
			{#if loopback}
				<p class="footnote warning">{t('wallet.loopback')}</p>
				<a class="footnote link" href={resolve('/electrs/config')}>{t('wallet.editConfig')}</a>
			{/if}
			<div>
				<Button variant="tinted" onclick={copy}>
					{#if copied}
						<Check size={16} aria-hidden="true" /> {t('common.copied')}
					{:else}
						<Copy size={16} aria-hidden="true" /> {t('common.copy')}
					{/if}
				</Button>
			</div>
		</div>
		<!-- A phone cannot reach this computer's loopback address, so no code to scan. -->
		{#if !loopback}
			<QrCode text={server} label={tf('wallet.qr', { server })} />
		{/if}
	</div>
</Card>

<style>
	.wallet {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-3);
		align-items: center;
		justify-content: space-between;
	}

	.text {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		flex: 1 1 260px;
	}

	h3 {
		display: flex;
		align-items: center;
		gap: var(--space-1);
	}

	h3 :global(svg) {
		color: var(--color-accent);
	}

	.server {
		font-family: var(--font-mono);
		word-break: break-all;
	}

	.warning {
		color: var(--color-warning);
	}

	.link {
		color: var(--color-accent);
		font-weight: 600;
		text-decoration: none;
	}
</style>
