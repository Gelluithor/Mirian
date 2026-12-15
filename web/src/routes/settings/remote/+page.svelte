<script lang="ts">
	import { resolve } from '$app/paths';
	import Globe from '@lucide/svelte/icons/globe';
	import Network from '@lucide/svelte/icons/network';
	import ShieldAlert from '@lucide/svelte/icons/shield-alert';
	import VenetianMask from '@lucide/svelte/icons/venetian-mask';
	import { onMount } from 'svelte';
	import { api, ApiError, errorMessage, type RemoteView, type RemoteWay } from '#lib/api.js';
	import { auth } from '#lib/auth.svelte.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import QrCode from '#lib/components/QrCode.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import Sheet from '#lib/components/Sheet.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import type { MessageKey } from '#lib/i18n/messages.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	type Section = RemoteWay | 'all';
	type Busy = Section | 'tor-panel' | 'tor-electrs';
	interface Pending {
		way: RemoteWay;
		key: Busy;
		risk: MessageKey;
		run: () => Promise<RemoteView>;
	}

	let view = $state<RemoteView | null>(null);
	let loadError = $state<string | null>(null);
	let busy = $state<Busy | null>(null);
	let errors = $state<Partial<Record<Section, string>>>({});
	let domain = $state('');
	let copied = $state<string | null>(null);
	/** A way in waiting for the user to accept its risks. */
	let pending = $state<Pending | null>(null);
	let confirmOpen = $state(false);
	const reauth = new Reauth();

	function show(next: RemoteView) {
		view = next;
		domain = next.proxy.domain;
		auth.remoteAccess = next.active;
	}

	async function load() {
		try {
			show(await api.remote());
			loadError = null;
		} catch (err) {
			loadError = errorMessage(err);
		}
	}

	onMount(() => void load());

	function explain(err: unknown): string {
		const text = errorMessage(err);
		// The helper's own words say what exactly failed on the server.
		return err instanceof ApiError && err.code === 'remote_failed' && err.message
			? `${text} (${err.message})`
			: text;
	}

	async function act(section: Section, key: Busy, action: () => Promise<RemoteView>) {
		busy = key;
		errors = { ...errors, [section]: undefined };
		await reauth.run(
			async () => show(await action()),
			(err) => (errors = { ...errors, [section]: explain(err) })
		);
		busy = null;
	}

	/** Switching a way in on first explains its risks, then asks for the password. */
	function ask(next: Pending) {
		pending = next;
		confirmOpen = true;
	}

	function accept() {
		confirmOpen = false;
		if (!pending) return;
		const { way, key, run } = pending;
		pending = null;
		void act(way, key, run);
	}

	function setTor(panel: boolean, electrs: boolean, key: 'tor-panel' | 'tor-electrs') {
		const run = () => api.remoteTor(panel, electrs);
		const turningOn = (panel && !view?.tor?.panel) || (electrs && !view?.tor?.electrs);
		if (turningOn) ask({ way: 'tor', key, risk: 'remote.tor.risk', run });
		else void act('tor', key, run);
	}

	async function saveDomain(event: SubmitEvent) {
		event.preventDefault();
		if (!view) return;
		const enabled = view.proxy.enabled;
		await act('proxy', 'proxy', () => api.remoteProxy(enabled, domain));
	}

	async function copy(text: string) {
		await navigator.clipboard.writeText(text);
		copied = text;
		setTimeout(() => (copied = null), 2000);
	}

	/** Splits text with `code` in backticks. */
	const parts = (text: string) => text.split('`').map((part, i) => ({ part, code: i % 2 === 1 }));

	const anyOn = $derived((view?.active.length ?? 0) > 0);
	const torOn = $derived(Boolean(view?.tor?.panel || view?.tor?.electrs));
</script>

{#snippet rich(key: MessageKey)}
	{#each parts(t(key)) as { part, code }, i (i)}
		{#if code}<code>{part}</code>{:else}{part}{/if}
	{/each}
{/snippet}

{#snippet status(on: boolean)}
	<span class="pill" class:on>{on ? t('remote.status.on') : t('remote.status.off')}</span>
{/snippet}

{#snippet address(label: string, value: string, hint: MessageKey)}
	<div class="address">
		<QrCode text={value} label={t('remote.qr')} size={132} />
		<div class="address-text">
			<span class="footnote secondary">{label}</span>
			<code class="mono">{value}</code>
			<p class="footnote secondary">{t(hint)}</p>
			<div>
				<Button variant="plain" onclick={() => copy(value)}>
					{copied === value ? t('common.copied') : t('remote.copy')}
				</Button>
			</div>
		</div>
	</div>
{/snippet}

<svelte:head><title>{t('remote.title')} · Mirian</title></svelte:head>

<PageHeader title={t('remote.title')}>
	{#snippet subtitle()}{t('remote.subtitle')}{/snippet}
</PageHeader>

<div class="stack">
	<Card>
		<div class="intro">
			<span class="badge warn" aria-hidden="true"><ShieldAlert size={22} /></span>
			<p class="callout">{t('remote.intro')}</p>
		</div>
		{#if anyOn}
			<div class="actions top">
				{#if errors.all}<p class="footnote error" role="alert">{errors.all}</p>{/if}
				<Button
					variant="destructive"
					loading={busy === 'all'}
					onclick={() => act('all', 'all', api.remoteOff)}
				>
					{t('remote.allOff')}
				</Button>
			</div>
		{/if}
	</Card>

	{#if loadError}
		<Card><p class="callout error" role="alert">{loadError}</p></Card>
	{:else if view === null}
		<Card><Skeleton lines={4} /></Card>
		<Card><Skeleton lines={4} /></Card>
	{:else}
		{@const tailscale = view.tailscale}
		{@const tor = view.tor}
		<Card>
			<div class="content" data-testid="remote-tailscale">
				<header class="head">
					<span class="badge" class:on={tailscale?.serving} aria-hidden="true">
						<Network size={22} />
					</span>
					<h2 class="headline">
						{t('remote.way.tailscale')}
						<span class="tag recommended">{t('remote.recommended')}</span>
					</h2>
					{@render status(tailscale?.serving ?? false)}
				</header>
				<p class="callout secondary">{t('remote.tailscale.about')}</p>
				{#if !tailscale}
					<p class="footnote secondary note">{t('remote.noHelper')}</p>
				{:else if !tailscale.installed}
					<p class="footnote secondary note">{@render rich('remote.tailscale.notInstalled')}</p>
				{:else if !tailscale.running}
					<p class="footnote warning note">{@render rich('remote.tailscale.offline')}</p>
				{:else if tailscale.serving && tailscale.name}
					{@render address(
						t('remote.tailscale.address'),
						`https://${tailscale.name}`,
						'remote.tailscale.risk'
					)}
				{/if}
				{#if errors.tailscale}<p class="footnote error" role="alert">{errors.tailscale}</p>{/if}
				{#if tailscale?.running}
					<div class="actions">
						{#if tailscale.serving}
							<Button
								variant="destructive-tinted"
								loading={busy === 'tailscale'}
								onclick={() => act('tailscale', 'tailscale', () => api.remoteTailscale(false))}
							>
								{t('remote.disable')}
							</Button>
						{:else}
							<Button
								loading={busy === 'tailscale'}
								onclick={() =>
									ask({
										way: 'tailscale',
										key: 'tailscale',
										risk: 'remote.tailscale.risk',
										run: () => api.remoteTailscale(true)
									})}
							>
								{t('remote.enable')}
							</Button>
						{/if}
					</div>
				{/if}
			</div>
		</Card>

		<Card>
			<div class="content" data-testid="remote-tor">
				<header class="head">
					<span class="badge" class:on={torOn} aria-hidden="true">
						<VenetianMask size={22} />
					</span>
					<h2 class="headline">{t('remote.way.tor')}</h2>
					{@render status(torOn)}
				</header>
				<p class="callout secondary">{t('remote.tor.about')}</p>
				{#if !tor}
					<p class="footnote secondary note">{t('remote.noHelper')}</p>
				{:else if !tor.installed}
					<p class="footnote secondary note">{@render rich('remote.tor.notInstalled')}</p>
				{:else}
					<div class="service">
						<div class="service-row">
							<span class="body">{t('remote.tor.panel')}</span>
							<Button
								variant={tor.panel ? 'destructive-tinted' : 'tinted'}
								loading={busy === 'tor-panel'}
								onclick={() => setTor(!tor.panel, tor.electrs, 'tor-panel')}
							>
								{tor.panel ? t('remote.disable') : t('remote.enable')}
							</Button>
						</div>
						{#if tor.panel && tor.panel_onion}
							{@render address(
								t('remote.tor.panel'),
								`https://${tor.panel_onion}`,
								'remote.tor.panelHint'
							)}
						{/if}
					</div>
					<div class="service">
						<div class="service-row">
							<span class="body">{t('remote.tor.electrs')}</span>
							<Button
								variant={tor.electrs ? 'destructive-tinted' : 'tinted'}
								loading={busy === 'tor-electrs'}
								onclick={() => setTor(tor.panel, !tor.electrs, 'tor-electrs')}
							>
								{tor.electrs ? t('remote.disable') : t('remote.enable')}
							</Button>
						</div>
						{#if tor.electrs && tor.electrs_onion}
							{@render address(
								t('remote.tor.electrs'),
								`${tor.electrs_onion}:50001`,
								'remote.tor.electrsHint'
							)}
						{/if}
					</div>
					{#if busy === 'tor-panel' || busy === 'tor-electrs'}
						<p class="footnote secondary">{t('remote.tor.waiting')}</p>
					{/if}
				{/if}
				{#if errors.tor}<p class="footnote error" role="alert">{errors.tor}</p>{/if}
			</div>
		</Card>

		<Card>
			<div class="content" data-testid="remote-proxy">
				<header class="head">
					<span class="badge" class:warn={view.proxy.enabled} aria-hidden="true">
						<Globe size={22} />
					</span>
					<h2 class="headline">
						{t('remote.proxy.title')}
						<span class="tag advanced">{t('remote.advanced')}</span>
					</h2>
					{@render status(view.proxy.enabled)}
				</header>
				<p class="callout secondary">{t('remote.proxy.about')}</p>
				{#if !view.totp}
					<p class="footnote warning">
						{t('remote.proxy.needsTotp')}
						<a href={resolve('/settings/two-factor')}>{t('remote.proxy.setUpTotp')}</a>
					</p>
				{/if}
				<form class="content" onsubmit={saveDomain}>
					<TextField
						label={t('remote.proxy.domain')}
						bind:value={domain}
						hint={t('remote.proxy.domainHint')}
						placeholder="node.example.org"
						autocapitalize="none"
						spellcheck={false}
						inputmode="url"
					/>
					{#if domain.trim() !== view.proxy.domain && !view.proxy.enabled}
						<div class="actions">
							<Button type="submit" variant="tinted" loading={busy === 'proxy'}>
								{t('remote.proxy.save')}
							</Button>
						</div>
					{/if}
				</form>
				{#if view.proxy.caddyfile}
					{@const caddyfile = view.proxy.caddyfile}
					<div class="snippet">
						<div class="snippet-head">
							<span class="footnote secondary">{t('remote.proxy.caddy')}</span>
							<Button variant="plain" onclick={() => copy(caddyfile)}>
								{copied === caddyfile ? t('common.copied') : t('remote.copy')}
							</Button>
						</div>
						<pre class="mono">{caddyfile}</pre>
						<p class="footnote secondary">{t('remote.proxy.caddyHint')}</p>
					</div>
				{/if}
				{#if view.proxy.enabled}
					<p class="footnote warning">{t('remote.proxy.strict')}</p>
				{/if}
				{#if errors.proxy}<p class="footnote error" role="alert">{errors.proxy}</p>{/if}
				<div class="actions">
					{#if view.proxy.enabled}
						<Button
							variant="destructive-tinted"
							loading={busy === 'proxy'}
							onclick={() =>
								act('proxy', 'proxy', () => api.remoteProxy(false, view?.proxy.domain ?? ''))}
						>
							{t('remote.disable')}
						</Button>
					{:else}
						<Button
							loading={busy === 'proxy'}
							disabled={!view.totp || !domain.trim()}
							onclick={() =>
								ask({
									way: 'proxy',
									key: 'proxy',
									risk: 'remote.proxy.risk',
									run: () => api.remoteProxy(true, domain)
								})}
						>
							{t('remote.enable')}
						</Button>
					{/if}
				</div>
			</div>
		</Card>
	{/if}
</div>

<Sheet
	bind:open={confirmOpen}
	title={pending ? tf('remote.confirm.title', { way: t(`remote.way.${pending.way}`) }) : ''}
>
	{#if pending}
		<div class="content">
			<p class="callout">{t(pending.risk)}</p>
			<p class="footnote secondary">{t('remote.confirm.body')}</p>
		</div>
	{/if}
	{#snippet actions()}
		<Button variant="plain" onclick={() => (confirmOpen = false)}>{t('common.cancel')}</Button>
		<Button onclick={accept}>{t('remote.enable')}</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.stack {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-width: 720px;
	}

	.content {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		text-align: start;
	}

	.content p,
	.intro p {
		margin: 0;
	}

	.intro {
		display: flex;
		gap: var(--space-2);
		align-items: flex-start;
	}

	.head {
		display: flex;
		gap: var(--space-1-5);
		align-items: center;
	}

	.head h2 {
		flex: 1;
		min-width: 0;
		margin: 0;
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1);
		align-items: center;
	}

	.badge {
		display: grid;
		place-items: center;
		flex-shrink: 0;
		width: 40px;
		height: 40px;
		border-radius: 50%;
		background: var(--color-fill-secondary);
		color: var(--color-label-tertiary);
	}

	.badge.on {
		background: color-mix(in srgb, var(--color-success-fill) 18%, transparent);
		color: var(--color-success);
	}

	.badge.warn {
		background: color-mix(in srgb, var(--color-warning) 16%, transparent);
		color: var(--color-warning);
	}

	.tag {
		font: var(--text-caption1);
		font-weight: 600;
		padding: 2px 8px;
		border-radius: 999px;
	}

	.recommended {
		background: color-mix(in srgb, var(--color-success-fill) 18%, transparent);
		color: var(--color-success);
	}

	.advanced {
		background: color-mix(in srgb, var(--color-warning) 16%, transparent);
		color: var(--color-warning);
	}

	.pill {
		font: var(--text-footnote);
		color: var(--color-label-secondary);
		white-space: nowrap;
	}

	.pill.on {
		color: var(--color-success);
		font-weight: 600;
	}

	.note code,
	.mono {
		font-family: var(--font-mono);
		overflow-wrap: anywhere;
	}

	.address {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		align-items: center;
		padding: var(--space-2);
		border-radius: var(--radius-md);
		background: var(--color-fill-secondary);
	}

	.address-text {
		display: flex;
		flex-direction: column;
		gap: var(--space-0-5);
		flex: 1 1 220px;
		min-width: 0;
	}

	.address-text code {
		font-size: 0.95rem;
		user-select: all;
	}

	.service {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		padding-top: var(--space-1);
		border-top: 0.5px solid var(--color-separator);
	}

	.service-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}

	.snippet {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.snippet-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}

	pre {
		margin: 0;
		padding: var(--space-2);
		border-radius: var(--radius-md);
		background: var(--color-fill-secondary);
		font-size: 0.85rem;
		overflow-x: auto;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		align-items: center;
		gap: var(--space-1);
	}

	.actions.top {
		margin-top: var(--space-2);
	}

	.error {
		color: var(--color-danger);
	}

	.warning {
		color: var(--color-warning);
	}
</style>
