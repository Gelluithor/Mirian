<script lang="ts">
	import type { Component, Snippet } from 'svelte';

	let {
		icon: Icon,
		title,
		children
	}: { icon: Component; title: string; children?: Snippet } = $props();
</script>

<div class="empty">
	<span class="icon"><Icon size={32} strokeWidth={1.75} aria-hidden="true" /></span>
	<h2 class="title3">{title}</h2>
	{#if children}
		<p class="callout secondary">{@render children()}</p>
	{/if}
</div>

<style>
	.empty {
		display: flex;
		flex-direction: column;
		align-items: center;
		text-align: center;
		gap: var(--space-1);
		padding: var(--space-6) var(--space-3);
		max-width: 44ch;
		margin: 0 auto;
	}

	.icon {
		display: grid;
		place-items: center;
		width: 64px;
		height: 64px;
		margin-bottom: var(--space-1);
		border-radius: var(--radius-full);
		background: var(--color-accent-tint);
		color: var(--color-accent);
	}
</style>
