<script lang="ts">
	import {
		api,
		errorMessage,
		type AlertChannel,
		type ChannelConfig,
		type ChannelKind,
		type SmtpSecurity
	} from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import Sheet from '#lib/components/Sheet.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import Toggle from '#lib/components/Toggle.svelte';
	import { t } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	/**
	 * Adds or edits an alert channel. Saved secrets never come back from the server: an
	 * empty secret field keeps the saved one.
	 */
	let {
		open = $bindable(false),
		channel,
		onsaved
	}: {
		open?: boolean;
		/** The channel to edit; `null` adds a new one. */
		channel: AlertChannel | null;
		onsaved: () => void;
	} = $props();
	const uid = $props.id();
	const formId = `channel-${uid}`;

	let kind = $state<ChannelKind>('ntfy');
	let name = $state('');
	let enabled = $state(true);
	let server = $state('https://ntfy.sh');
	let topic = $state('');
	let token = $state('');
	let host = $state('');
	let port = $state('587');
	let security = $state<SmtpSecurity>('starttls');
	let username = $state('');
	let password = $state('');
	let from = $state('');
	let to = $state('');
	let url = $state('');
	let secret = $state('');
	let saving = $state(false);
	let deleting = $state(false);
	let error = $state<string | null>(null);
	const reauth = new Reauth();

	/** Fills the form whenever the sheet opens. */
	$effect(() => {
		if (!open) return;
		error = null;
		token = '';
		password = '';
		secret = '';
		const c = channel;
		name = c?.name ?? '';
		enabled = c?.enabled ?? true;
		kind = c?.kind ?? 'ntfy';
		const config = c?.config;
		server = config?.kind === 'ntfy' ? config.server : 'https://ntfy.sh';
		topic = config?.kind === 'ntfy' ? config.topic : '';
		host = config?.kind === 'email' ? config.host : '';
		port = config?.kind === 'email' ? String(config.port) : '587';
		security = config?.kind === 'email' ? config.security : 'starttls';
		username = config?.kind === 'email' ? (config.username ?? '') : '';
		from = config?.kind === 'email' ? config.from : '';
		to = config?.kind === 'email' ? config.to : '';
		url = config?.kind === 'webhook' ? config.url : '';
	});

	const secretSet = $derived.by(() => {
		const config = channel?.config;
		if (!config || config.kind !== kind) return false;
		if (config.kind === 'ntfy') return config.token_set === true;
		if (config.kind === 'email') return config.password_set === true;
		return config.secret_set === true;
	});
	const secretHint = $derived(secretSet ? t('alerts.channel.secretKept') : undefined);

	const kinds = $derived<{ value: ChannelKind; label: string }[]>([
		{ value: 'ntfy', label: 'ntfy' },
		{ value: 'email', label: t('alerts.kind.email') },
		{ value: 'webhook', label: 'Webhook' }
	]);
	const securities = $derived<{ value: SmtpSecurity; label: string }[]>([
		{ value: 'starttls', label: 'STARTTLS' },
		{ value: 'tls', label: 'TLS' },
		{ value: 'none', label: t('alerts.email.none') }
	]);

	function setSecurity(value: SmtpSecurity) {
		if (value === 'tls' && port === '587') port = '465';
		if (value === 'starttls' && port === '465') port = '587';
		if (value === 'none' && (port === '587' || port === '465')) port = '25';
	}

	/** A secret left empty is omitted, which keeps the saved one. */
	const optional = (value: string) => (value === '' ? undefined : value);

	function config(): ChannelConfig {
		if (kind === 'ntfy') {
			return { kind, server: server.trim(), topic: topic.trim(), token: optional(token) };
		}
		if (kind === 'email') {
			return {
				kind,
				host: host.trim(),
				port: Number(port) || 0,
				security,
				username: username.trim() || null,
				password: optional(password),
				from: from.trim(),
				to: to.trim()
			};
		}
		return { kind, url: url.trim(), secret: optional(secret) };
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		saving = true;
		error = null;
		const input = { name: name.trim(), enabled, config: config() };
		const id = channel?.id;
		await reauth.run(
			async () => {
				if (id === undefined) await api.createChannel(input);
				else await api.updateChannel(id, input);
				open = false;
				onsaved();
			},
			(err) => (error = errorMessage(err))
		);
		saving = false;
	}

	async function remove() {
		const id = channel?.id;
		if (id === undefined) return;
		deleting = true;
		error = null;
		try {
			await api.deleteChannel(id);
			open = false;
			onsaved();
		} catch (err) {
			error = errorMessage(err);
		}
		deleting = false;
	}
</script>

<Sheet bind:open title={channel ? t('alerts.channel.edit') : t('alerts.channel.add')} wide>
	<form id={formId} class="form" onsubmit={save}>
		{#if !channel}
			<SegmentedControl options={kinds} bind:value={kind} label={t('alerts.channel.kind')} />
		{/if}
		<TextField
			label={t('alerts.channel.name')}
			bind:value={name}
			placeholder={kind === 'email' ? t('alerts.kind.email') : kind === 'ntfy' ? 'ntfy' : 'Webhook'}
			maxlength={60}
			required
		/>
		{#if kind === 'ntfy'}
			<p class="footnote secondary">{t('alerts.ntfy.intro')}</p>
			<TextField
				label={t('alerts.ntfy.server')}
				bind:value={server}
				type="url"
				autocomplete="off"
				spellcheck={false}
				required
			/>
			<TextField
				label={t('alerts.ntfy.topic')}
				bind:value={topic}
				hint={t('alerts.ntfy.topicHint')}
				autocomplete="off"
				spellcheck={false}
				required
			/>
			<TextField
				label={t('alerts.ntfy.token')}
				bind:value={token}
				type="password"
				autocomplete="new-password"
				hint={secretHint ?? t('alerts.optional')}
			/>
		{:else if kind === 'email'}
			<div class="row">
				<TextField
					label={t('alerts.email.host')}
					bind:value={host}
					placeholder="smtp.example.org"
					autocomplete="off"
					spellcheck={false}
					required
				/>
				<TextField label={t('alerts.email.port')} bind:value={port} inputmode="numeric" required />
			</div>
			<div class="field">
				<SegmentedControl
					options={securities}
					bind:value={security}
					label={t('alerts.email.security')}
					onchange={setSecurity}
				/>
				{#if security === 'none'}
					<p class="footnote secondary">{t('alerts.email.noneHint')}</p>
				{/if}
			</div>
			<div class="row">
				<TextField
					label={t('alerts.email.username')}
					bind:value={username}
					autocomplete="off"
					hint={t('alerts.optional')}
				/>
				<TextField
					label={t('alerts.email.password')}
					bind:value={password}
					type="password"
					autocomplete="new-password"
					hint={secretHint ?? t('alerts.optional')}
				/>
			</div>
			<TextField
				label={t('alerts.email.from')}
				bind:value={from}
				placeholder="Mirian <node@example.org>"
				autocomplete="off"
				required
			/>
			<TextField
				label={t('alerts.email.to')}
				bind:value={to}
				hint={t('alerts.email.toHint')}
				autocomplete="off"
				required
			/>
		{:else}
			<p class="footnote secondary">{t('alerts.webhook.intro')}</p>
			<TextField
				label="URL"
				bind:value={url}
				type="url"
				placeholder="https://"
				autocomplete="off"
				spellcheck={false}
				required
			/>
			<TextField
				label={t('alerts.webhook.secret')}
				bind:value={secret}
				type="password"
				autocomplete="new-password"
				hint={secretHint ?? t('alerts.webhook.secretHint')}
			/>
		{/if}
		<Toggle bind:checked={enabled} label={t('alerts.channel.enabled')} />
		{#if error}<p class="footnote error" role="alert">{error}</p>{/if}
	</form>
	{#snippet actions()}
		{#if channel}
			<Button variant="destructive-tinted" loading={deleting} onclick={remove}>
				{t('alerts.channel.delete')}
			</Button>
		{/if}
		<Button variant="plain" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form={formId} loading={saving}>{t('alerts.channel.save')}</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.form {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		text-align: start;
	}

	.row {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 180px), 1fr));
		gap: var(--space-2);
	}

	.field {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.error {
		color: var(--color-danger);
	}
</style>
