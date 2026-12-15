<script lang="ts">
	import { resolve } from '$app/paths';
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import ConfigEditor from '#lib/components/ConfigEditor.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { t } from '#lib/i18n/index.svelte.js';
</script>

<svelte:head><title>{t('config.title.bitcoin')} · Mirian</title></svelte:head>

<a class="back callout" href={resolve('/bitcoin')}>
	<ChevronLeft size={18} aria-hidden="true" />{t('nav.bitcoin')}
</a>
<PageHeader title={t('config.title.bitcoin')} />
<ConfigEditor file="bitcoin" />

<style>
	.back {
		display: inline-flex;
		align-items: center;
		gap: 2px;
		color: var(--color-accent);
		text-decoration: none;
		min-height: 44px;
		margin-left: -6px;
	}
</style>
