<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import { api, errorMessage, type InstallJob } from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import StepList from '#lib/components/StepList.svelte';
	import SyncRing from '#lib/components/SyncRing.svelte';
	import { formatDuration } from '#lib/format.js';
	import { formatNumber, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';
	import { live } from '#lib/live.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	let { job, onback }: { job: InstallJob; onback: () => void } = $props();

	onMount(() => live.use());

	const bitcoinStarted = $derived(
		job.steps.some((s) => s.id === 'start_bitcoin' && s.state === 'done')
	);
	const bitcoin = $derived(live.snapshot?.bitcoin ?? null);
	const syncing = $derived(bitcoin?.state === 'ok' && bitcoin.initial_block_download === true);
	const synced = $derived(bitcoin?.state === 'ok' && bitcoin.initial_block_download === false);
	const title = $derived(
		job.state === 'failed'
			? t('install.progress.failed')
			: job.state === 'done'
				? t('install.progress.done')
				: t('install.progress.running')
	);

	const errorText = $derived(
		job.error
			? tDynamic(`install.error.${job.error.code}`, job.error.message || job.error.code)
			: null
	);
	const failedBeforeStart = $derived(job.state === 'failed' && !bitcoinStarted);

	const reauth = new Reauth();
	let lowering = $state(false);
	let lowered = $state<number | null>(null);
	let lowerError = $state<string | null>(null);

	async function lowerDbcache() {
		lowering = true;
		lowerError = null;
		await reauth.run(
			async () => {
				lowered = (await api.lowerDbcache()).dbcache_mib;
			},
			(err) => {
				lowerError = errorMessage(err);
			}
		);
		lowering = false;
	}
</script>

<Card>
	<div class="head">
		<h2 class="title3">{title}</h2>
		{#if job.bitcoin_version}
			<p class="footnote secondary">Bitcoin Core {job.bitcoin_version}</p>
		{/if}
	</div>
	<StepList {job} />
	{#if job.state === 'failed' && errorText}
		<div class="failure" role="alert">
			<p class="callout">{errorText}</p>
			{#if failedBeforeStart}
				<p class="footnote secondary">{t('install.progress.nothingInstalled')}</p>
			{/if}
			{#if job.error && job.error.message && job.error.message !== errorText}
				<details>
					<summary class="footnote">{t('common.details')}</summary>
					<p class="footnote secondary mono">{job.error.message}</p>
				</details>
			{/if}
			<div class="actions">
				<Button variant="tinted" onclick={onback}>{t('install.progress.retry')}</Button>
			</div>
		</div>
	{/if}
</Card>

{#if bitcoinStarted}
	<Card>
		<div class="sync">
			<SyncRing
				progress={synced ? 1 : syncing ? (bitcoin?.progress ?? 0) : null}
				label={t('install.sync.title')}
			/>
			<div class="sync-text">
				<p class="footnote secondary">{t('install.sync.title')}</p>
				{#if synced}
					<h2 class="title3">{t('install.sync.done')}</h2>
				{:else if syncing && bitcoin}
					<h2 class="title3">
						{bitcoin.eta_seconds == null
							? t('overview.sync.syncing')
							: tf('overview.sync.remaining', { time: formatDuration(bitcoin.eta_seconds) })}
					</h2>
					<p class="callout secondary">
						{tf('overview.sync.blocks', {
							blocks: formatNumber(bitcoin.blocks ?? 0),
							headers: formatNumber(bitcoin.headers ?? 0)
						})}
					</p>
				{:else}
					<h2 class="title3">{t('install.sync.starting')}</h2>
				{/if}
				{#if !synced}
					<p class="footnote secondary">{t('install.sync.explain')}</p>
				{:else if job.plan?.electrs}
					<p class="footnote secondary">{t('install.sync.indexing')}</p>
				{/if}
			</div>
		</div>
		{#if synced}
			<div class="dbcache">
				{#if lowered !== null}
					<p class="callout">{tf('install.sync.dbcacheDone', { size: lowered })}</p>
				{:else}
					<p class="callout secondary">{t('install.sync.dbcache')}</p>
					{#if lowerError}<p class="footnote error" role="alert">{lowerError}</p>{/if}
				{/if}
			</div>
		{/if}
		<div class="actions">
			{#if synced && lowered === null}
				<Button variant="tinted" loading={lowering} onclick={() => void lowerDbcache()}>
					{t('install.sync.dbcacheButton')}
				</Button>
			{/if}
			<a class="button-link" href={resolve('/')}>{t('install.sync.overview')}</a>
		</div>
	</Card>
{/if}

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.head {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: var(--space-2);
		margin-bottom: var(--space-2);
	}

	.failure {
		margin-top: var(--space-3);
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		color: var(--color-danger);
	}

	.failure .footnote {
		color: var(--color-label-secondary);
	}

	.mono {
		font-family: var(--font-mono);
		overflow-wrap: anywhere;
	}

	.sync {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-3);
		align-items: center;
	}

	.sync-text {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		flex: 1 1 260px;
	}

	.dbcache {
		margin-top: var(--space-3);
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		gap: var(--space-1);
		margin-top: var(--space-2);
	}

	.button-link {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
		padding: 0 var(--space-2);
		border-radius: var(--radius-md);
		background: var(--color-accent-fill);
		color: var(--color-on-accent);
		font-weight: 600;
		text-decoration: none;
	}

	.error {
		color: var(--color-danger);
	}
</style>
