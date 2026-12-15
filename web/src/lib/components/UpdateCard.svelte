<script lang="ts">
	import { onMount } from 'svelte';
	import {
		api,
		errorMessage,
		type InstallJob,
		type ProgramUpdate,
		type Software
	} from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import Sheet from '#lib/components/Sheet.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import StepList from '#lib/components/StepList.svelte';
	import { bitcoinVersion, formatAgo } from '#lib/format.js';
	import { t, tDynamic, tf, tfDynamic } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	/**
	 * Running and latest version of one program, its update (with the same signature
	 * checks as the installation) and the way back to the previous version.
	 */
	let { software }: { software: Software } = $props();

	const name = $derived(software === 'bitcoin' ? 'Bitcoin Core' : 'electrs');
	const show = (version: string) => (software === 'bitcoin' ? bitcoinVersion(version) : version);

	let program = $state<ProgramUpdate | null>(null);
	let checkedAt = $state<number | null>(null);
	let job = $state<InstallJob | null>(null);
	let loadError = $state<string | null>(null);
	let checking = $state(false);
	let starting = $state(false);
	let actionError = $state<string | null>(null);
	let confirmRollback = $state(false);
	let rollingBack = $state(false);
	let rolledBack = $state<string | null>(null);
	const reauth = new Reauth();

	async function load(refresh = false) {
		try {
			const [updates, current] = await Promise.all([api.updates(refresh), api.installJob()]);
			program = updates[software];
			checkedAt = updates.checked_at;
			job = current;
			loadError = null;
		} catch (err) {
			loadError = errorMessage(err);
		}
	}

	onMount(() => {
		void load();
	});

	/** This program's update, if it is the panel's current or last job. */
	const ownJob = $derived(
		job?.kind === 'update' && job.update?.software === software && job.state !== 'idle' ? job : null
	);
	const otherRunning = $derived(job?.state === 'running' && ownJob === null);
	const installed = $derived(program?.managed?.current ?? program?.running ?? null);
	/** Mirian did not install it but may update it where it runs. */
	const external = $derived(
		program && !program.managed && program.external && !program.external.problem
			? program.external
			: null
	);
	const updatable = $derived(Boolean(program?.managed || external));
	const previous = $derived(
		program?.managed
			? (program.managed.versions.filter((v) => v !== program?.managed?.current).at(-1) ?? null)
			: (external?.previous ?? null)
	);

	// Follow a running update.
	$effect(() => {
		if (ownJob?.state !== 'running') return;
		const source = new EventSource('/api/install/events');
		source.addEventListener('job', (event) => {
			const next = JSON.parse((event as MessageEvent<string>).data) as InstallJob;
			job = next;
			if (next.state !== 'running') void load();
		});
		return () => source.close();
	});

	async function check() {
		checking = true;
		await load(true);
		checking = false;
	}

	async function update() {
		starting = true;
		actionError = null;
		rolledBack = null;
		await reauth.run(
			async () => {
				job = await api.startUpdate(software);
			},
			(err) => (actionError = errorMessage(err))
		);
		starting = false;
	}

	async function rollback() {
		const version = previous;
		if (!version) return;
		rollingBack = true;
		actionError = null;
		await reauth.run(
			async () => {
				await api.rollback(software, version);
				confirmRollback = false;
				rolledBack = version;
				job = null;
				await load();
			},
			(err) => {
				confirmRollback = false;
				actionError = errorMessage(err);
			}
		);
		rollingBack = false;
	}

	const jobError = $derived(
		ownJob?.error
			? tDynamic(`install.error.${ownJob.error.code}`, ownJob.error.message || ownJob.error.code)
			: null
	);
</script>

<Card>
	<div class="head">
		<h2 class="title3">{t('updates.title')}</h2>
		{#if program && !ownJob}
			<Button variant="plain" loading={checking} onclick={check}>{t('updates.check')}</Button>
		{/if}
	</div>

	{#if loadError}
		<p class="callout error" role="alert">{loadError}</p>
	{:else if program === null}
		<Skeleton lines={2} />
	{:else}
		<dl class="facts">
			<div>
				<dt class="callout secondary">{t('updates.installed')}</dt>
				<dd class="callout numeric">{installed ? show(installed) : '—'}</dd>
			</div>
			<div>
				<dt class="callout secondary">{t('updates.latest')}</dt>
				<dd class="callout numeric">
					{program.latest ? show(program.latest) : t('updates.unknown')}
					{#if checkedAt}
						<span class="footnote secondary block">
							{tf('updates.checked', { when: formatAgo(checkedAt) })}
						</span>
					{/if}
				</dd>
			</div>
		</dl>

		{#if ownJob}
			<div class="job">
				<p class="headline">
					{#if ownJob.state === 'running'}
						{tf('updates.updating', { version: ownJob.update?.to ?? '' })}
					{:else if ownJob.state === 'done'}
						{tf('updates.done', { version: ownJob.update?.to ?? '' })}
					{:else}
						{t('updates.failed')}
					{/if}
				</p>
				<StepList job={ownJob} />
				{#if ownJob.state === 'failed' && jobError}
					<p class="callout error" role="alert">{jobError}</p>
					{#if ownJob.error && ownJob.error.message && ownJob.error.message !== jobError}
						<details>
							<summary class="footnote">{t('common.details')}</summary>
							<p class="footnote secondary mono">{ownJob.error.message}</p>
						</details>
					{/if}
				{/if}
			</div>
		{/if}

		{#if ownJob?.state !== 'running'}
			{#if program.update_available && program.latest}
				<p class="callout">{tf('updates.available', { version: program.latest })}</p>
				{#if program.managed}
					<p class="footnote secondary">{t(`updates.note.${software}`)}</p>
				{:else if external}
					<p class="footnote secondary">
						{tf('updates.externalNote', { name, exe: external.exe ?? '' })}
						{external.units.length > 0
							? tf('updates.externalRestart', { units: external.units.join(', ') })
							: tf('updates.externalNoUnit', { name })}
					</p>
				{:else if program.external?.problem}
					<p class="footnote secondary">
						{tfDynamic(
							`updates.problem.${program.external.problem}`,
							{ name },
							tf('updates.external', { name })
						)}
					</p>
				{:else}
					<p class="footnote secondary">{tf('updates.external', { name })}</p>
				{/if}
			{:else if program.latest && !ownJob}
				<p class="callout secondary">{t('updates.upToDate')}</p>
			{/if}
			{#if rolledBack}
				<p class="callout" role="status">{tf('updates.rolledBack', { version: rolledBack })}</p>
			{/if}
			{#if otherRunning}
				<p class="footnote secondary">{t('updates.busy')}</p>
			{/if}
			{#if actionError}<p class="callout error" role="alert">{actionError}</p>{/if}

			{#if (program.update_available && updatable && program.latest) || (updatable && previous)}
				<div class="actions">
					{#if updatable && previous}
						<Button
							variant="plain"
							disabled={otherRunning}
							onclick={() => (confirmRollback = true)}
						>
							{tf('updates.rollback', { version: previous })}
						</Button>
					{/if}
					{#if program.update_available && updatable && program.latest}
						<Button loading={starting} disabled={otherRunning} onclick={update}>
							{tf('updates.button', { version: program.latest })}
						</Button>
					{/if}
				</div>
			{/if}
		{/if}
	{/if}
</Card>

<Sheet bind:open={confirmRollback} title={tf('updates.rollbackTitle', { version: previous ?? '' })}>
	<p>{tf('updates.rollbackBody', { name, version: previous ?? '' })}</p>
	{#snippet actions()}
		<Button variant="plain" onclick={() => (confirmRollback = false)}>{t('common.cancel')}</Button>
		<Button variant="destructive" loading={rollingBack} onclick={rollback}>
			{tf('updates.rollback', { version: previous ?? '' })}
		</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		margin-bottom: var(--space-1);
		min-height: 44px;
	}

	.facts {
		margin: 0 0 var(--space-2);
		display: flex;
		flex-direction: column;
	}

	.facts div {
		display: flex;
		justify-content: space-between;
		gap: var(--space-2);
		padding: var(--space-1) 0;
	}

	.facts div + div {
		border-top: 0.5px solid var(--color-separator);
	}

	dd {
		margin: 0;
		text-align: end;
	}

	.block {
		display: block;
	}

	.job {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		margin-bottom: var(--space-2);
	}

	p {
		margin: 0 0 var(--space-1);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		gap: var(--space-1);
		margin-top: var(--space-2);
	}

	.error {
		color: var(--color-danger);
	}

	.mono {
		font-family: var(--font-mono);
		overflow-wrap: anywhere;
	}
</style>
