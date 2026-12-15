<script lang="ts">
	import ListChecks from '@lucide/svelte/icons/list-checks';
	import { onMount } from 'svelte';
	import { api, errorMessage, type AuditEntry } from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import EmptyState from '#lib/components/EmptyState.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import { formatDateTime, t, tDynamic } from '#lib/i18n/index.svelte.js';

	let entries = $state<AuditEntry[]>([]);
	let next = $state<number | null>(null);
	let loading = $state(true);
	let error = $state<string | null>(null);

	async function load(before?: number) {
		loading = true;
		error = null;
		try {
			const page = await api.audit(before);
			entries = before ? [...entries, ...page.entries] : page.entries;
			next = page.next_before;
		} catch (err) {
			error = errorMessage(err);
		} finally {
			loading = false;
		}
	}

	onMount(() => load());

	const failed = (action: string) => action.endsWith('failed') || action.endsWith('rejected');
</script>

<svelte:head><title>{t('audit.title')} · Mirian</title></svelte:head>

<PageHeader title={t('audit.title')}>
	{#snippet subtitle()}{t('audit.subtitle')}{/snippet}
</PageHeader>

<Card padded={false}>
	{#if loading && entries.length === 0}
		<div class="pad"><Skeleton lines={6} /></div>
	{:else if error}
		<p class="pad callout error" role="alert">{error}</p>
	{:else if entries.length === 0}
		<EmptyState icon={ListChecks} title={t('audit.empty')} />
	{:else}
		<ol class="log">
			{#each entries as entry (entry.id)}
				<li>
					<span class="dot" class:failed={failed(entry.action)} aria-hidden="true"></span>
					<div class="text">
						<p class="body">
							<strong>{entry.actor ?? t('audit.unknownActor')}</strong>
							{tDynamic(`audit.action.${entry.action}`, entry.action)}
						</p>
						<p class="footnote secondary numeric">
							<time datetime={new Date(entry.at * 1000).toISOString()}>
								{formatDateTime(new Date(entry.at * 1000), {
									dateStyle: 'medium',
									timeStyle: 'medium'
								})}
							</time>
							{#if entry.ip}· {entry.ip}{/if}
							{#if entry.detail}· {entry.detail}{/if}
						</p>
					</div>
				</li>
			{/each}
		</ol>
	{/if}
</Card>

{#if next}
	<div class="more">
		<Button variant="tinted" {loading} onclick={() => load(next ?? undefined)}>
			{t('common.loadMore')}
		</Button>
	</div>
{/if}

<style>
	.pad {
		padding: var(--space-3);
	}

	.log {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	li {
		display: flex;
		gap: var(--space-1-5);
		align-items: flex-start;
		padding: var(--space-1-5) var(--space-2);
	}

	li + li {
		border-top: 0.5px solid var(--color-separator);
	}

	.dot {
		flex-shrink: 0;
		width: 8px;
		height: 8px;
		margin-top: 8px;
		border-radius: 50%;
		background: var(--color-success-fill);
	}

	.dot.failed {
		background: var(--color-danger-fill);
	}

	.text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
	}

	.error {
		color: var(--color-danger);
	}

	.more {
		display: flex;
		justify-content: center;
		margin-top: var(--space-2);
	}
</style>
