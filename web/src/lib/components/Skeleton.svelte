<script lang="ts">
	let { width = 'full', lines = 1 }: { width?: 'full' | 'half' | 'third'; lines?: number } =
		$props();
	const widthClass = $derived(
		width === 'half' ? 'w-half' : width === 'third' ? 'w-third' : 'w-full'
	);
</script>

<span class="stack" aria-hidden="true">
	{#each { length: lines }, i (i)}
		<span class="skeleton {widthClass}"></span>
	{/each}
</span>

<style>
	.stack {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.skeleton {
		display: block;
		height: 1em;
		border-radius: 6px;
		background: var(--color-skeleton);
		animation: pulse 1.6s var(--ease-standard) infinite;
	}

	.w-full {
		width: 100%;
	}
	.w-half {
		width: 50%;
	}
	.w-third {
		width: 33%;
	}

	@keyframes pulse {
		50% {
			opacity: 0.45;
		}
	}
</style>
