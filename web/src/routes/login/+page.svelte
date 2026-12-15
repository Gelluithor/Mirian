<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { api, ApiError, errorMessage } from '#lib/api.js';
	import { auth } from '#lib/auth.svelte.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import Fingerprint from '#lib/components/Fingerprint.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import { t } from '#lib/i18n/index.svelte.js';

	let username = $state('');
	let password = $state('');
	/** Set when the password was right and a code is needed. */
	let challenge = $state<string | null>(null);
	let code = $state('');
	let useBackup = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		error = null;
		try {
			const answer = challenge
				? await api.loginCode(challenge, code)
				: await api.login(username, password);
			password = '';
			if ('totp_required' in answer) {
				challenge = answer.challenge;
				return;
			}
			auth.signedIn(answer);
			await goto(resolve('/'), { replaceState: true });
		} catch (err) {
			if (err instanceof ApiError && err.code === 'challenge_expired') restart();
			error = errorMessage(err);
		} finally {
			busy = false;
		}
	}

	function restart() {
		challenge = null;
		code = '';
		useBackup = false;
	}
</script>

<svelte:head><title>{t('login.title')} · Mirian</title></svelte:head>

<header class="intro">
	<h1 class="large-title">{t('login.title')}</h1>
	<p class="callout secondary">{t('login.subtitle')}</p>
</header>

<Card>
	<form class="form" onsubmit={submit} novalidate>
		{#if challenge}
			<p class="callout">{useBackup ? t('totp.login.backupIntro') : t('totp.login.intro')}</p>
			{#key useBackup}
				<TextField
					label={useBackup ? t('totp.backupCode') : t('totp.code')}
					bind:value={code}
					autocomplete="one-time-code"
					inputmode={useBackup ? 'text' : 'numeric'}
					autocapitalize="none"
					spellcheck={false}
					required
				/>
			{/key}
			{#if error}<p class="callout error" role="alert">{error}</p>{/if}
			<Button type="submit" full loading={busy} disabled={!code}>{t('totp.login.verify')}</Button>
			<div class="links">
				<Button variant="plain" onclick={() => ((useBackup = !useBackup), (code = ''))}>
					{useBackup ? t('totp.login.useApp') : t('totp.login.useBackup')}
				</Button>
				<Button variant="plain" onclick={restart}>{t('common.back')}</Button>
			</div>
		{:else}
			<TextField
				label={t('setup.username')}
				bind:value={username}
				autocomplete="username"
				autocapitalize="none"
				spellcheck={false}
				required
			/>
			<TextField
				label={t('setup.password')}
				type="password"
				bind:value={password}
				autocomplete="current-password"
				required
			/>
			{#if error}<p class="callout error" role="alert">{error}</p>{/if}
			<Button type="submit" full loading={busy} disabled={!username || !password}>
				{t('login.submit')}
			</Button>
		{/if}
	</form>
</Card>

<p class="footnote secondary note">{t('login.forgot')}</p>
{#if auth.tlsFingerprint}<Fingerprint value={auth.tlsFingerprint} />{/if}

<style>
	.intro {
		text-align: center;
		display: flex;
		flex-direction: column;
		gap: var(--space-0-5);
	}

	.form {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.error {
		color: var(--color-danger);
	}

	.links {
		display: flex;
		justify-content: space-between;
		flex-wrap: wrap;
	}

	.note {
		text-align: center;
		padding: 0 var(--space-2);
	}
</style>
