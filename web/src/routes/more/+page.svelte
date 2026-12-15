<script lang="ts">
	import ListRow from '#lib/components/ListRow.svelte';
	import ListSection from '#lib/components/ListSection.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { activeAlerts } from '#lib/alerts.svelte.js';
	import { t, tf } from '#lib/i18n/index.svelte.js';
	import { moreItems } from '#lib/nav.js';
</script>

<svelte:head><title>{t('nav.more')} · Mirian</title></svelte:head>

<PageHeader title={t('nav.more')} />
<ListSection>
	{#each moreItems as item (item.href)}
		<ListRow
			label={t(item.label)}
			icon={item.icon}
			href={item.href}
			value={item.href === '/alerts' && activeAlerts.count > 0
				? tf('nav.alertsOpen', { count: activeAlerts.count })
				: undefined}
		/>
	{/each}
</ListSection>
