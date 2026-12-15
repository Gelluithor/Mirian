<script lang="ts">
	import { api, errorMessage } from '#lib/api.js';
	import { auth } from '#lib/auth.svelte.js';
	import { t } from '#lib/i18n/index.svelte.js';
	import Button from './Button.svelte';
	import Sheet from './Sheet.svelte';
	import TextField from './TextField.svelte';

	/** Asks for the password again before a sensitive action (valid for 10 minutes). */
	let { open = $bindable(false), onconfirmed }: { open?: boolean; onconfirmed: () => void } =
		$props();

	let password = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);
	// Several sheets can be on one page (each card has its own): the submit
	// button must point at this sheet's form, not the first one in the document.
	const uid = $props.id();
	const formId = `reauth-${uid}`;

	async function confirm(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		error = null;
		try {
			const user = await api.reauth(password);
			auth.signedIn(user);
			password = '';
			open = false;
			onconfirmed();
		} catch (err) {
			error = errorMessage(err);
		} finally {
			busy = false;
		}
	}

	function cancel() {
		password = '';
		error = null;
		open = false;
	}
</script>

<Sheet bind:open title={t('reauth.title')}>
	<form id={formId} class="form" onsubmit={confirm}>
		<p class="callout secondary">{t('reauth.body')}</p>
		<TextField
			label={t('setup.password')}
			type="password"
			autocomplete="current-password"
			bind:value={password}
			{error}
			required
		/>
	</form>
	{#snippet actions()}
		<Button variant="plain" onclick={cancel}>{t('common.cancel')}</Button>
		<Button type="submit" form={formId} loading={busy} disabled={!password}>
			{t('reauth.confirm')}
		</Button>
	{/snippet}
</Sheet>

<style>
	.form {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}
</style>
