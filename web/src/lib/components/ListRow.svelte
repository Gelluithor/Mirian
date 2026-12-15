<script lang="ts">
	import type { Component, Snippet } from 'svelte';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import { navUrl, type NavHref } from '#lib/nav.js';

	let {
		label,
		icon: Icon,
		href,
		value,
		trailing,
		onclick,
		destructive = false
	}: {
		label: string;
		icon?: Component;
		href?: NavHref;
		value?: string;
		trailing?: Snippet;
		/** Makes the row a button (for actions such as signing out). */
		onclick?: () => void;
		destructive?: boolean;
	} = $props();

	const tag = $derived(href ? 'a' : onclick ? 'button' : 'div');
</script>

<li>
	<svelte:element
		this={tag}
		class="row"
		class:has-icon={!!Icon}
		class:destructive
		href={href ? navUrl(href) : undefined}
		type={tag === 'button' ? 'button' : undefined}
		role={tag === 'button' ? 'button' : undefined}
		{onclick}
	>
		{#if Icon}
			<span class="icon"><Icon size={18} strokeWidth={2} aria-hidden="true" /></span>
		{/if}
		<span class="label body">{label}</span>
		<span class="trailing">
			{#if trailing}
				{@render trailing()}
			{:else if value}
				<span class="body secondary numeric">{value}</span>
			{/if}
			{#if href}
				<ChevronRight size={18} strokeWidth={2.5} aria-hidden="true" class="chevron" />
			{/if}
		</span>
	</svelte:element>
</li>

<style>
	li:not(:first-child) > .row::before {
		content: '';
		position: absolute;
		top: 0;
		right: 0;
		left: var(--space-2);
		border-top: 0.5px solid var(--color-separator);
	}

	li:not(:first-child) > .row.has-icon::before {
		left: 60px;
	}

	.row {
		position: relative;
		display: flex;
		align-items: center;
		gap: var(--space-1-5);
		min-height: var(--hit-target);
		padding: var(--space-1) var(--space-2);
		color: var(--color-label);
		text-decoration: none;
	}

	button.row {
		width: 100%;
		border: none;
		background: none;
		font: inherit;
		text-align: left;
		cursor: pointer;
	}

	.row.destructive {
		color: var(--color-danger);
	}

	.row.destructive .icon {
		background: var(--color-danger-fill);
		color: #fff;
	}

	a.row:hover,
	button.row:hover {
		background: var(--color-fill-secondary);
	}

	.icon {
		display: grid;
		place-items: center;
		width: 30px;
		height: 30px;
		border-radius: 7px;
		background: var(--color-accent-fill);
		color: var(--color-on-accent);
		flex-shrink: 0;
	}

	.label {
		flex: 1;
	}

	.trailing {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		color: var(--color-label-tertiary);
	}
</style>
