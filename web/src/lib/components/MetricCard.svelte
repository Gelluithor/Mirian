<script lang="ts">
	import type { Component } from 'svelte';
	import Card from './Card.svelte';
	import Skeleton from './Skeleton.svelte';

	let {
		label,
		icon: Icon,
		value = null,
		detail,
		pendingText,
		tone = null
	}: {
		label: string;
		icon: Component;
		value?: string | null;
		detail?: string;
		pendingText: string;
		/** Colours the value when it needs attention. */
		tone?: 'warning' | 'critical' | null;
	} = $props();
</script>

<Card>
	<div class="metric" class:warning={tone === 'warning'} class:critical={tone === 'critical'}>
		<h3 class="subheadline secondary">
			<Icon size={16} strokeWidth={2} aria-hidden="true" />
			{label}
		</h3>
		{#if value === null}
			<div class="pending" aria-label={pendingText}>
				<Skeleton width="half" />
				<Skeleton width="third" />
			</div>
		{:else}
			<p class="title1 numeric">{value}</p>
			{#if detail}<p class="footnote secondary">{detail}</p>{/if}
		{/if}
	</div>
</Card>

<style>
	.metric {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-height: 96px;
	}

	h3 {
		display: flex;
		align-items: center;
		gap: var(--space-0-5);
		font-weight: 500;
	}

	h3 :global(svg) {
		color: var(--color-accent);
	}

	.warning .title1,
	.warning h3 :global(svg) {
		color: var(--color-warning);
	}

	.critical .title1,
	.critical h3 :global(svg) {
		color: var(--color-danger);
	}

	.pending {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		font-size: 1.5rem;
	}
</style>
