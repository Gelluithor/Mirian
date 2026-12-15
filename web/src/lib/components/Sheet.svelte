<script lang="ts">
	import type { Snippet } from 'svelte';

	/**
	 * Confirmation sheet: slides up from the bottom on phones, appears centered on larger
	 * screens. Built on <dialog> for focus trapping, Escape and screen-reader semantics.
	 */
	let {
		open = $bindable(false),
		title,
		children,
		actions,
		wide = false
	}: {
		open?: boolean;
		title: string;
		children?: Snippet;
		actions: Snippet;
		/** Wider on large screens, for content such as a diff. */
		wide?: boolean;
	} = $props();

	let dialog: HTMLDialogElement | undefined = $state();
	const id = $props.id();

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) dialog.showModal();
		if (!open && dialog.open) dialog.close();
	});
</script>

<dialog
	bind:this={dialog}
	class:wide
	aria-labelledby="{id}-title"
	onclose={() => (open = false)}
	onclick={(e) => {
		if (e.target === dialog) open = false;
	}}
>
	<div class="sheet">
		<span class="grabber" aria-hidden="true"></span>
		<h2 id="{id}-title" class="title3">{title}</h2>
		{#if children}<div class="body callout secondary">{@render children()}</div>{/if}
		<div class="actions">{@render actions()}</div>
	</div>
</dialog>

<style>
	dialog {
		border: none;
		padding: 0;
		background: transparent;
		max-width: 100vw;
		width: 100%;
		margin: auto auto 0;
		color: var(--color-label);
	}

	dialog::backdrop {
		background: rgb(0 0 0 / 0.4);
		animation: fade var(--duration-medium) var(--ease-standard);
	}

	.sheet {
		background: var(--color-bg-elevated);
		border-radius: var(--radius-lg) var(--radius-lg) 0 0;
		padding: var(--space-1) var(--space-3) calc(var(--space-3) + env(safe-area-inset-bottom));
		box-shadow: var(--shadow-sheet);
		display: flex;
		flex-direction: column;
		gap: var(--space-1-5);
		max-height: 92dvh;
		animation: slide-up var(--duration-medium) var(--ease-spring);
	}

	.body {
		overflow: auto;
		min-height: 0;
	}

	.grabber {
		align-self: center;
		width: 36px;
		height: 5px;
		border-radius: 3px;
		background: var(--color-fill);
		margin-bottom: var(--space-1);
	}

	.actions {
		display: flex;
		flex-direction: column-reverse;
		gap: var(--space-1);
		margin-top: var(--space-1);
	}

	@media (min-width: 640px) {
		dialog {
			width: min(440px, 92vw);
			margin: auto;
		}

		dialog.wide {
			width: min(760px, 94vw);
		}

		.sheet {
			border-radius: var(--radius-lg);
			padding-bottom: var(--space-3);
			animation-name: pop-in;
		}

		.grabber {
			display: none;
		}

		.actions {
			flex-direction: row;
			justify-content: flex-end;
		}
	}

	@keyframes slide-up {
		from {
			transform: translateY(100%);
		}
	}

	@keyframes pop-in {
		from {
			transform: scale(0.96);
			opacity: 0;
		}
	}

	@keyframes fade {
		from {
			opacity: 0;
		}
	}
</style>
