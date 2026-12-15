<script lang="ts">
	import type { Snippet } from 'svelte';

	let { header, footer, children }: { header?: string; footer?: string; children: Snippet } =
		$props();
</script>

<section class="list-section">
	{#if header}
		<h2 class="footnote">{header}</h2>
	{/if}
	<ul>
		{@render children()}
	</ul>
	{#if footer}
		<p class="footnote secondary">{footer}</p>
	{/if}
</section>

<style>
	.list-section {
		margin-bottom: var(--space-4);
	}

	h2 {
		text-transform: uppercase;
		letter-spacing: 0.02em;
		color: var(--color-label-secondary);
		font-weight: 400;
		padding: 0 var(--space-2) var(--space-1);
	}

	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		background: var(--color-bg-elevated);
		border-radius: var(--radius-md);
		overflow: hidden;
	}

	p {
		padding: var(--space-1) var(--space-2) 0;
	}
</style>
