<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorMessage, type MirianUpdate } from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import CommandBlock from '#lib/components/CommandBlock.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import { formatAgo, formatBytes } from '#lib/format.js';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	/**
	 * The panel's own version and its update: download, signature check and
	 * installation run on the server; then the panel restarts and this card waits
	 * for it to answer in the new version and reloads the page.
	 */

	const UPDATED_KEY = 'mirian.updatedTo';
	const RELEASES = 'https://github.com/Gelluithor/Mirian/releases';

	let info = $state<MirianUpdate | null>(null);
	let loadError = $state<string | null>(null);
	let checking = $state(false);
	let starting = $state(false);
	let actionError = $state<string | null>(null);
	/** The version the panel is restarting into, while the browser waits. */
	let awaiting = $state<string | null>(null);
	let slow = $state(false);
	/** The old version, when the panel keeps answering in it instead of restarting. */
	let stale = $state<string | null>(null);
	let updatedTo = $state<string | null>(null);
	const reauth = new Reauth();

	async function load(refresh = false) {
		try {
			info = await api.mirianUpdate(refresh);
			loadError = null;
			if (info.job.state === 'restarting' && info.job.version) awaiting = info.job.version;
		} catch (err) {
			// While the panel restarts, the waiting loop below takes over.
			if (info?.job.state === 'running' && info.job.version) {
				awaiting = info.job.version;
			} else if (!awaiting) {
				loadError = errorMessage(err);
			}
		}
	}

	onMount(() => {
		const done = sessionStorage.getItem(UPDATED_KEY);
		if (done) {
			sessionStorage.removeItem(UPDATED_KEY);
			updatedTo = done;
		}
		void load();
	});

	const job = $derived(info?.job ?? null);
	const running = $derived(job?.state === 'running' && !awaiting);

	// Follow a running update.
	$effect(() => {
		if (!running) return;
		const timer = setInterval(() => void load(), 1000);
		return () => clearInterval(timer);
	});

	// Wait for the restarted panel, then load the new version of the page.
	$effect(() => {
		const target = awaiting;
		if (!target) return;
		const started = Date.now();
		let oldSince: number | null = null;
		const poll = async () => {
			if (Date.now() - started > 3 * 60_000) slow = true;
			try {
				const health = await api.health();
				if (health.version === target) {
					sessionStorage.setItem(UPDATED_KEY, target);
					location.reload();
				} else {
					// The old panel still answers: after half a minute it is not
					// restarting on its own (helpers up to 0.3.0 could miss it).
					oldSince ??= Date.now();
					if (Date.now() - oldSince > 30_000) stale = health.version;
				}
			} catch {
				oldSince = null;
				// Still restarting.
			}
		};
		const timer = setInterval(() => void poll(), 2000);
		return () => clearInterval(timer);
	});

	async function check() {
		checking = true;
		await load(true);
		checking = false;
	}

	async function update() {
		const version = info?.latest;
		if (!version) return;
		starting = true;
		actionError = null;
		await reauth.run(
			async () => {
				const next = await api.startMirianUpdate(version);
				if (info) info = { ...info, job: next };
			},
			(err) => (actionError = errorMessage(err))
		);
		starting = false;
	}

	const stage = $derived.by(() => {
		if (!job?.stage) return '';
		const label = t(`mirianUpdate.stage.${job.stage}`);
		if (job.stage === 'download' && job.done > 0) return `${label} ${formatBytes(job.done)}`;
		if (job.total > 0) return `${label} ${Math.round((job.done / job.total) * 100)} %`;
		return label;
	});
</script>

<Card>
	<div class="head">
		<h2 class="title3">{t('mirianUpdate.title')}</h2>
		{#if info && !running && !awaiting}
			<Button variant="plain" loading={checking} onclick={check}>{t('updates.check')}</Button>
		{/if}
	</div>

	{#if loadError}
		<p class="callout error" role="alert">{loadError}</p>
	{:else if info === null}
		<Skeleton lines={2} />
	{:else}
		<dl class="facts">
			<div>
				<dt class="callout secondary">{t('updates.installed')}</dt>
				<dd class="callout numeric">{info.current}</dd>
			</div>
			<div>
				<dt class="callout secondary">{t('updates.latest')}</dt>
				<dd class="callout numeric">
					{info.latest ?? t('updates.unknown')}
					{#if info.checked_at}
						<span class="footnote secondary block">
							{tf('updates.checked', { when: formatAgo(info.checked_at) })}
						</span>
					{/if}
				</dd>
			</div>
		</dl>

		{#if updatedTo}
			<p class="callout success" role="status">{tf('mirianUpdate.done', { version: updatedTo })}</p>
		{/if}

		{#if awaiting}
			<p class="callout" role="status" aria-live="polite">
				{tf('mirianUpdate.restarting', { version: awaiting })}
			</p>
			{#if stale}
				<p class="callout" role="alert">
					{tf('mirianUpdate.stale', { version: awaiting, old: stale })}
				</p>
				<CommandBlock command="sudo systemctl restart mirian" />
			{:else if slow}
				<p class="footnote secondary">{t('mirianUpdate.slow')}</p>
			{/if}
		{:else if running}
			<p class="headline">{tf('updates.updating', { version: job?.version ?? '' })}</p>
			<p class="callout secondary" role="status" aria-live="polite">{stage}</p>
		{:else}
			{#if job?.state === 'failed'}
				<p class="callout error" role="alert">{t('updates.failed')} {job.error ?? ''}</p>
			{/if}
			{#if info.update_available && info.latest}
				<p class="callout">{tf('updates.available', { version: info.latest })}</p>
				{#if info.install}
					<p class="footnote secondary">{t('mirianUpdate.note')}</p>
				{:else}
					<p class="footnote secondary">{t('mirianUpdate.noHelper')}</p>
				{/if}
			{:else if info.latest && !updatedTo}
				<p class="callout secondary">{t('updates.upToDate')}</p>
			{/if}
			{#if actionError}<p class="callout error" role="alert">{actionError}</p>{/if}

			{#if info.update_available && info.latest}
				<div class="actions">
					<!-- External release notes, not a route of the panel. -->
					<!-- eslint-disable svelte/no-navigation-without-resolve -->
					<a
						class="link callout"
						href={`${RELEASES}/tag/v${info.latest}`}
						target="_blank"
						rel="noopener noreferrer"
					>
						{t('mirianUpdate.whatsNew')}
					</a>
					<!-- eslint-enable svelte/no-navigation-without-resolve -->
					{#if info.install}
						<Button loading={starting} onclick={update}>
							{tf('updates.button', { version: info.latest })}
						</Button>
					{/if}
				</div>
			{/if}
		{/if}
	{/if}
</Card>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		margin-bottom: var(--space-1);
		min-height: 44px;
	}

	.facts {
		margin: 0 0 var(--space-2);
		display: flex;
		flex-direction: column;
	}

	.facts div {
		display: flex;
		justify-content: space-between;
		gap: var(--space-2);
		padding: var(--space-1) 0;
	}

	.facts div + div {
		border-top: 0.5px solid var(--color-separator);
	}

	dd {
		margin: 0;
		text-align: end;
	}

	.block {
		display: block;
	}

	p {
		margin: 0 0 var(--space-1);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: flex-end;
		gap: var(--space-2);
		margin-top: var(--space-2);
	}

	.link {
		color: var(--color-accent);
		text-decoration: none;
		padding: var(--space-1) var(--space-2);
		min-height: 44px;
		display: inline-flex;
		align-items: center;
	}

	.link:hover {
		text-decoration: underline;
	}

	.error {
		color: var(--color-danger);
	}

	.success {
		color: var(--color-success);
	}
</style>
