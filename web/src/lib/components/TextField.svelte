<script lang="ts">
	import Eye from '@lucide/svelte/icons/eye';
	import EyeOff from '@lucide/svelte/icons/eye-off';
	import type { Snippet } from 'svelte';
	import type { HTMLInputAttributes } from 'svelte/elements';
	import { t } from '#lib/i18n/index.svelte.js';

	let {
		label,
		value = $bindable(''),
		hint,
		error,
		type = 'text',
		below,
		...rest
	}: Omit<HTMLInputAttributes, 'value'> & {
		label: string;
		value?: string;
		hint?: string;
		error?: string | null;
		below?: Snippet;
	} = $props();

	const id = $props.id();
	let revealed = $state(false);
	const isPassword = $derived(type === 'password');
	const describedBy = $derived(
		[error ? `${id}-error` : null, hint ? `${id}-hint` : null].filter(Boolean).join(' ') ||
			undefined
	);
</script>

<div class="field">
	<label for={id} class="footnote">{label}</label>
	<div class="control" class:invalid={!!error}>
		<input
			{id}
			type={isPassword && revealed ? 'text' : type}
			bind:value
			aria-invalid={error ? true : undefined}
			aria-describedby={describedBy}
			{...rest}
		/>
		{#if isPassword}
			<button
				type="button"
				class="reveal"
				aria-label={revealed ? t('common.hidePassword') : t('common.showPassword')}
				aria-pressed={revealed}
				onclick={() => (revealed = !revealed)}
			>
				{#if revealed}<EyeOff size={20} aria-hidden="true" />{:else}<Eye
						size={20}
						aria-hidden="true"
					/>{/if}
			</button>
		{/if}
	</div>
	{@render below?.()}
	{#if error}
		<p id="{id}-error" class="footnote error" role="alert">{error}</p>
	{:else if hint}
		<p id="{id}-hint" class="footnote secondary">{hint}</p>
	{/if}
</div>

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: var(--space-0-5);
	}

	label {
		color: var(--color-label-secondary);
		font-weight: 500;
		padding-left: var(--space-0-5);
	}

	.control {
		display: flex;
		align-items: center;
		background: var(--color-bg-elevated);
		border: 1px solid var(--color-separator);
		border-radius: var(--radius-md);
		transition: border-color var(--duration-fast) var(--ease-standard);
	}

	.control:focus-within {
		border-color: var(--color-accent);
		box-shadow: 0 0 0 3px var(--color-accent-tint);
	}

	.control.invalid {
		border-color: var(--color-danger);
	}

	input {
		flex: 1;
		min-width: 0;
		min-height: var(--hit-target);
		padding: 0 var(--space-1-5);
		border: none;
		background: transparent;
		color: var(--color-label);
		font: var(--text-body);
		outline: none;
	}

	.reveal {
		display: grid;
		place-items: center;
		width: var(--hit-target);
		height: var(--hit-target);
		border: none;
		background: transparent;
		color: var(--color-label-secondary);
		cursor: pointer;
		border-radius: var(--radius-md);
	}

	.error {
		color: var(--color-danger);
		padding-left: var(--space-0-5);
	}

	p.secondary {
		padding-left: var(--space-0-5);
	}
</style>
