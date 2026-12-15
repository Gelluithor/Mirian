<script lang="ts">
	import Copy from '@lucide/svelte/icons/copy';
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { api, errorMessage, type Strength } from '#lib/api.js';
	import { auth } from '#lib/auth.svelte.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import Fingerprint from '#lib/components/Fingerprint.svelte';
	import StrengthMeter from '#lib/components/StrengthMeter.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import { i18n, t } from '#lib/i18n/index.svelte.js';

	let step = $state<'code' | 'account'>('code');
	let code = $state('');
	let setupToken = $state('');
	let username = $state('');
	let password = $state('');
	let confirm = $state('');
	let strength = $state<Strength | null>(null);
	let generated = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function verify(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		error = null;
		try {
			setupToken = (await api.setupVerify(code)).setup_token;
			step = 'account';
		} catch (err) {
			error = errorMessage(err);
		} finally {
			busy = false;
		}
	}

	// Debounced strength check on the server (one zxcvbn implementation for UI and policy).
	$effect(() => {
		const pw = password;
		const name = username;
		if (!pw) {
			strength = null;
			return;
		}
		const timer = setTimeout(() => {
			api
				.strength(pw, name, setupToken)
				.then((s) => {
					if (pw === password) strength = s;
				})
				.catch(() => (strength = null));
		}, 250);
		return () => clearTimeout(timer);
	});

	async function suggest() {
		try {
			const { passphrase } = await api.generatePassphrase(setupToken);
			password = passphrase;
			confirm = passphrase;
			generated = true;
		} catch (err) {
			error = errorMessage(err);
		}
	}

	async function copyPassphrase() {
		try {
			await navigator.clipboard.writeText(password);
		} catch {
			// Clipboard can be unavailable without HTTPS; the field can still be revealed.
		}
	}

	const mismatch = $derived(confirm.length > 0 && confirm !== password);
	const canCreate = $derived(!!username && !!strength?.acceptable && confirm === password);

	async function create(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		error = null;
		try {
			const user = await api.setupComplete(setupToken, username, password, i18n.locale);
			password = '';
			confirm = '';
			auth.signedIn(user);
			await goto(resolve('/'), { replaceState: true });
		} catch (err) {
			error = errorMessage(err);
			if (err instanceof Error && 'code' in err && err.code === 'setup_token_invalid') {
				step = 'code';
			}
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('setup.title')} · Mirian</title></svelte:head>

<header class="intro">
	<h1 class="large-title">{t('setup.title')}</h1>
	<p class="callout secondary">
		{step === 'code' ? t('setup.codeStep') : t('setup.accountStep')}
	</p>
</header>

<Card>
	{#if step === 'code'}
		<form class="form" onsubmit={verify} novalidate>
			<div class="callout secondary hint">
				<p>{t('setup.codeHint')}</p>
				<code>sudo journalctl -u mirian | grep "setup code"</code>
				<p>{t('setup.codeFile')}</p>
				<code>sudo cat /var/lib/mirian/setup-code</code>
			</div>
			<TextField
				label={t('setup.codeLabel')}
				bind:value={code}
				autocomplete="one-time-code"
				autocapitalize="characters"
				spellcheck={false}
				placeholder="XXXX-XXXX-XXXX"
				class="code-input"
			/>
			{#if error}<p class="callout error" role="alert">{error}</p>{/if}
			<Button type="submit" full loading={busy} disabled={code.trim().length < 12}>
				{t('setup.verify')}
			</Button>
		</form>
	{:else}
		<form class="form" onsubmit={create} novalidate>
			<p class="callout secondary">{t('setup.accountHint')}</p>
			<TextField
				label={t('setup.username')}
				bind:value={username}
				hint={t('setup.usernameHint')}
				autocomplete="username"
				autocapitalize="none"
				spellcheck={false}
				maxlength={32}
			/>
			<TextField
				label={t('setup.password')}
				type="password"
				bind:value={password}
				autocomplete="new-password"
				oninput={() => (generated = false)}
			>
				{#snippet below()}
					<StrengthMeter {strength} />
				{/snippet}
			</TextField>
			<TextField
				label={t('setup.passwordConfirm')}
				type="password"
				bind:value={confirm}
				autocomplete="new-password"
				error={mismatch ? t('setup.passwordMismatch') : null}
			/>
			<div class="generate">
				<Button variant="tinted" onclick={suggest}>
					<Sparkles size={18} aria-hidden="true" />
					{t('setup.generate')}
				</Button>
				{#if generated}
					<p class="footnote secondary">
						{t('setup.generated')}
						<button type="button" class="copy" onclick={copyPassphrase}>
							<Copy size={14} aria-hidden="true" />
							{t('common.copy')}
						</button>
					</p>
				{/if}
			</div>
			{#if error}<p class="callout error" role="alert">{error}</p>{/if}
			<Button type="submit" full loading={busy} disabled={!canCreate}>
				{t('setup.create')}
			</Button>
			<p class="footnote secondary">{t('setup.recoveryNote')}</p>
		</form>
	{/if}
</Card>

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

	.hint {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	code {
		font: var(--text-footnote);
		font-family: var(--font-mono);
		padding: var(--space-1) var(--space-1-5);
		border-radius: var(--radius-sm);
		background: var(--color-fill-secondary);
		color: var(--color-label);
		overflow-x: auto;
		white-space: nowrap;
	}

	:global(.code-input) {
		font-family: var(--font-mono) !important;
		letter-spacing: 0.08em;
		text-transform: uppercase;
	}

	.generate {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: var(--space-1);
	}

	.copy {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		border: none;
		background: none;
		color: var(--color-accent);
		font: inherit;
		cursor: pointer;
		padding: 0;
		min-height: 24px;
	}

	.error {
		color: var(--color-danger);
	}
</style>
