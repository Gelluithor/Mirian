<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	let {
		variant = 'filled',
		loading = false,
		full = false,
		children,
		disabled,
		type = 'button',
		...rest
	}: HTMLButtonAttributes & {
		variant?: 'filled' | 'tinted' | 'plain' | 'destructive' | 'destructive-tinted';
		loading?: boolean;
		full?: boolean;
		children: Snippet;
	} = $props();
</script>

<button
	{type}
	class="btn {variant}"
	class:full
	class:loading
	disabled={disabled || loading}
	aria-busy={loading || undefined}
	{...rest}
>
	{#if loading}<span class="spinner" aria-hidden="true"></span>{/if}
	<span class="label">{@render children()}</span>
</button>

<style>
	.btn {
		position: relative;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: var(--space-1);
		min-height: var(--hit-target);
		padding: 0 var(--space-2-5, 20px);
		border: none;
		border-radius: var(--radius-md);
		font: var(--text-headline);
		cursor: pointer;
		transition:
			transform var(--duration-fast) var(--ease-spring),
			opacity var(--duration-fast) var(--ease-standard),
			background-color var(--duration-fast) var(--ease-standard);
	}

	.btn:active:not(:disabled) {
		transform: scale(0.97);
	}

	.btn:disabled {
		opacity: 0.45;
		cursor: default;
	}

	.btn.loading:disabled {
		opacity: 0.8;
	}

	.full {
		width: 100%;
	}

	.filled {
		background: var(--color-accent-fill);
		color: var(--color-on-accent);
	}

	.tinted {
		background: var(--color-accent-tint);
		color: var(--color-accent);
	}

	.plain {
		background: transparent;
		color: var(--color-accent);
		padding: 0 var(--space-1);
	}

	.destructive {
		background: var(--color-danger-fill);
		color: #fff;
	}

	.destructive-tinted {
		background: rgb(255 59 48 / 0.12);
		color: var(--color-danger);
	}

	.spinner {
		width: 16px;
		height: 16px;
		border-radius: 50%;
		border: 2px solid currentColor;
		border-right-color: transparent;
		animation: spin 0.8s linear infinite;
	}

	@keyframes spin {
		to {
			transform: rotate(360deg);
		}
	}
</style>
