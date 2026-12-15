<script lang="ts">
	let {
		checked = $bindable(false),
		label,
		hint,
		disabled = false
	}: { checked?: boolean; label: string; hint?: string; disabled?: boolean } = $props();
	const id = $props.id();
</script>

<div class="toggle" class:disabled>
	<div class="text">
		<label class="body" for={id}>{label}</label>
		{#if hint}<p class="footnote secondary" id="{id}-hint">{hint}</p>{/if}
	</div>
	<input
		{id}
		type="checkbox"
		role="switch"
		bind:checked
		{disabled}
		aria-describedby={hint ? `${id}-hint` : undefined}
	/>
</div>

<style>
	.toggle {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		min-height: 44px;
	}

	.text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
	}

	.disabled label {
		color: var(--color-label-secondary);
	}

	input {
		flex: none;
		appearance: none;
		position: relative;
		width: 51px;
		height: 31px;
		margin: 0;
		border-radius: var(--radius-full);
		background: var(--color-fill);
		cursor: pointer;
		transition: background-color 0.2s ease;
	}

	input::after {
		content: '';
		position: absolute;
		top: 2px;
		left: 2px;
		width: 27px;
		height: 27px;
		border-radius: 50%;
		background: #ffffff;
		box-shadow:
			0 3px 8px rgb(0 0 0 / 0.15),
			0 1px 1px rgb(0 0 0 / 0.16);
		transition: transform 0.2s ease;
	}

	input:checked {
		background: var(--color-success-fill);
	}

	input:checked::after {
		transform: translateX(20px);
	}

	input:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	input:focus-visible {
		outline: 3px solid var(--color-focus);
		outline-offset: 2px;
	}

	@media (prefers-reduced-motion: reduce) {
		input,
		input::after {
			transition: none;
		}
	}
</style>
