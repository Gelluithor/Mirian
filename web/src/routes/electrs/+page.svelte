<script lang="ts">
	import ServiceCard from '#lib/components/ServiceCard.svelte';
	import UpdateCard from '#lib/components/UpdateCard.svelte';
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import DatabaseZap from '@lucide/svelte/icons/database-zap';
	import Card from '#lib/components/Card.svelte';
	import EmptyState from '#lib/components/EmptyState.svelte';
	import ListRow from '#lib/components/ListRow.svelte';
	import ListSection from '#lib/components/ListSection.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import WalletCard from '#lib/components/WalletCard.svelte';
	import { formatNumber, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';
	import { live } from '#lib/live.svelte.js';

	onMount(() => live.use());

	const snapshot = $derived(live.snapshot);
	const e = $derived(snapshot?.electrs ?? null);
	const num = (v: number | null | undefined) => (v == null ? '—' : formatNumber(v));
	const lag = $derived.by(() => {
		if (!e || e.lag === null) return '—';
		return e.lag === 0
			? t('overview.electrs.inSync')
			: tf('overview.electrs.behind', { blocks: formatNumber(e.lag) });
	});
</script>

<svelte:head><title>{t('nav.electrs')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.electrs')} />

<ServiceCard service="electrs" />
<div class="gap"></div>
<UpdateCard software="electrs" />
<div class="gap"></div>

{#if snapshot === null}
	<Card><Skeleton lines={4} /></Card>
{:else if !snapshot.configured || e === null}
	<Card>
		<EmptyState icon={DatabaseZap} title={t('electrs.notConnected')}>
			{t('electrs.notConnectedHint')}
			<a href={resolve('/settings/node')}>{t('overview.sync.connect')}</a>
		</EmptyState>
	</Card>
{:else}
	<div class="sections">
		<ListSection
			header={t('electrs.status')}
			footer={e.state === 'ok' ? undefined : (e.message ?? undefined)}
		>
			<ListRow label={t('electrs.state')} value={tDynamic(`state.electrs.${e.state}`, e.state)} />
			<ListRow label={t('bitcoin.version')} value={e.version ?? '—'} />
			<ListRow label={t('electrs.height')} value={num(e.height)} />
			<ListRow label={t('electrs.lag')} value={lag} />
			<ListRow
				label={t('electrs.clients')}
				value={e.clients === null ? t('electrs.clientsUnknown') : formatNumber(e.clients)}
			/>
		</ListSection>
		{#if e.metrics}
			<ListSection header={t('electrs.metrics')}>
				<ListRow label={t('electrs.requests')} value={num(e.metrics.rpc_requests)} />
				<ListRow
					label={t('electrs.latency')}
					value={e.metrics.rpc_mean_seconds === null
						? '—'
						: `${formatNumber(e.metrics.rpc_mean_seconds * 1000, { maximumFractionDigits: 1 })} ms`}
				/>
				<ListRow label={t('electrs.mempool')} value={num(e.metrics.mempool_txs)} />
			</ListSection>
		{/if}
	</div>
	{#if e.address}
		<h2 class="title3 section-title">{t('wallet.section')}</h2>
		<WalletCard address={e.address} />
	{/if}
{/if}

<style>
	.gap {
		height: var(--space-3);
	}

	.sections {
		display: grid;
		gap: var(--space-3);
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 380px), 1fr));
		align-items: start;
	}

	.section-title {
		margin: var(--space-4) 0 var(--space-2);
	}
</style>
