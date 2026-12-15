<script lang="ts">
	import { formatNumber } from '#lib/i18n/index.svelte.js';

	/** Progress from 0 to 1, or null while unknown. */
	let { progress, label }: { progress: number | null; label: string } = $props();

	const radius = 52;
	const circumference = 2 * Math.PI * radius;
	const clamped = $derived(progress === null ? 0 : Math.min(1, Math.max(0, progress)));
	const offset = $derived(circumference * (1 - clamped));
	const text = $derived(
		progress === null
			? '–'
			: formatNumber(clamped, { style: 'percent', maximumFractionDigits: clamped < 1 ? 1 : 0 })
	);
</script>

<div
	class="ring"
	role="progressbar"
	aria-label={label}
	aria-valuemin={0}
	aria-valuemax={100}
	aria-valuenow={progress === null ? undefined : Math.round(clamped * 100)}
>
	<svg viewBox="0 0 120 120" aria-hidden="true">
		<circle class="track" cx="60" cy="60" r={radius} />
		<circle
			class="progress"
			class:unknown={progress === null}
			cx="60"
			cy="60"
			r={radius}
			stroke-dasharray={circumference}
			stroke-dashoffset={offset}
		/>
	</svg>
	<span class="value title2 numeric">{text}</span>
</div>

<style>
	.ring {
		position: relative;
		width: 132px;
		height: 132px;
		flex-shrink: 0;
	}

	svg {
		width: 100%;
		height: 100%;
		transform: rotate(-90deg);
	}

	circle {
		fill: none;
		stroke-width: 12;
	}

	.track {
		stroke: var(--color-fill);
	}

	.progress {
		stroke: var(--color-accent-fill);
		stroke-linecap: round;
		transition: stroke-dashoffset var(--duration-slow) var(--ease-spring);
	}

	.progress.unknown {
		stroke: transparent;
	}

	.value {
		position: absolute;
		inset: 0;
		display: grid;
		place-items: center;
	}
</style>
