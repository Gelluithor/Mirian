<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import FileCog from '@lucide/svelte/icons/file-cog';
	import Play from '@lucide/svelte/icons/play';
	import RotateCw from '@lucide/svelte/icons/rotate-cw';
	import ScrollText from '@lucide/svelte/icons/scroll-text';
	import Square from '@lucide/svelte/icons/square';
	import {
		api,
		errorMessage,
		type ServiceAction,
		type ServiceName,
		type ServiceStatus
	} from '#lib/api.js';
	import { formatDuration } from '#lib/format.js';
	import { t, tDynamic, tf } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';
	import Button from './Button.svelte';
	import Card from './Card.svelte';
	import ReauthSheet from './ReauthSheet.svelte';
	import Sheet from './Sheet.svelte';
	import Skeleton from './Skeleton.svelte';

	/** Status and start / stop / restart of one systemd service. */
	let { service }: { service: ServiceName } = $props();

	let status = $state<ServiceStatus | null>(null);
	let error = $state<string | null>(null);
	let pending = $state<ServiceAction | null>(null);
	let confirming = $state<ServiceAction | null>(null);
	let sheetOpen = $state(false);
	const reauth = new Reauth();

	const name = $derived(service === 'bitcoind' ? 'Bitcoin Core' : 'electrs');
	const running = $derived(status?.state === 'active' || status?.state === 'activating');
	const controllable = $derived(
		status !== null && status.state !== 'missing' && status.state !== 'unknown'
	);
	const configHref = $derived(service === 'bitcoind' ? '/bitcoin/config' : '/electrs/config');

	async function load() {
		try {
			const all = await api.services();
			status = all.find((s) => s.service === service) ?? null;
		} catch (err) {
			error = errorMessage(err);
		}
	}

	onMount(() => {
		void load();
		const timer = setInterval(() => {
			if (pending === null) void load();
		}, 5_000);
		return () => clearInterval(timer);
	});

	function ask(action: ServiceAction) {
		confirming = action;
		sheetOpen = true;
	}

	async function perform() {
		const action = confirming;
		if (!action) return;
		sheetOpen = false;
		pending = action;
		error = null;
		await reauth.run(
			async () => {
				status = await api.serviceAction(service, action);
			},
			(err) => (error = errorMessage(err))
		);
		pending = null;
	}
</script>

<Card>
	<div class="service">
		{#if status === null && error === null}
			<Skeleton lines={2} />
		{:else}
			<div class="state">
				<span
					class="dot"
					class:ok={running}
					class:bad={status?.state === 'failed'}
					aria-hidden="true"
				></span>
				<div class="text">
					<span class="headline">
						{tDynamic(`service.state.${status?.state ?? 'unknown'}`, status?.state ?? '')}
					</span>
					<span class="footnote secondary">
						{status?.unit ?? ''}
						{#if running && status?.since}
							· {tf('service.since', {
								duration: formatDuration(Math.max(0, Date.now() / 1000 - status.since))
							})}
						{/if}
						{#if status?.unit_file_state === 'enabled'}
							· {t('service.enabled')}
						{/if}
					</span>
				</div>
			</div>
			{#if status && !controllable}
				<p class="footnote secondary">
					{tDynamic(`service.state.${status.state}.hint`, '')}
				</p>
			{/if}
			{#if error}<p class="footnote error" role="alert">{error}</p>{/if}
			<div class="buttons">
				{#if controllable}
					{#if running}
						<Button variant="tinted" loading={pending === 'restart'} onclick={() => ask('restart')}>
							<RotateCw size={16} aria-hidden="true" />
							{t('service.restart')}
						</Button>
						<Button
							variant="destructive-tinted"
							loading={pending === 'stop'}
							onclick={() => ask('stop')}
						>
							<Square size={16} aria-hidden="true" />
							{t('service.stop')}
						</Button>
					{:else}
						<Button loading={pending === 'start'} onclick={() => ask('start')}>
							<Play size={16} aria-hidden="true" />
							{t('service.start')}
						</Button>
					{/if}
				{/if}
				<a class="link callout" href={resolve(configHref)}>
					<FileCog size={16} aria-hidden="true" />
					{t('service.editConfig')}
				</a>
				<a class="link callout" href={resolve('/logs')}>
					<ScrollText size={16} aria-hidden="true" />
					{t('service.showLogs')}
				</a>
			</div>
		{/if}
	</div>
</Card>

<Sheet
	bind:open={sheetOpen}
	title={confirming ? tf(`service.confirm.${confirming}`, { name }) : ''}
>
	{#if confirming}
		<p>{t(`service.impact.${service}.${confirming}`)}</p>
	{/if}
	{#snippet actions()}
		<Button variant="plain" onclick={() => (sheetOpen = false)}>{t('common.cancel')}</Button>
		<Button variant={confirming === 'stop' ? 'destructive' : 'filled'} onclick={perform}>
			{confirming ? t(`service.${confirming}`) : ''}
		</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.service {
		display: flex;
		flex-direction: column;
		gap: var(--space-1-5);
	}

	.state {
		display: flex;
		align-items: center;
		gap: var(--space-1-5);
	}

	.text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
	}

	.dot {
		flex: none;
		width: 10px;
		height: 10px;
		border-radius: 50%;
		background: var(--color-label-tertiary);
	}

	.dot.ok {
		background: var(--color-success);
	}

	.dot.bad {
		background: var(--color-danger);
	}

	.buttons {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-1) var(--space-2);
	}

	.link {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		color: var(--color-accent);
		text-decoration: none;
		min-height: 44px;
	}

	.link:hover {
		text-decoration: underline;
	}

	.error {
		color: var(--color-danger);
	}
</style>
