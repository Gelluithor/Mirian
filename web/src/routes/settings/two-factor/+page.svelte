<script lang="ts">
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import { onMount } from 'svelte';
	import { api, errorMessage, type TotpStatus } from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import QrCode from '#lib/components/QrCode.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import Sheet from '#lib/components/Sheet.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	let status = $state<TotpStatus | null>(null);
	let loadError = $state<string | null>(null);
	/** The secret being set up, until a code confirms it. */
	let setup = $state<{ secret: string; uri: string } | null>(null);
	let code = $state('');
	let codes = $state<string[] | null>(null);
	let busy = $state(false);
	let error = $state<string | null>(null);
	let disableOpen = $state(false);
	let disableCode = $state('');
	let disableError = $state<string | null>(null);
	let copied = $state(false);
	const reauth = new Reauth();

	async function load() {
		try {
			status = await api.totpStatus();
			loadError = null;
		} catch (err) {
			loadError = errorMessage(err);
		}
	}

	onMount(() => void load());

	async function start() {
		busy = true;
		error = null;
		await reauth.run(
			async () => {
				setup = await api.totpSetup();
				code = '';
			},
			(err) => (error = errorMessage(err))
		);
		busy = false;
	}

	async function confirm(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		error = null;
		await reauth.run(
			async () => {
				codes = (await api.totpEnable(code)).backup_codes;
				setup = null;
				await load();
			},
			(err) => (error = errorMessage(err))
		);
		busy = false;
	}

	async function renew() {
		busy = true;
		error = null;
		await reauth.run(
			async () => {
				codes = (await api.totpBackupCodes()).backup_codes;
				await load();
			},
			(err) => (error = errorMessage(err))
		);
		busy = false;
	}

	async function disable(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		disableError = null;
		await reauth.run(
			async () => {
				await api.totpDisable(disableCode);
				disableOpen = false;
				disableCode = '';
				codes = null;
				await load();
			},
			(err) => (disableError = errorMessage(err))
		);
		busy = false;
	}

	async function copy() {
		if (!codes) return;
		await navigator.clipboard.writeText(codes.join('\n'));
		copied = true;
		setTimeout(() => (copied = false), 2000);
	}

	function download() {
		if (!codes) return;
		const text = `${t('totp.codes.fileHeader')}\n\n${codes.join('\n')}\n`;
		const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
		const link = document.createElement('a');
		link.href = url;
		link.download = 'mirian-backup-codes.txt';
		link.click();
		setTimeout(() => URL.revokeObjectURL(url), 1000);
	}

	/** The secret in groups of four, easier to type by hand. */
	const grouped = (secret: string) => secret.match(/.{1,4}/g)?.join(' ') ?? secret;
</script>

<svelte:head><title>{t('totp.title')} · Mirian</title></svelte:head>

<PageHeader title={t('totp.title')}>
	{#snippet subtitle()}{t('totp.subtitle')}{/snippet}
</PageHeader>

<div class="stack">
	{#if loadError}
		<Card><p class="callout error" role="alert">{loadError}</p></Card>
	{:else if status === null}
		<Card><Skeleton lines={3} /></Card>
	{:else if codes}
		<Card>
			<div class="content">
				<h2 class="title3">{t('totp.codes.title')}</h2>
				<p class="callout secondary">{t('totp.codes.intro')}</p>
				<ol class="codes" aria-label={t('totp.codes.title')}>
					{#each codes as backup (backup)}
						<li>{backup}</li>
					{/each}
				</ol>
				<div class="actions">
					<Button variant="plain" onclick={copy}>
						{copied ? t('common.copied') : t('common.copy')}
					</Button>
					<Button variant="tinted" onclick={download}>{t('totp.codes.download')}</Button>
					<Button onclick={() => (codes = null)}>{t('totp.codes.done')}</Button>
				</div>
			</div>
		</Card>
	{:else if setup}
		<Card>
			<form class="content" onsubmit={confirm}>
				<h2 class="title3">{t('totp.setup.title')}</h2>
				<p class="callout secondary">{t('totp.setup.scan')}</p>
				<div class="pairing">
					<QrCode text={setup.uri} label={t('totp.setup.qr')} size={184} />
					<div class="manual">
						<p class="footnote secondary">{t('totp.setup.manual')}</p>
						<code class="secret">{grouped(setup.secret)}</code>
					</div>
				</div>
				<TextField
					label={t('totp.code')}
					bind:value={code}
					autocomplete="one-time-code"
					inputmode="numeric"
					hint={t('totp.setup.codeHint')}
					required
				/>
				{#if error}<p class="callout error" role="alert">{error}</p>{/if}
				<div class="actions">
					<Button variant="plain" onclick={() => (setup = null)}>{t('common.cancel')}</Button>
					<Button type="submit" loading={busy} disabled={code.trim().length < 6}>
						{t('totp.setup.confirm')}
					</Button>
				</div>
			</form>
		</Card>
	{:else if status.enabled}
		<Card>
			<div class="content">
				<div class="state">
					<span class="badge on" aria-hidden="true"><ShieldCheck size={22} /></span>
					<div>
						<h2 class="headline">{t('totp.on')}</h2>
						<p class="footnote secondary">
							{tf('totp.codesLeft', { count: status.backup_codes_left })}
						</p>
					</div>
				</div>
				{#if status.backup_codes_left <= 3}
					<p class="callout warning">{t('totp.codesLow')}</p>
				{/if}
				{#if error}<p class="callout error" role="alert">{error}</p>{/if}
				<div class="actions">
					<Button variant="destructive-tinted" onclick={() => (disableOpen = true)}>
						{t('totp.disable')}
					</Button>
					<Button variant="tinted" loading={busy} onclick={renew}>{t('totp.renew')}</Button>
				</div>
			</div>
		</Card>
	{:else}
		<Card>
			<div class="content">
				<div class="state">
					<span class="badge" aria-hidden="true"><ShieldCheck size={22} /></span>
					<div>
						<h2 class="headline">{t('totp.off')}</h2>
						<p class="footnote secondary">{t('totp.offHint')}</p>
					</div>
				</div>
				{#if error}<p class="callout error" role="alert">{error}</p>{/if}
				<div class="actions">
					<Button loading={busy} onclick={start}>{t('totp.enable')}</Button>
				</div>
			</div>
		</Card>
	{/if}
	<p class="footnote secondary note">{t('totp.recovery')}</p>
</div>

<Sheet bind:open={disableOpen} title={t('totp.disableTitle')}>
	<form id="totp-disable" class="content" onsubmit={disable}>
		<p>{t('totp.disableBody')}</p>
		<TextField
			label={t('totp.codeOrBackup')}
			bind:value={disableCode}
			autocomplete="one-time-code"
			autocapitalize="none"
			spellcheck={false}
			required
		/>
		{#if disableError}<p class="footnote error" role="alert">{disableError}</p>{/if}
	</form>
	{#snippet actions()}
		<Button variant="plain" onclick={() => (disableOpen = false)}>{t('common.cancel')}</Button>
		<Button
			type="submit"
			form="totp-disable"
			variant="destructive"
			loading={busy}
			disabled={!disableCode.trim()}
		>
			{t('totp.disable')}
		</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.stack {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-width: 640px;
	}

	.content {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		text-align: start;
	}

	.content p {
		margin: 0;
	}

	.pairing {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-3);
		align-items: center;
	}

	.manual {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		flex: 1 1 200px;
	}

	.secret {
		font-family: var(--font-mono);
		font-size: 1.05rem;
		letter-spacing: 0.04em;
		word-spacing: 0.3em;
		overflow-wrap: anywhere;
		user-select: all;
	}

	.codes {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
		gap: var(--space-1) var(--space-3);
		margin: 0;
		padding: var(--space-2) var(--space-2) var(--space-2) var(--space-5);
		border-radius: var(--radius-md);
		background: var(--color-fill-secondary);
		font-family: var(--font-mono);
		font-size: 1.05rem;
	}

	.state {
		display: flex;
		gap: var(--space-1-5);
		align-items: center;
	}

	.state h2 {
		margin: 0;
	}

	.badge {
		display: grid;
		place-items: center;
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

	.actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		gap: var(--space-1);
	}

	.note {
		margin: 0;
		padding: 0 var(--space-2);
	}

	.error {
		color: var(--color-danger);
	}

	.warning {
		color: var(--color-warning);
	}
</style>
