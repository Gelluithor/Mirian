<script lang="ts">
	import { page } from '$app/state';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import { resolve } from '$app/paths';
	import { activeAlerts } from '#lib/alerts.svelte.js';
	import { isActive, tabItems } from '#lib/nav.js';
</script>

<nav class="tabbar" aria-label={t('nav.main')}>
	<ul>
		{#each tabItems as item (item.href)}
			{@const active = isActive(item.href, page.url.pathname)}
			<li>
				<a href={resolve(item.href)} class:active aria-current={active ? 'page' : undefined}>
					<span class="icon">
						<item.icon size={24} strokeWidth={active ? 2.25 : 1.75} aria-hidden="true" />
						{#if item.href === '/more' && activeAlerts.count > 0}
							<span
								class="count"
								class:critical={activeAlerts.worst === 'critical'}
								aria-label={tf('nav.alertsOpen', { count: activeAlerts.count })}
							>
								{activeAlerts.count}
							</span>
						{/if}
					</span>
					<span>{t(item.label)}</span>
				</a>
			</li>
		{/each}
	</ul>
</nav>

<style>
	.tabbar {
		position: fixed;
		inset: auto 0 0 0;
		z-index: 10;
		padding-bottom: env(safe-area-inset-bottom);
		background: var(--color-bar);
		backdrop-filter: saturate(180%) blur(24px);
		-webkit-backdrop-filter: saturate(180%) blur(24px);
		border-top: 1px solid var(--color-material-border);
	}

	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		grid-template-columns: repeat(5, 1fr);
		height: var(--tabbar-height);
	}

	a {
		height: 100%;
		min-height: var(--hit-target);
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 2px;
		color: var(--color-label-secondary);
		text-decoration: none;
		font: var(--text-caption2);
		font-weight: 500;
	}

	a.active {
		color: var(--color-accent);
	}

	.icon {
		position: relative;
		display: inline-flex;
	}

	.icon .count {
		position: absolute;
		top: -4px;
		left: 16px;
		box-shadow: 0 0 0 2px var(--color-bg);
	}

	.count {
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
