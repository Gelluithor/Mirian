<script lang="ts">
	import Hammer from '@lucide/svelte/icons/hammer';
	import { t } from '#lib/i18n/index.svelte.js';
	import type { MessageKey } from '#lib/i18n/messages.js';
	import Card from './Card.svelte';
	import EmptyState from './EmptyState.svelte';
	import PageHeader from './PageHeader.svelte';

	let { title, description }: { title: MessageKey; description: MessageKey } = $props();
</script>

<svelte:head><title>{t(title)} · Mirian</title></svelte:head>

<PageHeader title={t(title)} />
<Card>
	<EmptyState icon={Hammer} title={t('placeholder.title')}>{t(description)}</EmptyState>
</Card>
