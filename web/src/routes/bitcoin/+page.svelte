<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import Ellipsis from '@lucide/svelte/icons/ellipsis';
	import Unplug from '@lucide/svelte/icons/unplug';
	import Users from '@lucide/svelte/icons/users';
	import { api, errorMessage, type Ban, type Peer } from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import CommandBlock from '#lib/components/CommandBlock.svelte';
	import Card from '#lib/components/Card.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import ServiceCard from '#lib/components/ServiceCard.svelte';
	import UpdateCard from '#lib/components/UpdateCard.svelte';
	import Sheet from '#lib/components/Sheet.svelte';
	import EmptyState from '#lib/components/EmptyState.svelte';
	import ListRow from '#lib/components/ListRow.svelte';
	import ListSection from '#lib/components/ListSection.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import {
		bitcoinVersion,
		formatAgo,
		formatRelative,
		formatBytes,
		formatDuration,
		formatFee,
		formatPercent,
		networkLabel
	} from '#lib/format.js';
	import { formatNumber, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';
	import { live } from '#lib/live.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	onMount(() => live.use());

	const snapshot = $derived(live.snapshot);
	const b = $derived(snapshot?.bitcoin ?? null);
	const ok = $derived(b?.state === 'ok' ? b : null);

	let peers = $state<Peer[] | null>(null);
	let peersError = $state<string | null>(null);

	let bans = $state<Ban[]>([]);
	let selected = $state<Peer | null>(null);
	let peerSheet = $state(false);
	let peerBusy = $state<'disconnect' | 'ban' | null>(null);
	let peerError = $state<string | null>(null);
	const reauth = new Reauth();

	async function loadPeers() {
		try {
			peers = await api.peers();
			peersError = null;
			bans = await api.bans();
		} catch (err) {
			peersError = errorMessage(err);
		}
	}

	function choose(peer: Peer) {
		selected = peer;
		peerError = null;
		peerSheet = true;
	}

	async function peerAction(kind: 'disconnect' | 'ban') {
		const peer = selected;
		if (!peer) return;
		peerBusy = kind;
		peerError = null;
		await reauth.run(
			async () => {
				if (kind === 'disconnect') await api.disconnectPeer(peer.id);
				else await api.ban(peer.addr, 24);
				peerSheet = false;
				await loadPeers();
			},
			(err) => (peerError = errorMessage(err))
		);
		peerBusy = null;
	}

	async function unban(address: string) {
		try {
			await api.unban(address);
			await loadPeers();
		} catch (err) {
			peersError = errorMessage(err);
		}
	}

	onMount(() => {
		void loadPeers();
		const timer = setInterval(() => void loadPeers(), 10_000);
		return () => clearInterval(timer);
	});

	const yesNo = (v: boolean | null) => (v === null ? '—' : v ? t('common.yes') : t('common.no'));
	const num = (v: number | null) => (v === null ? '—' : formatNumber(v));
	const fee = (v: number | null) => (v === null ? '—' : formatFee(v));
</script>

<svelte:head><title>{t('nav.bitcoin')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.bitcoin')} />

<ServiceCard service="bitcoind" />
<div class="gap"></div>
<UpdateCard software="bitcoin" />
<div class="gap"></div>

{#if snapshot === null}
	<Card><Skeleton lines={4} /></Card>
{:else if !snapshot.configured || b === null}
	<Card>
		<EmptyState icon={Unplug} title={t('overview.sync.notConnected')}>
			<a href={resolve('/settings/node')}>{t('overview.sync.connect')}</a>
		</EmptyState>
	</Card>
{:else}
	{#if !ok}
		<Card>
			<div class="problem">
				<h2 class="headline">{tDynamic(`state.bitcoin.${b.state}`, b.state)}</h2>
				<p class="callout secondary">{tDynamic(`state.bitcoin.${b.state}.hint`, '')}</p>
				{#if b.access_fix}
					<CommandBlock command={b.access_fix} label={t('state.bitcoin.cookie_unreadable.fix')} />
				{/if}
				{#if b.message}<p class="footnote secondary mono">{b.message}</p>{/if}
			</div>
		</Card>
	{:else}
		<div class="sections">
			<ListSection header={t('bitcoin.chain')}>
				<ListRow label={t('bitcoin.network')} value={ok.chain ?? '—'} />
				<ListRow label={t('bitcoin.blocks')} value={num(ok.blocks)} />
				<ListRow label={t('bitcoin.headers')} value={num(ok.headers)} />
				<ListRow
					label={t('bitcoin.progress')}
					value={ok.progress === null ? '—' : formatPercent(ok.progress, 2)}
				/>
				<ListRow
					label={t('bitcoin.lastBlock')}
					value={ok.last_block_time === null ? '—' : formatAgo(ok.last_block_time)}
				/>
				<ListRow
					label={t('bitcoin.sizeOnDisk')}
					value={ok.size_on_disk === null ? '—' : formatBytes(ok.size_on_disk)}
				/>
				<ListRow label={t('bitcoin.pruned')} value={yesNo(ok.pruned)} />
			</ListSection>

			<ListSection header={t('bitcoin.node')}>
				<ListRow
					label={t('bitcoin.version')}
					value={ok.version ? bitcoinVersion(ok.version) : '—'}
				/>
				<ListRow label={t('bitcoin.userAgent')} value={ok.subversion ?? '—'} />
				<ListRow
					label={t('bitcoin.uptime')}
					value={ok.uptime_seconds === null ? '—' : formatDuration(ok.uptime_seconds)}
				/>
				<ListRow
					label={t('bitcoin.connections')}
					value={ok.peers
						? tf('overview.peers.detail', { out: ok.peers.outbound, in: ok.peers.inbound })
						: '—'}
				/>
			</ListSection>

			{#if ok.mempool}
				<ListSection header={t('overview.metric.mempool')} footer={t('bitcoin.feesFooter')}>
					<ListRow label={t('chart.transactions')} value={num(ok.mempool.transactions)} />
					<ListRow label={t('bitcoin.mempoolSize')} value={formatBytes(ok.mempool.bytes)} />
					<ListRow
						label={t('bitcoin.mempoolMemory')}
						value={tf('bitcoin.ofMax', {
							used: formatBytes(ok.mempool.usage),
							max: formatBytes(ok.mempool.max)
						})}
					/>
					<ListRow label={t('bitcoin.minFee')} value={formatFee(ok.mempool.min_fee)} />
					<ListRow label={t('chart.feeFast')} value={fee(ok.mempool.fee_fast)} />
					<ListRow label={t('chart.feeMedium')} value={fee(ok.mempool.fee_medium)} />
					<ListRow label={t('chart.feeSlow')} value={fee(ok.mempool.fee_slow)} />
				</ListSection>
			{/if}

			{#if ok.warnings.length > 0}
				<ListSection header={t('bitcoin.warnings')}>
					{#each ok.warnings as warning (warning)}
						<ListRow label={warning} />
					{/each}
				</ListSection>
			{/if}
		</div>
	{/if}

	<h2 class="title3 section-title">{t('bitcoin.peers')}</h2>
	{#if peersError}
		<Card><p class="callout secondary">{peersError}</p></Card>
	{:else if peers === null}
		<Card><Skeleton lines={3} /></Card>
	{:else if peers.length === 0}
		<Card>
			<EmptyState icon={Users} title={t('bitcoin.noPeers')}>{t('bitcoin.noPeersHint')}</EmptyState>
		</Card>
	{:else}
		<Card padded={false}>
			<ul class="peers">
				{#each peers as peer (peer.id)}
					<li class="peer">
						<div class="peer-main">
							<span class="body addr">{peer.addr}</span>
							<span class="footnote secondary">
								{networkLabel(peer.network)} ·
								{peer.inbound ? t('bitcoin.inbound') : t('bitcoin.outbound')} ·
								{peer.subver || '—'}
							</span>
						</div>
						<div class="peer-side footnote secondary numeric">
							<span>
								{peer.pingtime === null
									? '—'
									: `${formatNumber(peer.pingtime * 1000, { maximumFractionDigits: 0 })} ms`}
							</span>
							<span>{formatAgo(peer.conntime)}</span>
							<span>↓ {formatBytes(peer.bytesrecv)} ↑ {formatBytes(peer.bytessent)}</span>
						</div>
						<button
							type="button"
							class="more"
							aria-label={tf('peers.actionsFor', { addr: peer.addr })}
							onclick={() => choose(peer)}
						>
							<Ellipsis size={20} aria-hidden="true" />
						</button>
					</li>
				{/each}
			</ul>
		</Card>
	{/if}

	{#if bans.length > 0}
		<h2 class="title3 section-title">{t('peers.banned')}</h2>
		<Card padded={false}>
			<ul class="peers">
				{#each bans as ban (ban.address)}
					<li class="peer">
						<div class="peer-main">
							<span class="body addr">{ban.address}</span>
							{#if ban.banned_until}
								<span class="footnote secondary">
									{tf('peers.bannedUntil', { when: formatRelative(ban.banned_until) })}
								</span>
							{/if}
						</div>
						<Button variant="plain" onclick={() => unban(ban.address)}>{t('peers.unban')}</Button>
					</li>
				{/each}
			</ul>
		</Card>
	{/if}
{/if}

<Sheet bind:open={peerSheet} title={selected?.addr ?? ''}>
	<p>{t('peers.sheetBody')}</p>
	{#if peerError}<p class="footnote error" role="alert">{peerError}</p>{/if}
	{#snippet actions()}
		<Button variant="plain" onclick={() => (peerSheet = false)}>{t('common.cancel')}</Button>
		<Button
			variant="tinted"
			loading={peerBusy === 'disconnect'}
			onclick={() => peerAction('disconnect')}
		>
			{t('peers.disconnect')}
		</Button>
		<Button variant="destructive" loading={peerBusy === 'ban'} onclick={() => peerAction('ban')}>
			{t('peers.ban')}
		</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.sections {
		display: grid;
		gap: var(--space-3);
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 380px), 1fr));
		align-items: start;
	}

	.problem {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.mono,
	.addr {
		font-family: var(--font-mono);
		word-break: break-all;
	}

	.section-title {
		margin: var(--space-4) 0 var(--space-2);
	}

	.peers {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.peer {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
		gap: var(--space-1) var(--space-2);
		padding: var(--space-1-5) var(--space-2);
	}

	.peer + .peer {
		border-top: 0.5px solid var(--color-separator);
	}

	.peer-main {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
		flex: 1 1 240px;
	}

	.gap {
		height: var(--space-3);
	}

	.more {
		flex: none;
		align-self: center;
		width: 44px;
		height: 44px;
		display: grid;
		place-items: center;
		border: none;
		border-radius: 50%;
		background: none;
		color: var(--color-accent);
		cursor: pointer;
	}

	.more:hover {
		background: var(--color-fill-secondary);
	}

	.error {
		color: var(--color-danger);
	}

	.peer-side {
		display: flex;
		flex-direction: column;
		align-items: flex-end;
		gap: 2px;
	}
</style>
