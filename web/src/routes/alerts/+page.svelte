<script lang="ts">
	import { onMount, type Component } from 'svelte';
	import Bell from '@lucide/svelte/icons/bell';
	import BellRing from '@lucide/svelte/icons/bell-ring';
	import CircleCheck from '@lucide/svelte/icons/circle-check';
	import Mail from '@lucide/svelte/icons/mail';
	import Plus from '@lucide/svelte/icons/plus';
	import Webhook from '@lucide/svelte/icons/webhook';
	import {
		api,
		ApiError,
		errorMessage,
		type AlertChannel,
		type AlertEvent,
		type AlertLanguage,
		type AlertRules,
		type ChannelKind
	} from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import ChannelSheet from '#lib/components/ChannelSheet.svelte';
	import EmptyState from '#lib/components/EmptyState.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import Toggle from '#lib/components/Toggle.svelte';
	import { formatAgo, formatDuration } from '#lib/format.js';
	import { formatDateTime, i18n, t, tf } from '#lib/i18n/index.svelte.js';

	let rules = $state<AlertRules | null>(null);
	let channels = $state<AlertChannel[]>([]);
	let events = $state<AlertEvent[]>([]);
	let loadError = $state<string | null>(null);

	// Thresholds are edited as text and checked on save.
	let behindBlocks = $state('');
	let noBlockMinutes = $state('');
	let lowDiskPercent = $state('');
	let minPeers = $state('');
	let saving = $state(false);
	let saved = $state(false);
	let rulesError = $state<string | null>(null);

	let sheetOpen = $state(false);
	let editing = $state<AlertChannel | null>(null);
	let testing = $state<number | null>(null);
	let testResult = $state<{ id: number; ok: boolean; text: string } | null>(null);

	async function load(withRules = false) {
		try {
			const overview = await api.alerts();
			channels = overview.channels;
			events = overview.events;
			if (withRules || rules === null) setRules(overview.rules);
			loadError = null;
		} catch (err) {
			loadError = errorMessage(err);
		}
	}

	function setRules(next: AlertRules) {
		rules = next;
		behindBlocks = String(next.behind_blocks);
		noBlockMinutes = String(next.no_block_minutes);
		lowDiskPercent = String(next.low_disk_percent);
		minPeers = String(next.min_peers);
	}

	onMount(() => {
		void load(true);
		const timer = setInterval(() => void load(), 30_000);
		return () => clearInterval(timer);
	});

	const active = $derived(events.filter((e) => e.resolved_at === null));
	const history = $derived(events.filter((e) => e.resolved_at !== null));

	const languages: { value: AlertLanguage; label: string }[] = [
		{ value: 'cs', label: 'Čeština' },
		{ value: 'en', label: 'English' }
	];

	const whole = (text: string) => (/^\d+$/.test(text.trim()) ? Number(text) : Number.NaN);

	async function saveRules(event: SubmitEvent) {
		event.preventDefault();
		if (!rules) return;
		saving = true;
		saved = false;
		rulesError = null;
		const thresholds = {
			behind_blocks: whole(behindBlocks),
			no_block_minutes: whole(noBlockMinutes),
			low_disk_percent: whole(lowDiskPercent),
			min_peers: whole(minPeers)
		};
		if (Object.values(thresholds).some(Number.isNaN)) {
			rulesError = t('alerts.wholeNumbers');
			saving = false;
			return;
		}
		try {
			const next = await api.saveAlertRules({ ...rules, ...thresholds });
			setRules(next);
			saved = true;
		} catch (err) {
			rulesError = errorMessage(err);
		}
		saving = false;
	}

	function openSheet(channel: AlertChannel | null) {
		editing = channel;
		sheetOpen = true;
	}

	async function sendTest(channel: AlertChannel) {
		testing = channel.id;
		testResult = null;
		try {
			await api.testChannel(channel.id, i18n.locale);
			testResult = { id: channel.id, ok: true, text: t('alerts.test.sent') };
		} catch (err) {
			const text =
				err instanceof ApiError && err.code === 'channel_failed'
					? tf('alerts.test.failed', { error: err.message })
					: errorMessage(err);
			testResult = { id: channel.id, ok: false, text };
		}
		testing = null;
		await load();
	}

	const icons: Record<ChannelKind, Component> = { ntfy: Bell, email: Mail, webhook: Webhook };

	function destination(channel: AlertChannel): string {
		const c = channel.config;
		if (c.kind === 'ntfy') return `${hostOf(c.server)}/${c.topic}`;
		if (c.kind === 'email') return c.to;
		return hostOf(c.url);
	}

	function hostOf(url: string): string {
		try {
			return new URL(url).host;
		} catch {
			return url;
		}
	}

	/** The server's delivery summary; the one fixed phrase is translated. */
	const delivery = (text: string) =>
		text === 'no channel is set up' ? t('alerts.delivery.none') : text;

	const when = (unix: number) =>
		formatDateTime(new Date(unix * 1000), { dateStyle: 'medium', timeStyle: 'short' });
</script>

<svelte:head><title>{t('nav.alerts')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.alerts')} />

{#if loadError && rules === null}
	<Card><p class="callout error" role="alert">{loadError}</p></Card>
{:else if rules === null}
	<Card><Skeleton lines={4} /></Card>
{:else}
	<div class="layout">
		<div class="column">
			<section aria-labelledby="active-title">
				<h2 class="title3 section-title" id="active-title">{t('alerts.active')}</h2>
				{#if active.length === 0}
					<Card>
						<EmptyState icon={CircleCheck} title={t('alerts.quiet')}>
							{t('alerts.quietHint')}
						</EmptyState>
					</Card>
				{:else}
					<Card padded={false}>
						<ul class="events">
							{#each active as event (event.id)}
								<li class="event {event.severity}">
									<span class="dot" aria-hidden="true"></span>
									<div class="event-text">
										<span class="headline">{event.title}</span>
										<span class="callout secondary">{event.body}</span>
										<span class="footnote secondary">
											{tf('alerts.since', { when: formatAgo(event.started_at) })}
											{#if event.delivery}· {delivery(event.delivery)}{/if}
										</span>
									</div>
								</li>
							{/each}
						</ul>
					</Card>
				{/if}
			</section>

			<section aria-labelledby="channels-title">
				<div class="section-head">
					<h2 class="title3" id="channels-title">{t('alerts.channels')}</h2>
					<Button variant="tinted" onclick={() => openSheet(null)}>
						<Plus size={18} aria-hidden="true" />
						{t('alerts.channel.add')}
					</Button>
				</div>
				{#if channels.length === 0}
					<Card>
						<EmptyState icon={BellRing} title={t('alerts.noChannels')}>
							{t('alerts.noChannelsHint')}
						</EmptyState>
					</Card>
				{:else}
					<Card padded={false}>
						<ul class="channels">
							{#each channels as channel (channel.id)}
								{@const Icon = icons[channel.kind]}
								<li class="channel" class:off={!channel.enabled}>
									<span class="kind-icon" aria-hidden="true"><Icon size={20} /></span>
									<div class="channel-text">
										<span class="headline">{channel.name}</span>
										<span class="footnote secondary addr">{destination(channel)}</span>
										{#if testResult?.id === channel.id}
											<span
												class="footnote"
												class:error={!testResult.ok}
												class:success={testResult.ok}
												role="status"
											>
												{testResult.text}
											</span>
										{:else if !channel.enabled}
											<span class="footnote secondary">{t('alerts.channel.off')}</span>
										{:else if channel.last_error}
											<span class="footnote error">
												{tf('alerts.channel.failed', { error: channel.last_error })}
											</span>
										{:else if channel.last_sent_at}
											<span class="footnote secondary">
												{tf('alerts.channel.lastSent', { when: formatAgo(channel.last_sent_at) })}
											</span>
										{/if}
									</div>
									<div class="channel-actions">
										<Button
											variant="plain"
											loading={testing === channel.id}
											onclick={() => sendTest(channel)}
										>
											{t('alerts.test')}
										</Button>
										<Button variant="plain" onclick={() => openSheet(channel)}>
											{t('alerts.channel.editShort')}
										</Button>
									</div>
								</li>
							{/each}
						</ul>
					</Card>
				{/if}
			</section>

			{#if history.length > 0}
				<section aria-labelledby="history-title">
					<h2 class="title3 section-title" id="history-title">{t('alerts.history')}</h2>
					<Card padded={false}>
						<ul class="events">
							{#each history as event (event.id)}
								<li class="event resolved {event.severity}">
									<span class="dot" aria-hidden="true"></span>
									<div class="event-text">
										<span class="callout">{event.title}</span>
										<span class="footnote secondary">
											{when(event.started_at)}
											{#if event.resolved_at && event.severity !== 'info'}
												· {tf('alerts.lasted', {
													time: formatDuration(Math.max(60, event.resolved_at - event.started_at))
												})}
											{/if}
										</span>
									</div>
								</li>
							{/each}
						</ul>
					</Card>
				</section>
			{/if}
		</div>

		<section aria-labelledby="rules-title">
			<h2 class="title3 section-title" id="rules-title">{t('alerts.rules')}</h2>
			<Card>
				<form class="rules" onsubmit={saveRules}>
					<Toggle
						bind:checked={rules.service_down}
						label={t('alerts.rule.service_down')}
						hint={t('alerts.rule.service_down.hint')}
					/>
					<div class="rule">
						<Toggle bind:checked={rules.node_behind} label={t('alerts.rule.node_behind')} />
						{#if rules.node_behind}
							<TextField
								label={t('alerts.rule.node_behind.threshold')}
								bind:value={behindBlocks}
								inputmode="numeric"
							/>
						{/if}
					</div>
					<div class="rule">
						<Toggle
							bind:checked={rules.no_block}
							label={t('alerts.rule.no_block')}
							hint={t('alerts.rule.no_block.hint')}
						/>
						{#if rules.no_block}
							<TextField
								label={t('alerts.rule.no_block.threshold')}
								bind:value={noBlockMinutes}
								inputmode="numeric"
							/>
						{/if}
					</div>
					<div class="rule">
						<Toggle bind:checked={rules.low_disk} label={t('alerts.rule.low_disk')} />
						{#if rules.low_disk}
							<TextField
								label={t('alerts.rule.low_disk.threshold')}
								bind:value={lowDiskPercent}
								inputmode="numeric"
							/>
						{/if}
					</div>
					<div class="rule">
						<Toggle bind:checked={rules.few_peers} label={t('alerts.rule.few_peers')} />
						{#if rules.few_peers}
							<TextField
								label={t('alerts.rule.few_peers.threshold')}
								bind:value={minPeers}
								inputmode="numeric"
							/>
						{/if}
					</div>
					<Toggle
						bind:checked={rules.new_login}
						label={t('alerts.rule.new_login')}
						hint={t('alerts.rule.new_login.hint')}
					/>
					<Toggle
						bind:checked={rules.new_version}
						label={t('alerts.rule.new_version')}
						hint={t('alerts.rule.new_version.hint')}
					/>
					<div class="field">
						<span class="footnote secondary">{t('alerts.language')}</span>
						<SegmentedControl
							options={languages}
							bind:value={rules.language}
							label={t('alerts.language')}
						/>
					</div>
					{#if rulesError}<p class="footnote error" role="alert">{rulesError}</p>{/if}
					<div class="actions">
						{#if saved}<span class="footnote secondary" role="status">
								{t('alerts.saved')}
							</span>{/if}
						<Button type="submit" loading={saving}>{t('alerts.save')}</Button>
					</div>
				</form>
			</Card>
		</section>
	</div>
{/if}

<ChannelSheet bind:open={sheetOpen} channel={editing} onsaved={() => void load()} />

<style>
	.layout {
		display: grid;
		gap: var(--space-4);
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 380px), 1fr));
		align-items: start;
	}

	.column {
		display: flex;
		flex-direction: column;
		gap: var(--space-4);
		min-width: 0;
	}

	.section-title {
		margin: 0 0 var(--space-2);
	}

	.section-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		margin-bottom: var(--space-2);
	}

	.events,
	.channels {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.event,
	.channel {
		display: flex;
		gap: var(--space-1-5);
		align-items: flex-start;
		padding: var(--space-1-5) var(--space-2);
	}

	.event + .event,
	.channel + .channel {
		border-top: 0.5px solid var(--color-separator);
	}

	.dot {
		flex: none;
		width: 10px;
		height: 10px;
		margin-top: 6px;
		border-radius: 50%;
		background: var(--color-info);
	}

	.critical .dot {
		background: var(--color-danger);
	}

	.warning .dot {
		background: var(--color-warning);
	}

	.resolved .dot {
		background: var(--color-fill);
	}

	.event-text,
	.channel-text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
		flex: 1;
	}

	.channel {
		align-items: center;
		flex-wrap: wrap;
	}

	.channel-text {
		flex: 1 1 180px;
	}

	.kind-icon {
		flex: none;
		display: grid;
		place-items: center;
		width: 36px;
		height: 36px;
		border-radius: var(--radius-md);
		background: var(--color-accent-tint);
		color: var(--color-accent);
	}

	.off .kind-icon {
		background: var(--color-fill-secondary);
		color: var(--color-label-tertiary);
	}

	.channel-actions {
		display: flex;
		gap: 4px;
		margin-inline-start: auto;
	}

	.addr {
		overflow-wrap: anywhere;
	}

	.rules {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.rule,
	.field {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.actions {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: var(--space-2);
	}

	.error {
		color: var(--color-danger);
	}

	.success {
		color: var(--color-success);
	}
</style>
