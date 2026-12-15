<script lang="ts">
	import { page } from '$app/state';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import { resolve } from '$app/paths';
	import { isActive, sidebarItems } from '#lib/nav.js';
	import { activeAlerts } from '#lib/alerts.svelte.js';
	import Logo from './Logo.svelte';
</script>

<nav class="sidebar" aria-label={t('nav.main')}>
	<div class="brand">
		<Logo />
		<span class="headline">{t('app.name')}</span>
	</div>
	<ul>
		{#each sidebarItems as item (item.href)}
			{@const active = isActive(item.href, page.url.pathname)}
			<li>
				<a href={resolve(item.href)} class:active aria-current={active ? 'page' : undefined}>
					<item.icon size={18} strokeWidth={2} aria-hidden="true" />
					<span>{t(item.label)}</span>
					{#if item.href === '/alerts' && activeAlerts.count > 0}
						<span
							class="count"
							class:critical={activeAlerts.worst === 'critical'}
							aria-label={tf('nav.alertsOpen', { count: activeAlerts.count })}
						>
							{activeAlerts.count}
						</span>
					{/if}
				</a>
			</li>
		{/each}
	</ul>
</nav>

<style>
	.sidebar {
		position: sticky;
		top: 0;
		height: 100dvh;
		width: var(--sidebar-width);
		padding: var(--space-2) var(--space-1-5);
		background: var(--color-material);
		backdrop-filter: saturate(180%) blur(24px);
		-webkit-backdrop-filter: saturate(180%) blur(24px);
		border-right: 1px solid var(--color-material-border);
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.brand {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-1) var(--space-1);
	}

	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	a {
		display: flex;
		align-items: center;
		gap: var(--space-1-5);
		min-height: 36px;
		padding: 0 var(--space-1-5);
		border-radius: var(--radius-sm);
		color: var(--color-label);
		text-decoration: none;
		font: var(--text-subheadline);
		transition: background-color var(--duration-fast) var(--ease-standard);
	}

	a :global(svg) {
		color: var(--color-accent);
		flex-shrink: 0;
	}

	a:hover {
		background: var(--color-fill-secondary);
	}

	a.active {
		background: var(--color-accent-fill);
		color: var(--color-on-accent);
		font-weight: 600;
	}

	a.active :global(svg) {
		color: inherit;
	}

	.count {
		margin-left: auto;
		min-width: 18px;
		height: 18px;
		padding: 0 5px;
		border-radius: 9px;
		background: var(--color-warning);
		color: #fff;
		font: 600 0.6875rem/18px var(--font-sans);
		text-align: center;
		font-variant-numeric: tabular-nums;
	}

	.count.critical {
		background: var(--color-danger);
	}
</style>
