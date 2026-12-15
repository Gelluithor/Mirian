<script lang="ts">
	import type { Strength } from '#lib/api.js';
	import { t, tDynamic } from '#lib/i18n/index.svelte.js';

	let { strength }: { strength: Strength | null } = $props();

	const level = $derived(strength ? strength.score : -1);
	const tone = $derived(
		!strength ? 'none' : strength.acceptable ? 'good' : strength.score >= 2 ? 'fair' : 'bad'
	);
	const problem = $derived(
		strength?.problem === 'too_short'
			? t('strength.tooShort')
			: strength?.problem === 'too_long'
				? t('strength.tooLong')
				: strength?.problem === 'too_weak'
					? t('strength.tooWeak')
					: null
	);
	const hint = $derived(
		strength?.warning
			? tDynamic(`zxcvbn.${strength.warning}`, '')
			: strength?.suggestions[0]
				? tDynamic(`zxcvbn.${strength.suggestions[0]}`, '')
				: ''
	);
</script>

<div class="meter" aria-live="polite">
	<div
		class="bars {tone}"
		role="meter"
		aria-label={t('strength.label')}
		aria-valuemin={0}
		aria-valuemax={4}
		aria-valuenow={Math.max(level, 0)}
		aria-valuetext={strength ? t(`strength.${strength.score}`) : undefined}
	>
		{#each [0, 1, 2, 3] as i (i)}
			<span class="bar" class:on={level > i || (level === 0 && i === 0 && strength)}></span>
		{/each}
	</div>
	{#if strength}
		<p class="footnote">
			<strong class={tone}>{t(`strength.${strength.score}`)}</strong>
			{#if problem}· {problem}{/if}
			{#if hint}<span class="secondary"> {hint}</span>{/if}
		</p>
	{/if}
</div>

<style>
	.meter {
		display: flex;
		flex-direction: column;
		gap: var(--space-0-5);
		padding: 0 var(--space-0-5);
	}

	.bars {
		display: grid;
		grid-template-columns: repeat(4, 1fr);
		gap: 4px;
	}

	.bar {
		height: 4px;
		border-radius: 2px;
		background: var(--color-fill);
		transition: background-color var(--duration-medium) var(--ease-standard);
	}

	.bad .bar.on {
		background: var(--color-danger-fill);
	}
	.fair .bar.on {
		background: var(--color-warning-fill);
	}
	.good .bar.on {
		background: var(--color-success-fill);
	}

	strong.bad {
		color: var(--color-danger);
	}
	strong.fair {
		color: var(--color-warning);
	}
	strong.good {
		color: var(--color-success);
	}
</style>
