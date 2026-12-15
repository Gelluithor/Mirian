<script lang="ts">
	import Download from '@lucide/svelte/icons/download';
	import Globe from '@lucide/svelte/icons/globe';
	import KeyRound from '@lucide/svelte/icons/key-round';
	import Languages from '@lucide/svelte/icons/languages';
	import ListChecks from '@lucide/svelte/icons/list-checks';
	import LogOut from '@lucide/svelte/icons/log-out';
	import MonitorSmartphone from '@lucide/svelte/icons/monitor-smartphone';
	import Palette from '@lucide/svelte/icons/palette';
	import Plug from '@lucide/svelte/icons/plug';
	import Scale from '@lucide/svelte/icons/scale';
	import Server from '@lucide/svelte/icons/server';
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import Upload from '@lucide/svelte/icons/upload';
	import UserRound from '@lucide/svelte/icons/user-round';
	import { onMount } from 'svelte';
	import { api, errorMessage, type Connection, type Health } from '#lib/api.js';
	import { auth } from '#lib/auth.svelte.js';
	import Button from '#lib/components/Button.svelte';
	import ListRow from '#lib/components/ListRow.svelte';
	import ListSection from '#lib/components/ListSection.svelte';
	import MirianUpdateCard from '#lib/components/MirianUpdateCard.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import Sheet from '#lib/components/Sheet.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import { i18n, LOCALE_NAMES, LOCALES, t, type Locale } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';
	import { theme, type ThemePreference } from '#lib/theme.svelte.js';

	let health = $state<Health | null>(null);
	let unreachable = $state(false);
	let confirmLogoutAll = $state(false);
	let busy = $state(false);
	let actionError = $state<string | null>(null);

	onMount(() => {
		api
			.health()
			.then((h) => (health = h))
			.catch(() => (unreachable = true));
	});

	const themeOptions = $derived<{ value: ThemePreference; label: string }[]>([
		{ value: 'system', label: t('settings.theme.system') },
		{ value: 'light', label: t('settings.theme.light') },
		{ value: 'dark', label: t('settings.theme.dark') }
	]);

	function setTheme(value: ThemePreference) {
		theme.preference = value;
	}

	function setLocale(value: Locale) {
		i18n.locale = value;
	}

	const localeOptions: { value: Locale; label: string }[] = LOCALES.map((value) => ({
		value,
		label: LOCALE_NAMES[value]
	}));

	async function run(action: () => Promise<void>) {
		busy = true;
		actionError = null;
		try {
			await action();
		} catch (err) {
			actionError = errorMessage(err);
		} finally {
			busy = false;
		}
	}

	const reauth = new Reauth();
	let fileInput: HTMLInputElement | undefined = $state();
	let backupMessage = $state<string | null>(null);

	async function exportSettings() {
		await run(async () => {
			const data = await api.exportSettings();
			const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' });
			const url = URL.createObjectURL(blob);
			const link = document.createElement('a');
			link.href = url;
			link.download = 'mirian-settings.json';
			link.click();
			setTimeout(() => URL.revokeObjectURL(url), 1000);
			backupMessage = t('backup.exported');
		});
	}

	async function importSettings(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		backupMessage = null;
		let data: unknown;
		try {
			data = JSON.parse(await file.text());
		} catch {
			actionError = t('backup.notJson');
			return;
		}
		await reauth.run(
			async () => {
				await api.importSettings(data);
				backupMessage = t('backup.imported');
				const r = await api.connection();
				connection = r.connection;
			},
			(err) => (actionError = errorMessage(err))
		);
	}

	let connection = $state<Connection | null | undefined>(undefined);
	let totpOn = $state<boolean | null>(null);
	onMount(() => {
		api
			.totpStatus()
			.then((s) => (totpOn = s.enabled))
			.catch(() => (totpOn = null));
		api
			.connection()
			.then((r) => (connection = r.connection))
			.catch(() => (connection = null));
	});
</script>

<svelte:head><title>{t('nav.settings')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.settings')} />

<div class="groups">
	<ListSection header={t('account.title')}>
		<ListRow label={t('account.signedInAs')} icon={UserRound} value={auth.user?.username} />
		<ListRow label={t('account.logout')} icon={LogOut} onclick={() => run(() => auth.logout())} />
		<ListRow
			label={t('account.logoutAll')}
			icon={MonitorSmartphone}
			destructive
			onclick={() => (confirmLogoutAll = true)}
		/>
	</ListSection>
	{#if actionError}<p class="callout error" role="alert">{actionError}</p>{/if}

	<ListSection header={t('settings.node')}>
		<ListRow
			label={t('node.connection')}
			icon={Plug}
			href="/settings/node"
			value={connection === undefined
				? ''
				: connection === null
					? t('node.notConnected')
					: connection.network}
		/>
	</ListSection>

	<ListSection header={t('backup.title')} footer={backupMessage ?? t('backup.footer')}>
		<ListRow label={t('backup.export')} icon={Download} onclick={exportSettings} />
		<ListRow label={t('backup.import')} icon={Upload} onclick={() => fileInput?.click()} />
	</ListSection>
	<input
		bind:this={fileInput}
		class="visually-hidden"
		type="file"
		accept="application/json,.json"
		tabindex="-1"
		aria-hidden="true"
		onchange={importSettings}
	/>

	<ListSection header={t('settings.appearance')}>
		<ListRow label={t('settings.theme')} icon={Palette}>
			{#snippet trailing()}
				<SegmentedControl
					label={t('settings.theme')}
					options={themeOptions}
					value={theme.preference}
					onchange={setTheme}
				/>
			{/snippet}
		</ListRow>
		<ListRow label={t('settings.language')} icon={Languages}>
			{#snippet trailing()}
				<SegmentedControl
					label={t('settings.language')}
					options={localeOptions}
					value={i18n.locale}
					onchange={setLocale}
				/>
			{/snippet}
		</ListRow>
	</ListSection>

	<ListSection
		header={t('account.security')}
		footer={auth.tlsFingerprint ? t('tls.fingerprintHint') : undefined}
	>
		<ListRow
			label={t('totp.title')}
			icon={KeyRound}
			href="/settings/two-factor"
			value={totpOn === null ? '' : totpOn ? t('totp.short.on') : t('totp.short.off')}
		/>
		<ListRow
			label={t('remote.title')}
			icon={Globe}
			href="/settings/remote"
			value={auth.remoteAccess.length > 0 ? t('remote.short.on') : t('remote.short.off')}
		/>
		<ListRow label={t('account.auditLog')} icon={ListChecks} href="/settings/audit" />
		{#if auth.tlsFingerprint}
			<ListRow label={t('tls.fingerprint')} icon={ShieldCheck}>
				{#snippet trailing()}
					<code class="fp">{auth.tlsFingerprint?.slice(0, 23)}…</code>
				{/snippet}
			</ListRow>
		{/if}
	</ListSection>

	<section class="card-slot" aria-labelledby="about-title">
		<h2 id="about-title" class="footnote section-title">{t('settings.about')}</h2>
		<MirianUpdateCard />
	</section>

	<ListSection>
		<ListRow label={t('settings.server')} icon={Server}>
			{#snippet trailing()}
				{#if health}
					<span class="body status-ok">{t('settings.server.ok')}</span>
				{:else if unreachable}
					<span class="body status-error">{t('settings.server.unreachable')}</span>
				{:else}
					<span class="skeleton-slot"><Skeleton /></span>
				{/if}
			{/snippet}
		</ListRow>
		<ListRow label={t('settings.license')} icon={Scale} value="AGPL-3.0-or-later" />
	</ListSection>
</div>

<Sheet bind:open={confirmLogoutAll} title={t('account.logoutAllTitle')}>
	{t('account.logoutAllBody')}
	{#snippet actions()}
		<Button variant="tinted" onclick={() => (confirmLogoutAll = false)}>
			{t('common.cancel')}
		</Button>
		<Button
			variant="destructive"
			loading={busy}
			onclick={() =>
				run(async () => {
					await auth.logoutAll();
					confirmLogoutAll = false;
				})}
		>
			{t('account.logoutAll')}
		</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.groups {
		max-width: 720px;
	}

	.card-slot {
		margin-bottom: var(--space-2);
	}

	/* Same look as the headers of the list sections. */
	.section-title {
		text-transform: uppercase;
		letter-spacing: 0.02em;
		color: var(--color-label-secondary);
		font-weight: 400;
		margin: 0;
		padding: 0 var(--space-2) var(--space-1);
	}

	.status-ok {
		color: var(--color-success);
	}

	.status-error,
	.error {
		color: var(--color-danger);
	}

	.error {
		margin: calc(-1 * var(--space-3)) 0 var(--space-3) var(--space-2);
	}

	.skeleton-slot {
		display: block;
		width: 64px;
	}

	.fp {
		font: var(--text-footnote);
		font-family: var(--font-mono);
		color: var(--color-label-secondary);
	}
</style>
