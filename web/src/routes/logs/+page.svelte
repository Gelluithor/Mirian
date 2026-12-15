<script lang="ts">
	import { onMount, tick } from 'svelte';
	import Pause from '@lucide/svelte/icons/pause';
	import Play from '@lucide/svelte/icons/play';
	import type { LogInfo, LogLevel, LogLine, ServiceName } from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import { i18n, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';

	/** Lines kept in the browser; older ones are dropped. */
	const KEEP = 2000;

	type LevelFilter = 'all' | 'warning' | 'error';
	type SourceChoice = 'auto' | 'journal';

	let service = $state<ServiceName>('bitcoind');
	let level = $state<LevelFilter>('all');
	let sourceChoice = $state<SourceChoice>('auto');
	let query = $state('');
	let following = $state(true);
	let lines = $state<LogLine[]>([]);
	let info = $state<LogInfo | null>(null);
	let ended = $state<string | null>(null);
	let connected = $state(false);
	let scroller: HTMLElement | undefined = $state();
	let source: EventSource | null = null;
	let buffered: LogLine[] = [];

	const rank: Record<LogLevel, number> = { error: 0, warning: 1, info: 2, debug: 3 };
	const visible = $derived.by(() => {
		const max = level === 'error' ? 0 : level === 'warning' ? 1 : 3;
		const needle = query.trim().toLowerCase();
		return lines.filter(
			(line) => rank[line.level] <= max && (!needle || line.message.toLowerCase().includes(needle))
		);
	});

	const time = $derived(
		new Intl.DateTimeFormat(i18n.locale, {
			hour: '2-digit',
			minute: '2-digit',
			second: '2-digit'
		})
	);
	const day = $derived(new Intl.DateTimeFormat(i18n.locale, { day: 'numeric', month: 'short' }));

	function stamp(at: number | null): string {
		if (at === null) return '';
		const date = new Date(at);
		const today = new Date().toDateString() === date.toDateString();
		return today ? time.format(date) : `${day.format(date)} ${time.format(date)}`;
	}

	function close() {
		source?.close();
		source = null;
		connected = false;
	}

	function open() {
		close();
		lines = [];
		buffered = [];
		info = null;
		ended = null;
		const extra = sourceChoice === 'journal' ? '&source=journal' : '';
		const es = new EventSource(`/api/logs/${service}?lines=500${extra}`);
		source = es;
		es.addEventListener('info', (event) => {
			// Sent again after the browser reconnects; the history comes again too.
			info = JSON.parse((event as MessageEvent<string>).data) as LogInfo;
			lines = [];
			connected = true;
			ended = null;
		});
		es.addEventListener('lines', (event) => {
			const batch = JSON.parse((event as MessageEvent<string>).data) as LogLine[];
			if (following) void append(batch);
			else buffered.push(...batch);
		});
		es.addEventListener('end', (event) => {
			ended = (JSON.parse((event as MessageEvent<string>).data) as { code: string }).code;
			close();
		});
		es.onerror = () => {
			connected = false;
			if (es.readyState === EventSource.CLOSED) {
				ended ??= 'disconnected';
				close();
			}
		};
	}

	async function append(batch: LogLine[]) {
		const atBottom =
			!scroller || scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 48;
		const next = lines.concat(batch);
		lines = next.length > KEEP ? next.slice(next.length - KEEP) : next;
		if (atBottom) {
			await tick();
			scroller?.scrollTo({ top: scroller.scrollHeight });
		}
	}

	// After the filter changes, show the newest matching lines again.
	$effect(() => {
		void level;
		void query;
		if (!following) return;
		void tick().then(() => scroller?.scrollTo({ top: scroller.scrollHeight }));
	});

	function toggleFollow() {
		following = !following;
		if (following && buffered.length > 0) {
			const batch = buffered;
			buffered = [];
			void append(batch);
		}
	}

	onMount(() => {
		open();
		return close;
	});
</script>

<svelte:head><title>{t('nav.logs')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.logs')} />

<div class="controls">
	<SegmentedControl
		label={t('logs.service')}
		options={[
			{ value: 'bitcoind', label: 'Bitcoin Core' },
			{ value: 'electrs', label: 'electrs' }
		]}
		bind:value={service}
		onchange={() => {
			sourceChoice = 'auto';
			open();
		}}
	/>
	<SegmentedControl
		label={t('logs.level')}
		options={[
			{ value: 'all', label: t('logs.level.all') },
			{ value: 'warning', label: t('logs.level.warning') },
			{ value: 'error', label: t('logs.level.error') }
		]}
		bind:value={level}
	/>
	<label class="search">
		<span class="visually-hidden">{t('logs.search')}</span>
		<input type="search" placeholder={t('logs.search')} bind:value={query} />
	</label>
	<Button variant="tinted" onclick={toggleFollow}>
		{#if following}
			<Pause size={16} aria-hidden="true" />
			{t('logs.pause')}
		{:else}
			<Play size={16} aria-hidden="true" />
			{t('logs.resume')}
		{/if}
	</Button>
</div>

<p class="footnote secondary status" aria-live="polite">
	{#if ended}
		{tDynamic(`logs.end.${ended}`, ended)}
		<button type="button" class="inline" onclick={open}>{t('logs.reconnect')}</button>
	{:else if info}
		{#if info.source === 'file'}
			{tf('logs.source.file', { path: info.path ?? '' })} ·
			<button
				type="button"
				class="inline"
				onclick={() => {
					sourceChoice = 'journal';
					open();
				}}
			>
				{t('logs.useJournal')}
			</button>
		{:else}
			{t('logs.source.journal')}
			{#if info.file_available}
				·
				<button
					type="button"
					class="inline"
					onclick={() => {
						sourceChoice = 'auto';
						open();
					}}
				>
					{t('logs.useFile')}
				</button>
			{/if}
		{/if}
		· {tf('logs.count', { shown: visible.length, total: lines.length })}
		{#if !following}· {t('logs.paused')}{/if}
	{:else if !connected}
		{t('logs.connecting')}
	{/if}
</p>

<Card padded={false}>
	<div class="log" bind:this={scroller} role="log" aria-label={t('nav.logs')}>
		{#if visible.length === 0}
			<p class="empty callout secondary">
				{lines.length === 0 ? t('logs.empty') : t('logs.noMatch')}
			</p>
		{:else}
			{#each visible as line, index (index)}
				<div class="line {line.level}">
					<span class="time">{stamp(line.at)}</span>
					<span class="message">{line.message}</span>
				</div>
			{/each}
		{/if}
	</div>
</Card>

<style>
	.controls {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1-5);
		align-items: center;
		margin-bottom: var(--space-1);
	}

	.search input {
		font: var(--text-callout);
		min-height: 36px;
		padding: 0 var(--space-1-5);
		border-radius: var(--radius-md);
		border: none;
		background: var(--color-fill-secondary);
		color: var(--color-label);
		min-width: 200px;
	}

	.search input:focus-visible {
		outline: 2px solid var(--color-focus);
		outline-offset: 1px;
	}

	.status {
		margin: 0 0 var(--space-1);
		min-height: 1.5em;
	}

	.inline {
		border: none;
		background: none;
		padding: 0;
		font: inherit;
		color: var(--color-accent);
		cursor: pointer;
	}

	.log {
		height: calc(100dvh - 320px);
		min-height: 320px;
		overflow: auto;
		padding: var(--space-1) 0;
		font-family: var(--font-mono);
		font-size: 12.5px;
		line-height: 1.55;
	}

	.line {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: var(--space-1-5);
		padding: 1px var(--space-2);
	}

	.time {
		color: var(--color-label-tertiary);
		white-space: nowrap;
	}

	.message {
		white-space: pre-wrap;
		word-break: break-word;
	}

	.warning .message {
		color: var(--color-warning);
	}

	.error {
		background: color-mix(in srgb, var(--color-danger) 10%, transparent);
	}

	.error .message {
		color: var(--color-danger);
	}

	.debug .message {
		color: var(--color-label-secondary);
	}

	.empty {
		padding: var(--space-3);
		font-family: var(--font-sans);
		text-align: center;
	}

	@media (max-width: 767px) {
		.log {
			height: calc(100dvh - 380px);
		}

		.line {
			grid-template-columns: 1fr;
			gap: 0;
		}
	}
</style>
