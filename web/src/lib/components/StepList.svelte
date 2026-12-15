<script lang="ts">
	import Check from '@lucide/svelte/icons/check';
	import Circle from '@lucide/svelte/icons/circle';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import Minus from '@lucide/svelte/icons/minus';
	import X from '@lucide/svelte/icons/x';
	import type { InstallJob, InstallStep } from '#lib/api.js';
	import { formatBytes } from '#lib/format.js';
	import { tDynamic, tf } from '#lib/i18n/index.svelte.js';

	/** The steps of an installation or update, with progress for the running one. */
	let { job }: { job: InstallJob } = $props();

	const visibleSteps = $derived(job.steps.filter((s) => s.state !== 'skipped'));

	function stepLabel(step: InstallStep): string {
		return tDynamic(`install.progress.${step.id}`, step.id);
	}

	function stepDetail(step: InstallStep): string | null {
		if (
			(step.id === 'install_bitcoin' || step.id === 'replace_bitcoin') &&
			step.state === 'done' &&
			job.signers.length > 0
		) {
			return tf('install.progress.signers', {
				count: job.signers.length,
				names: job.signers.map((s) => s.name).join(', ')
			});
		}
		if (step.state !== 'running') return null;
		if ((step.id === 'build_electrs' || step.id === 'replace_electrs') && step.total > 0) {
			return tf('install.progress.crates', { done: step.done, total: step.total });
		}
		if (step.id.startsWith('download') && step.total > 0) {
			return tf('install.progress.bytes', {
				done: formatBytes(step.done),
				total: formatBytes(step.total)
			});
		}
		return step.detail;
	}

	function fraction(step: InstallStep): number | null {
		if (step.state !== 'running' || step.total <= 0) return null;
		return Math.min(1, step.done / step.total);
	}
</script>

<ol class="steps" aria-live="polite">
	{#each visibleSteps as step (step.id)}
		{@const detail = stepDetail(step)}
		{@const part = fraction(step)}
		<li class="step {step.state}">
			<span class="icon" aria-hidden="true">
				{#if step.state === 'done'}
					<Check size={16} />
				{:else if step.state === 'running'}
					<LoaderCircle size={16} class="spin" />
				{:else if step.state === 'failed'}
					<X size={16} />
				{:else if step.state === 'skipped'}
					<Minus size={16} />
				{:else}
					<Circle size={10} />
				{/if}
			</span>
			<div class="step-text">
				<span class="callout">{stepLabel(step)}</span>
				{#if detail}<span class="footnote secondary detail">{detail}</span>{/if}
				{#if part !== null}
					<progress max="1" value={part} aria-label={stepLabel(step)}></progress>
				{/if}
			</div>
		</li>
	{/each}
</ol>

<style>
	.steps {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.step {
		display: flex;
		gap: var(--space-1);
		align-items: flex-start;
	}

	.icon {
		flex: none;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: 24px;
		height: 24px;
		border-radius: var(--radius-full);
		background: var(--color-fill-secondary);
		color: var(--color-label-tertiary);
	}

	.done .icon {
		background: color-mix(in srgb, var(--color-success-fill) 18%, transparent);
		color: var(--color-success);
	}

	.running .icon {
		background: var(--color-accent-tint);
		color: var(--color-accent);
	}

	.failed .icon {
		background: color-mix(in srgb, var(--color-danger-fill) 18%, transparent);
		color: var(--color-danger);
	}

	.pending .callout,
	.skipped .callout {
		color: var(--color-label-secondary);
	}

	.step-text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
		flex: 1;
		padding-top: 2px;
	}

	.detail {
		overflow-wrap: anywhere;
	}

	progress {
		width: 100%;
		height: 6px;
		margin-top: 4px;
		appearance: none;
		border: none;
		border-radius: var(--radius-full);
		background: var(--color-fill);
		overflow: hidden;
	}

	progress::-webkit-progress-bar {
		background: var(--color-fill);
	}

	progress::-webkit-progress-value {
		background: var(--color-accent-fill);
		border-radius: var(--radius-full);
	}

	progress::-moz-progress-bar {
		background: var(--color-accent-fill);
	}

	:global(.spin) {
		animation: spin 1s linear infinite;
	}

	@keyframes spin {
		to {
			transform: rotate(360deg);
		}
	}

	@media (prefers-reduced-motion: reduce) {
		:global(.spin) {
			animation: none;
		}
	}
</style>
