<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { HTMLAttributes } from 'svelte/elements';

	let {
		children,
		padded = true,
		class: className = '',
		...rest
	}: HTMLAttributes<HTMLElement> & { children: Snippet; padded?: boolean } = $props();
</script>

<section class="card {className}" class:padded {...rest}>
	{@render children()}
</section>

<style>
	.card {
		background: var(--color-bg-elevated);
		border-radius: var(--radius-lg);
		box-shadow: var(--shadow-card);
		overflow: hidden;
	}

	.padded {
		padding: var(--space-2) var(--space-2);
	}

	@media (min-width: 768px) {
		.padded {
			padding: var(--space-3);
		}
	}
</style>
