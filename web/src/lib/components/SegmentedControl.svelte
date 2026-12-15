<script lang="ts" generics="T extends string">
	interface Option {
		value: T;
		label: string;
	}

	let {
		options,
		value = $bindable(),
		label,
		onchange
	}: { options: Option[]; value: T; label: string; onchange?: (value: T) => void } = $props();

	const name = $props.id();

	function select(next: T) {
		value = next;
		onchange?.(next);
	}
</script>

<div class="segmented" role="radiogroup" aria-label={label}>
	{#each options as option (option.value)}
		<label class:selected={option.value === value}>
			<input
				type="radio"
				{name}
				value={option.value}
				checked={option.value === value}
				onchange={() => select(option.value)}
			/>
			<span>{option.label}</span>
		</label>
	{/each}
</div>

<style>
	.segmented {
		display: inline-grid;
		grid-auto-flow: column;
		grid-auto-columns: 1fr;
		padding: 2px;
		gap: 2px;
		border-radius: 9px;
		background: var(--color-fill);
	}

	label {
		position: relative;
		color: var(--color-label);
		display: grid;
		place-items: center;
		min-height: 32px;
		min-width: 72px;
		padding: 0 var(--space-1-5);
		border-radius: 7px;
		font: var(--text-footnote);
		font-weight: 500;
		cursor: pointer;
		transition:
			background-color var(--duration-medium) var(--ease-spring),
			box-shadow var(--duration-medium) var(--ease-spring);
	}

	/* Enlarge the touch area to 44 px without changing the visual size. */
	label::after {
		content: '';
		position: absolute;
		inset: -6px 0;
	}

	label.selected {
		background: var(--color-bg-elevated);
		box-shadow:
			0 3px 8px rgb(0 0 0 / 0.12),
			0 3px 1px rgb(0 0 0 / 0.04);
		font-weight: 600;
	}

	:global([data-theme='dark']) label.selected {
		background: #636366;
	}

	@media (prefers-color-scheme: dark) {
		:global(:root:not([data-theme='light'])) label.selected {
			background: #636366;
		}
	}

	input {
		position: absolute;
		opacity: 0;
		inset: 0;
		margin: 0;
		cursor: pointer;
	}

	label:has(input:focus-visible) {
		outline: 3px solid var(--color-focus);
		outline-offset: 1px;
	}
</style>
