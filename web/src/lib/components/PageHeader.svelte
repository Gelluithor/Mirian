<script lang="ts">
	import type { Snippet } from 'svelte';

	let { title, subtitle }: { title: string; subtitle?: Snippet } = $props();
</script>

<header>
	<h1 class="large-title">{title}</h1>
	{#if subtitle}
		<p class="subheadline secondary">{@render subtitle()}</p>
	{/if}
</header>

<style>
	header {
		display: flex;
		flex-direction: column;
		gap: var(--space-0-5);
		margin-bottom: var(--space-3);
	}
</style>
