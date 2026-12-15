<script lang="ts">
	import '#lib/styles/base.css';
	import Globe from '@lucide/svelte/icons/globe';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, errorMessage } from '#lib/api.js';
	import { activeAlerts } from '#lib/alerts.svelte.js';
	import { auth } from '#lib/auth.svelte.js';
	import AuthShell from '#lib/components/AuthShell.svelte';
	import Button from '#lib/components/Button.svelte';
	import Sidebar from '#lib/components/Sidebar.svelte';
	import TabBar from '#lib/components/TabBar.svelte';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	let loadError = $state<string | null>(null);

	async function load() {
		loadError = null;
		try {
			await auth.refresh();
		} catch (err) {
			loadError = errorMessage(err);
		}
	}

	onMount(load);

	// Remote access is always visible and can be switched off with one click.
	let turningOff = $state(false);
	let offError = $state<string | null>(null);
	const remoteWays = $derived(auth.remoteAccess.map((way) => t(`remote.way.${way}`)).join(', '));

	async function remoteOff() {
		turningOff = true;
		offError = null;
		try {
			auth.remoteAccess = (await api.remoteOff()).active;
		} catch (err) {
			offError = errorMessage(err);
			await auth.refresh().catch(() => undefined);
		} finally {
			turningOff = false;
		}
	}

	const path = $derived(page.url.pathname);
	const isPublic = $derived(path === '/login' || path === '/setup');

	// Route guard: setup first, then sign-in, then the app.
	$effect(() => {
		if (!auth.loaded) return;
		if (auth.setupRequired) {
			if (path !== '/setup') void goto(resolve('/setup'), { replaceState: true });
		} else if (!auth.user) {
			if (path !== '/login') void goto(resolve('/login'), { replaceState: true });
		} else if (isPublic) {
			void goto(resolve('/'), { replaceState: true });
		}
	});

	// Open alerts for the navigation badge and the overview, while signed in.
	const signedIn = $derived(auth.loaded && !auth.setupRequired && auth.user !== null);
	$effect(() => {
		if (signedIn) return activeAlerts.start();
	});

	const view = $derived.by(() => {
		if (!auth.loaded) return 'loading';
		if (auth.setupRequired) return path === '/setup' ? 'public' : 'loading';
		if (!auth.user) return path === '/login' ? 'public' : 'loading';
		return isPublic ? 'loading' : 'app';
	});
</script>

{#if loadError}
	<AuthShell>
		<div class="load-error">
			<p class="callout">{loadError}</p>
			<Button onclick={load}>{t('common.continue')}</Button>
		</div>
	</AuthShell>
{:else if view === 'app'}
	<div class="shell">
		<div class="sidebar-slot"><Sidebar /></div>
		<main id="main">
			<div class="content">
				{#if auth.remoteAccess.length > 0}
					<div class="remote" role="status" data-testid="remote-banner">
						<Globe size={18} aria-hidden="true" />
						<a class="remote-text" href={resolve('/settings/remote')}>
							{tf('remote.banner', { ways: remoteWays })}
						</a>
						{#if offError}<span class="remote-error">{offError}</span>{/if}
						<Button variant="destructive-tinted" loading={turningOff} onclick={remoteOff}>
							{t('remote.banner.off')}
						</Button>
					</div>
				{/if}
				{@render children()}
			</div>
		</main>
		<div class="tabbar-slot"><TabBar /></div>
	</div>
{:else if view === 'public'}
	<AuthShell>{@render children()}</AuthShell>
{:else}
	<div class="boot" aria-busy="true" aria-label={t('status.loading')}></div>
{/if}

<style>
	.shell {
		min-height: 100dvh;
	}

	main {
		padding: var(--space-3) var(--space-2)
			calc(var(--tabbar-height) + env(safe-area-inset-bottom) + var(--space-3));
	}

	.content {
		max-width: var(--content-max);
		margin: 0 auto;
	}

	.sidebar-slot {
		display: none;
	}

	.remote {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-1) var(--space-1-5);
		margin-bottom: var(--space-3);
		padding: var(--space-1) var(--space-1) var(--space-1) var(--space-2);
		border-radius: var(--radius-lg);
		background: color-mix(in srgb, var(--color-warning) 14%, var(--color-bg-elevated));
		color: var(--color-label);
	}

	.remote :global(svg) {
		color: var(--color-warning);
		flex-shrink: 0;
	}

	.remote-text {
		flex: 1 1 200px;
		font: var(--text-subheadline);
		font-weight: 600;
		color: inherit;
		text-decoration: none;
	}

	.remote-error {
		flex-basis: 100%;
		font: var(--text-footnote);
		color: var(--color-danger);
	}

	.boot {
		min-height: 100dvh;
	}

	.load-error {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		text-align: center;
	}

	@media (min-width: 768px) {
		.shell {
			display: grid;
			grid-template-columns: var(--sidebar-width) 1fr;
		}

		.sidebar-slot {
			display: block;
		}

		.tabbar-slot {
			display: none;
		}

		main {
			padding: var(--space-5) var(--space-5) var(--space-6);
		}
	}
</style>
