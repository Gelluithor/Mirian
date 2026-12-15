<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import Boxes from '@lucide/svelte/icons/boxes';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import CircleCheck from '@lucide/svelte/icons/circle-check';
	import Cpu from '@lucide/svelte/icons/cpu';
	import DatabaseZap from '@lucide/svelte/icons/database-zap';
	import Gauge from '@lucide/svelte/icons/gauge';
	import HardDrive from '@lucide/svelte/icons/hard-drive';
	import Layers from '@lucide/svelte/icons/layers';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import Users from '@lucide/svelte/icons/users';
	import { activeAlerts } from '#lib/alerts.svelte.js';
	import { api, type History, type HistoryRange, type SeriesName } from '#lib/api.js';
	import Card from '#lib/components/Card.svelte';
	import Chart from '#lib/components/Chart.svelte';
	import CommandBlock from '#lib/components/CommandBlock.svelte';
	import MetricCard from '#lib/components/MetricCard.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import SyncRing from '#lib/components/SyncRing.svelte';
	import WalletCard from '#lib/components/WalletCard.svelte';
	import {
		bitcoinVersion,
		formatAgo,
		formatBytes,
		formatDuration,
		formatFee,
		formatPercent,
		networkLabel
	} from '#lib/format.js';
	import { formatNumber, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';
	import { live } from '#lib/live.svelte.js';
	import { heroState } from '#lib/status.js';

	onMount(() => live.use());

	// A clock for "4 minutes ago" that ticks even between snapshots.
	let now = $state(Date.now());
	onMount(() => {
		const timer = setInterval(() => (now = Date.now()), 15_000);
		return () => clearInterval(timer);
	});

	const snapshot = $derived(live.snapshot);
	const hero = $derived(heroState(snapshot));
	const bitcoin = $derived(snapshot?.bitcoin?.state === 'ok' ? snapshot.bitcoin : null);
	const electrs = $derived(snapshot?.electrs ?? null);
	const system = $derived(snapshot?.system ?? null);
	const waiting = $derived(t('overview.metric.waiting'));

	const peersDetail = $derived.by(() => {
		const p = bitcoin?.peers;
		if (!p) return undefined;
		const nets = Object.entries(p.by_network)
			.map(([name, n]) => `${networkLabel(name)} ${formatNumber(n)}`)
			.join(' · ');
		const dir = tf('overview.peers.detail', { out: p.outbound, in: p.inbound });
		return nets ? `${dir} · ${nets}` : dir;
	});

	const electrsValue = $derived.by(() => {
		if (!snapshot?.configured) return null;
		if (!electrs) return '—';
		if (electrs.height !== null) return formatNumber(electrs.height);
		return tDynamic(`state.electrs.${electrs.state}`, electrs.state);
	});

	const electrsDetail = $derived.by(() => {
		if (!snapshot?.configured) return undefined;
		if (!electrs) return t('overview.electrs.notConfigured');
		const parts: string[] = [];
		if (electrs.state !== 'ok' && electrs.height !== null) {
			parts.push(tDynamic(`state.electrs.${electrs.state}`, ''));
		}
		if (electrs.lag !== null) {
			parts.push(
				electrs.lag === 0
					? t('overview.electrs.inSync')
					: tf('overview.electrs.behind', { blocks: formatNumber(electrs.lag) })
			);
		}
		if (electrs.clients !== null) {
			parts.push(tf('overview.electrs.clients', { count: formatNumber(electrs.clients) }));
		}
		return parts.filter(Boolean).join(' · ');
	});

	const diskDetail = $derived.by(() => {
		const d = system?.disk;
		if (!d) return undefined;
		const used = d.total > 0 ? (d.total - d.available) / d.total : 0;
		const parts = [
			tf('overview.disk.of', { total: formatBytes(d.total), used: formatPercent(used, 0) })
		];
		if (d.full_in_seconds !== null) {
			parts.push(tf('overview.disk.fullIn', { time: formatDuration(d.full_in_seconds) }));
		}
		return parts.join(' · ');
	});

	// Like the low-disk alert: below 10 % free (the default threshold).
	const diskTone = $derived.by(() => {
		const d = system?.disk;
		if (!d || d.total === 0) return null;
		return d.available / d.total < 0.1 ? ('warning' as const) : null;
	});
	const peersTone = $derived(
		bitcoin?.peers && bitcoin.peers.total === 0 && snapshot?.network !== 'regtest'
			? ('warning' as const)
			: null
	);
	const electrsTone = $derived(electrs && electrs.state !== 'ok' ? ('warning' as const) : null);

	const systemDetail = $derived.by(() => {
		if (!system) return undefined;
		const parts = [
			tf('overview.system.memory', {
				used: formatBytes(system.memory_used),
				total: formatBytes(system.memory_total)
			})
		];
		if (system.temperature_c !== null) {
			parts.push(`${formatNumber(system.temperature_c, { maximumFractionDigits: 0 })} °C`);
		}
		parts.push(tf('overview.system.uptime', { time: formatDuration(system.uptime_seconds) }));
		return parts.join(' · ');
	});

	const feesValue = $derived.by(() => {
		const m = bitcoin?.mempool;
		if (!m) return null;
		return m.fee_fast === null ? '—' : formatFee(m.fee_fast);
	});

	const feesDetail = $derived.by(() => {
		const m = bitcoin?.mempool;
		if (!m) return undefined;
		if (m.fee_fast === null) return t('overview.fees.unavailable');
		return tf('overview.fees.detail', {
			medium: m.fee_medium === null ? '—' : formatFee(m.fee_medium),
			slow: m.fee_slow === null ? '—' : formatFee(m.fee_slow)
		});
	});

	// ------------------------------------------------------------------ history

	let range = $state<HistoryRange>('24h');
	let history = $state<History | null>(null);
	const SERIES: SeriesName[] = [
		'peers_in',
		'peers_out',
		'mempool_txs',
		'fee_fast',
		'fee_medium',
		'fee_slow',
		'cpu',
		'disk_used'
	];

	async function loadHistory(r: HistoryRange) {
		try {
			const data = await api.history(r, SERIES);
			if (r === range) history = data;
		} catch {
			// Keep the previous charts; the next refresh tries again.
		}
	}

	$effect(() => {
		const r = range;
		history = null;
		void loadHistory(r);
		const timer = setInterval(() => void loadHistory(r), 60_000);
		return () => clearInterval(timer);
	});

	const ranges = $derived([
		{ value: '24h' as const, label: t('chart.range.day') },
		{ value: '7d' as const, label: t('chart.range.week') },
		{ value: '30d' as const, label: t('chart.range.month') }
	]);
	const count = (v: number) => formatNumber(v, { maximumFractionDigits: 0 });
</script>

<svelte:head><title>{t('nav.overview')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.overview')}>
	{#snippet subtitle()}
		<span class="meta">
			{#if snapshot?.network && snapshot.network !== 'main'}
				<span class="network caption">{snapshot.network}</span>
			{/if}
			{#if snapshot}
				<span class="live footnote" class:off={!live.streaming} role="status">
					<span class="dot" aria-hidden="true"></span>
					{live.streaming ? t('overview.live') : t('overview.reconnecting')}
				</span>
			{/if}
		</span>
	{/snippet}
</PageHeader>

{#if activeAlerts.count > 0}
	<Card class="attention" data-testid="overview-alerts">
		<div class="attention-head">
			<h2 class="headline">{t('overview.alerts.title')}</h2>
			<a class="footnote all" href={resolve('/alerts')}>
				{t('overview.alerts.all')}<ChevronRight size={14} aria-hidden="true" />
			</a>
		</div>
		<ul>
			{#each activeAlerts.events.slice(0, 3) as event (event.id)}
				<li class={event.severity}>
					<span class="dot" aria-hidden="true"></span>
					<div>
						<p class="callout strong">{event.title}</p>
						<p class="footnote secondary">
							{event.body} · {tf('alerts.since', { when: formatAgo(event.started_at, now) })}
						</p>
					</div>
				</li>
			{/each}
		</ul>
	</Card>
{/if}

<Card class="hero">
	<!-- A synced node needs no big ring: a compact row leaves room for what changes. -->
	<div class="hero-body" class:compact={hero.kind === 'synced'} aria-live="polite">
		{#if hero.kind === 'syncing'}
			<SyncRing progress={hero.progress} label={t('overview.sync.title')} />
		{:else if hero.kind === 'synced'}
			<span class="synced" aria-hidden="true"><CircleCheck size={30} strokeWidth={2} /></span>
		{:else}
			<SyncRing progress={null} label={t('overview.sync.title')} />
		{/if}
		<div class="hero-text">
			<p class="footnote secondary">{t('overview.sync.title')}</p>
			{#if hero.kind === 'loading'}
				<h2 class="title2">{t('status.loading')}</h2>
			{:else if hero.kind === 'not_connected'}
				<h2 class="title2">{t('overview.sync.notConnected')}</h2>
				<p class="callout secondary">{t('overview.sync.notConnectedHint')}</p>
				<p class="links">
					<a class="button-link" href={resolve('/install')}>{t('overview.sync.install')}</a>
					<a class="button-link tinted" href={resolve('/settings/node')}>
						{t('overview.sync.connect')}
					</a>
				</p>
			{:else if hero.kind === 'problem'}
				<h2 class="title2">{tDynamic(`state.bitcoin.${hero.state}`, hero.state)}</h2>
				<p class="callout secondary">{tDynamic(`state.bitcoin.${hero.state}.hint`, '')}</p>
				{#if hero.fix}
					<CommandBlock command={hero.fix} label={t('state.bitcoin.cookie_unreadable.fix')} />
				{/if}
				{#if hero.message}
					<details>
						<summary class="footnote">{t('common.details')}</summary>
						<p class="footnote secondary mono">{hero.message}</p>
					</details>
				{/if}
			{:else if hero.kind === 'syncing'}
				<h2 class="title2">
					{hero.eta === null
						? t('overview.sync.syncing')
						: tf('overview.sync.remaining', { time: formatDuration(hero.eta) })}
				</h2>
				<p class="callout secondary">
					{tf('overview.sync.blocks', {
						blocks: formatNumber(hero.blocks),
						headers: formatNumber(hero.headers)
					})}
				</p>
				{#if electrs}<p class="footnote secondary">{t('overview.sync.electrsWaits')}</p>{/if}
			{:else}
				<h2 class="title2">{t('overview.sync.synced')}</h2>
				{#if hero.lastBlock !== null}
					<p class="callout secondary">
						{tf('overview.sync.lastBlock', { ago: formatAgo(hero.lastBlock, now) })}
					</p>
				{/if}
				{#if hero.version}
					<p class="footnote secondary">Bitcoin Core {bitcoinVersion(hero.version)}</p>
				{/if}
			{/if}
		</div>
	</div>
</Card>

{#if snapshot?.bitcoin && snapshot.bitcoin.config_warnings.length > 0}
	<Card class="notice">
		<div class="notice-body">
			<TriangleAlert size={20} aria-hidden="true" />
			<ul>
				{#each snapshot.bitcoin.config_warnings as warning (warning)}
					<li class="callout">{tDynamic(`configWarning.${warning}`, warning)}</li>
				{/each}
			</ul>
		</div>
	</Card>
{/if}

<h2 class="title3 section-title">{t('overview.metrics.title')}</h2>
<div class="grid">
	<MetricCard
		label={t('overview.metric.blocks')}
		icon={Boxes}
		value={bitcoin?.blocks != null ? formatNumber(bitcoin.blocks) : null}
		detail={bitcoin?.last_block_time != null
			? tf('overview.sync.lastBlock', { ago: formatAgo(bitcoin.last_block_time, now) })
			: undefined}
		pendingText={waiting}
	/>
	<MetricCard
		label={t('overview.metric.peers')}
		icon={Users}
		value={bitcoin?.peers ? formatNumber(bitcoin.peers.total) : null}
		detail={peersDetail}
		tone={peersTone}
		pendingText={waiting}
	/>
	<MetricCard
		label={t('overview.metric.mempool')}
		icon={Layers}
		value={bitcoin?.mempool
			? tf('overview.mempool.transactions', { count: formatNumber(bitcoin.mempool.transactions) })
			: null}
		detail={bitcoin?.mempool
			? tf('overview.mempool.detail', {
					size: formatBytes(bitcoin.mempool.bytes),
					fee: formatFee(bitcoin.mempool.min_fee)
				})
			: undefined}
		pendingText={waiting}
	/>
	<MetricCard
		label={t('overview.metric.fees')}
		icon={Gauge}
		value={feesValue}
		detail={feesDetail}
		pendingText={waiting}
	/>
	<MetricCard
		label={t('overview.metric.electrs')}
		icon={DatabaseZap}
		value={electrsValue}
		detail={electrsDetail}
		tone={electrsTone}
		pendingText={waiting}
	/>
	<MetricCard
		label={t('overview.metric.disk')}
		icon={HardDrive}
		value={system?.disk
			? tf('overview.disk.free', { free: formatBytes(system.disk.available) })
			: system
				? '—'
				: null}
		detail={diskDetail}
		tone={diskTone}
		pendingText={waiting}
	/>
	<MetricCard
		label={t('overview.metric.system')}
		icon={Cpu}
		value={system
			? tf('overview.system.cpu', { cpu: formatPercent(system.cpu_percent / 100, 0) })
			: null}
		detail={systemDetail}
		pendingText={waiting}
	/>
</div>

{#if electrs?.address}
	<h2 class="title3 section-title">{t('wallet.section')}</h2>
	<WalletCard address={electrs.address} />
{/if}

<div class="section-head">
	<h2 class="title3">{t('chart.title')}</h2>
	<SegmentedControl options={ranges} bind:value={range} label={t('chart.range')} />
</div>
<div class="charts">
	<Chart
		title={t('overview.metric.peers')}
		{history}
		series={[
			{ key: 'peers_out', label: t('chart.peersOut'), color: 'accent' },
			{ key: 'peers_in', label: t('chart.peersIn'), color: 'info' }
		]}
		format={count}
	/>
	<Chart
		title={t('overview.metric.mempool')}
		{history}
		series={[{ key: 'mempool_txs', label: t('chart.transactions'), color: 'accent' }]}
		format={count}
	/>
	<Chart
		title={t('overview.metric.fees')}
		{history}
		series={[
			{ key: 'fee_fast', label: t('chart.feeFast'), color: 'accent' },
			{ key: 'fee_medium', label: t('chart.feeMedium'), color: 'info' },
			{ key: 'fee_slow', label: t('chart.feeSlow'), color: 'success' }
		]}
		format={formatFee}
	/>
	<Chart
		title={t('chart.cpu')}
		{history}
		series={[{ key: 'cpu', label: t('chart.cpu'), color: 'accent' }]}
		format={(v) => formatPercent(v / 100, 0)}
	/>
	<Chart
		title={t('chart.disk')}
		{history}
		series={[{ key: 'disk_used', label: t('chart.diskUsed'), color: 'info' }]}
		format={formatBytes}
	/>
</div>

<style>
	.network {
		display: inline-block;
		padding: 2px var(--space-1);
		border-radius: 999px;
		background: var(--color-accent-tint);
		color: var(--color-accent);
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.04em;
	}

	.meta {
		display: inline-flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-1);
	}

	.live {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		color: var(--color-label-secondary);
	}

	.live .dot {
		width: 8px;
		height: 8px;
		border-radius: 50%;
		background: var(--color-success);
	}

	.live.off .dot {
		background: var(--color-warning);
		animation: pulse 1.2s ease-in-out infinite;
	}

	@keyframes pulse {
		50% {
			opacity: 0.3;
		}
	}

	@media (prefers-reduced-motion: reduce) {
		.live.off .dot {
			animation: none;
		}
	}

	:global(.attention) {
		margin-bottom: var(--space-2);
	}

	.attention-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		margin-bottom: var(--space-1);
	}

	.attention-head h2 {
		margin: 0;
	}

	.all {
		display: inline-flex;
		align-items: center;
		color: var(--color-accent);
		font-weight: 600;
		text-decoration: none;
	}

	:global(.attention) ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: var(--space-1-5);
	}

	:global(.attention) li {
		display: flex;
		gap: var(--space-1-5);
		align-items: flex-start;
	}

	:global(.attention) li p {
		margin: 0;
	}

	:global(.attention) .strong {
		font-weight: 600;
	}

	:global(.attention) li .dot {
		flex-shrink: 0;
		width: 10px;
		height: 10px;
		margin-top: 6px;
		border-radius: 50%;
		background: var(--color-label-tertiary);
	}

	:global(.attention) li.warning .dot {
		background: var(--color-warning);
	}

	:global(.attention) li.critical .dot {
		background: var(--color-danger);
	}

	.synced {
		display: grid;
		place-items: center;
		flex-shrink: 0;
		width: 56px;
		height: 56px;
		border-radius: 50%;
		background: color-mix(in srgb, var(--color-success-fill) 18%, transparent);
		color: var(--color-success);
	}

	.hero-body.compact {
		flex-direction: row;
		align-items: center;
		text-align: left;
		gap: var(--space-2);
	}

	.hero-body.compact .title2 {
		font: var(--text-title3);
		font-weight: 600;
	}

	.hero-body {
		display: flex;
		flex-direction: column;
		align-items: center;
		text-align: center;
		gap: var(--space-3);
	}

	.hero-text {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		max-width: 56ch;
	}

	@media (min-width: 640px) {
		.hero-body {
			flex-direction: row;
			text-align: left;
			gap: var(--space-4);
		}
	}

	.links {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1);
	}

	.button-link.tinted {
		background: var(--color-accent-tint);
		color: var(--color-accent);
	}

	.button-link {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
		padding: 0 var(--space-2);
		border-radius: var(--radius-medium, 10px);
		background: var(--color-accent-fill);
		color: var(--color-on-accent);
		font-weight: 600;
		text-decoration: none;
	}

	.mono {
		font-family: var(--font-mono);
		word-break: break-word;
	}

	details summary {
		cursor: pointer;
		color: var(--color-accent);
	}

	:global(.notice) {
		margin-top: var(--space-2);
	}

	.notice-body {
		display: flex;
		gap: var(--space-2);
		align-items: flex-start;
		color: var(--color-warning);
	}

	.notice-body ul {
		margin: 0;
		padding: 0;
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		color: var(--color-label);
	}

	.section-title {
		margin: var(--space-4) 0 var(--space-2);
	}

	.section-head {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		align-items: center;
		justify-content: space-between;
		margin: var(--space-4) 0 var(--space-2);
	}

	.grid {
		display: grid;
		gap: var(--space-2);
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 240px), 1fr));
	}

	/* Phones: two columns of compact cards, like iOS widgets. */
	@media (max-width: 639px) {
		.grid {
			grid-template-columns: repeat(2, minmax(0, 1fr));
			gap: var(--space-1-5);
		}

		.grid :global(.title1) {
			font: var(--text-title2);
			overflow-wrap: anywhere;
		}
	}

	.charts {
		display: grid;
		gap: var(--space-2);
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 380px), 1fr));
	}
</style>
