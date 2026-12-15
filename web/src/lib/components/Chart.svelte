<script lang="ts">
	import uPlot from 'uplot';
	import 'uplot/dist/uPlot.min.css';
	import type { History, SeriesName } from '#lib/api.js';
	import { formatDateTime, t } from '#lib/i18n/index.svelte.js';
	import { theme } from '#lib/theme.svelte.js';
	import Card from './Card.svelte';
	import Skeleton from './Skeleton.svelte';

	export interface ChartSeries {
		key: SeriesName;
		label: string;
		color: 'accent' | 'info' | 'success' | 'label-secondary';
	}

	let {
		title,
		history,
		series,
		format
	}: {
		title: string;
		history: History | null;
		series: ChartSeries[];
		format: (value: number) => string;
	} = $props();

	let container: HTMLDivElement | undefined = $state();
	let hovered = $state<number | null>(null);

	const hasData = $derived(
		history !== null &&
			history.timestamps.length > 1 &&
			series.some((s) => history.series[s.key]?.some((v) => v !== null))
	);
	const index = $derived(
		history === null ? null : (hovered ?? Math.max(0, history.timestamps.length - 1))
	);

	function valueAt(key: SeriesName, i: number | null): number | null {
		if (history === null || i === null) return null;
		return history.series[key]?.[i] ?? null;
	}

	/** Blanks a tick label equal to the previous one (short ranges, flat values). */
	function unique(labels: string[]): string[] {
		return labels.map((label, i) => (i > 0 && label === labels[i - 1] ? '' : label));
	}

	function cssVar(name: string): string {
		return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
	}

	$effect(() => {
		if (!container || !history || !hasData) return;
		void theme.resolved; // redraw with the new palette when the theme changes
		const el = container;
		const data = history;
		const spansDays = data.resolution >= 600;
		const font = `11px ${cssVar('--font-sans') || 'system-ui'}`;
		const axisColor = cssVar('--color-label-secondary');
		const gridColor = cssVar('--color-separator');
		const opts: uPlot.Options = {
			width: el.clientWidth,
			height: 160,
			padding: [8, 20, 0, 0],
			legend: { show: false },
			cursor: { drag: { x: false, y: false }, points: { size: 7 } },
			scales: { x: { time: true } },
			axes: [
				{
					stroke: axisColor,
					font,
					grid: { show: false },
					ticks: { show: false },
					values: (_u, splits) =>
						unique(
							splits.map((s) =>
								formatDateTime(
									new Date(s * 1000),
									spansDays ? { day: 'numeric', month: 'numeric' } : { timeStyle: 'short' }
								)
							)
						)
				},
				{
					stroke: axisColor,
					font,
					size: 64,
					grid: { stroke: gridColor, width: 1 },
					ticks: { show: false },
					values: (_u, splits) => unique(splits.map((v) => format(v)))
				}
			],
			series: [
				{},
				...series.map((s) => ({
					label: s.label,
					stroke: cssVar(`--color-${s.color}`),
					width: 2,
					points: { show: false }
				}))
			],
			hooks: {
				setCursor: [
					(u: uPlot) => {
						hovered = u.cursor.idx ?? null;
					}
				]
			}
		};
		const plot = new uPlot(
			opts,
			[data.timestamps, ...series.map((s) => data.series[s.key] ?? [])] as uPlot.AlignedData,
			el
		);
		const resize = new ResizeObserver(() => {
			plot.setSize({ width: el.clientWidth, height: 160 });
		});
		resize.observe(el);
		return () => {
			resize.disconnect();
			plot.destroy();
		};
	});

	const summary = $derived(
		series
			.map((s) => {
				const v = valueAt(s.key, index);
				return `${s.label}: ${v === null ? '–' : format(v)}`;
			})
			.join(', ')
	);
</script>

<Card>
	<div class="chart">
		<div class="head">
			<h3 class="subheadline">{title}</h3>
			{#if hasData && history && index !== null}
				<span class="caption secondary numeric">
					{formatDateTime(new Date((history.timestamps[index] ?? 0) * 1000))}
				</span>
			{/if}
		</div>
		{#if history === null}
			<Skeleton width="full" />
		{:else if !hasData}
			<p class="footnote secondary empty">{t('chart.empty')}</p>
		{:else}
			<ul class="legend">
				{#each series as s (s.key)}
					{@const v = valueAt(s.key, index)}
					<li>
						<span class="swatch {s.color}" aria-hidden="true"></span>
						<span class="footnote secondary">{s.label}</span>
						<span class="footnote numeric">{v === null ? '–' : format(v)}</span>
					</li>
				{/each}
			</ul>
			<div class="plot" bind:this={container} role="img" aria-label={`${title}: ${summary}`}></div>
		{/if}
	</div>
</Card>

<style>
	.chart {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
	}

	.head {
		display: flex;
		justify-content: space-between;
		align-items: baseline;
		gap: var(--space-1);
	}

	h3 {
		font-weight: 600;
	}

	.legend {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-0-5) var(--space-2);
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.legend li {
		display: flex;
		align-items: center;
		gap: var(--space-0-5);
	}

	.swatch {
		width: 10px;
		height: 3px;
		border-radius: 2px;
	}

	.swatch.accent {
		background: var(--color-accent);
	}
	.swatch.info {
		background: var(--color-info);
	}
	.swatch.success {
		background: var(--color-success);
	}
	.swatch.label-secondary {
		background: var(--color-label-secondary);
	}

	.plot {
		width: 100%;
		min-height: 160px;
	}

	.empty {
		min-height: 160px;
		display: grid;
		place-items: center;
		text-align: center;
	}

	.plot :global(.u-over),
	.plot :global(.u-under) {
		border-radius: var(--radius-small, 6px);
	}
</style>
