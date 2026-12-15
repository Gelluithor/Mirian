<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import CircleAlert from '@lucide/svelte/icons/circle-alert';
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import {
		api,
		errorMessage,
		type Detection,
		type InstallChoices,
		type InstallDefaults,
		type InstallIssue,
		type InstallJob,
		type InstallReport,
		type Network
	} from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import InstallProgress from '#lib/components/InstallProgress.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import Toggle from '#lib/components/Toggle.svelte';
	import { widthPercent } from '#lib/actions.js';
	import { formatBytes } from '#lib/format.js';
	import { formatDateTime, formatNumber, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';
	import type { MessageKey } from '#lib/i18n/messages.js';
	import { Reauth } from '#lib/reauth.svelte.js';

	const STEPS = ['detect', 'hardware', 'network', 'storage', 'bitcoin', 'review'] as const;
	type StepName = (typeof STEPS)[number];

	let defaults = $state<InstallDefaults | null>(null);
	let detection = $state<Detection | null>(null);
	let job = $state<InstallJob | null>(null);
	let showWizard = $state(false);
	let loadError = $state<string | null>(null);

	let step = $state(0);
	let network = $state<Network>('main');
	let baseDir = $state('');
	let electrs = $state(true);
	let prune = $state(false);
	let pruneGb = $state('10');
	let minSignatures = $state(3);

	let report = $state<InstallReport | null>(null);
	let checking = $state(false);
	let release = $state<string | null>(null);
	let releaseError = $state<string | null>(null);
	let starting = $state(false);
	let startError = $state<string | null>(null);
	const reauth = new Reauth();

	const networks = [
		{ value: 'main' as const, label: 'Mainnet' },
		{ value: 'testnet4' as const, label: 'Testnet4' },
		{ value: 'signet' as const, label: 'Signet' },
		{ value: 'regtest' as const, label: 'Regtest' }
	];

	const current: StepName = $derived(STEPS[step] ?? 'detect');
	const choices: InstallChoices = $derived({
		network,
		base_dir: baseDir.trim(),
		electrs: electrs && !prune,
		prune_gb: prune ? Math.max(0, Math.floor(Number(pruneGb) || 0)) : null
	});
	const runningNodes = $derived(detection?.bitcoin.filter((c) => c.running) ?? []);

	onMount(() => {
		void (async () => {
			try {
				const [d, j] = await Promise.all([api.installDefaults(), api.installJob()]);
				defaults = d;
				baseDir = d.base_dir;
				minSignatures = d.min_signatures;
				job = j;
				if (j.kind === 'install' && j.state !== 'idle') adoptPlan(j);
			} catch (err) {
				loadError = errorMessage(err);
			}
		})();
		void (async () => {
			try {
				detection = await api.detect();
			} catch {
				detection = { bitcoin: [], electrs: [] };
			}
		})();
	});

	/** Fills the wizard with the plan of an earlier run (to retry it). */
	function adoptPlan(j: InstallJob) {
		if (!j.plan) return;
		network = j.plan.network;
		baseDir = j.plan.base_dir;
		electrs = j.plan.electrs;
		prune = j.plan.prune_gb !== null;
		pruneGb = String(j.plan.prune_gb ?? 10);
		minSignatures = j.plan.min_signatures;
	}

	// Follow a running installation.
	$effect(() => {
		if (job?.state !== 'running' || job.kind !== 'install') return;
		const source = new EventSource('/api/install/events');
		source.addEventListener('job', (event) => {
			job = JSON.parse((event as MessageEvent<string>).data) as InstallJob;
		});
		return () => source.close();
	});

	// Re-check the machine whenever a choice that matters changes.
	$effect(() => {
		const c = choices;
		if (!c.base_dir.startsWith('/')) {
			report = null;
			return;
		}
		checking = true;
		const timer = setTimeout(() => {
			void (async () => {
				try {
					report = await api.installCheck(c);
				} catch {
					report = null;
				} finally {
					checking = false;
				}
			})();
		}, 350);
		return () => clearTimeout(timer);
	});

	// Look up the release when the Bitcoin Core step is reached.
	$effect(() => {
		if (current !== 'bitcoin' || release !== null) return;
		releaseError = null;
		void (async () => {
			try {
				release = (await api.installRelease()).version;
			} catch (err) {
				releaseError = errorMessage(err);
			}
		})();
	});

	const HARDWARE_ISSUES = ['arch_unsupported', 'low_memory'];
	const NETWORK_ISSUES = ['prune_with_electrs', 'prune_too_small'];

	function issuesFor(name: StepName): InstallIssue[] {
		const all = report?.issues ?? [];
		if (name === 'hardware') return all.filter((i) => HARDWARE_ISSUES.includes(i.code));
		if (name === 'network') return all.filter((i) => NETWORK_ISSUES.includes(i.code));
		if (name === 'storage')
			return all.filter((i) => ![...HARDWARE_ISSUES, ...NETWORK_ISSUES].includes(i.code));
		if (name === 'review') return all;
		return [];
	}

	const blocked = $derived.by(() => {
		if (current === 'detect') return false;
		if (current === 'bitcoin') return release === null;
		if (current === 'storage' || current === 'review') {
			if (report === null || checking) return true;
		}
		const upTo = STEPS.slice(1, step + 1);
		return upTo.some((name) => issuesFor(name).some((i) => i.severity === 'error'));
	});

	function issueText(issue: InstallIssue): string {
		const text = tDynamic(`install.issue.${issue.code}`, issue.code);
		return issue.message ? `${text} ${issue.message}` : text;
	}

	function diskKind(kind: string): string {
		return tDynamic(`install.disk.${kind}`, kind);
	}

	const stepTitle = (name: StepName) => t(`install.step.${name}` as MessageKey);

	async function start() {
		startError = null;
		starting = true;
		await reauth.run(
			async () => {
				job = await api.startInstall({ ...choices, min_signatures: minSignatures });
				showWizard = false;
			},
			(err) => {
				startError = errorMessage(err);
			}
		);
		starting = false;
	}

	function backToWizard() {
		if (job) adoptPlan(job);
		step = STEPS.indexOf('review');
		showWizard = true;
	}

	const date = (unix: number) => formatDateTime(new Date(unix * 1000), { dateStyle: 'medium' });
	// An update runs on the program's own page, not here.
	const showProgress = $derived(
		job !== null && job.kind === 'install' && job.state !== 'idle' && !showWizard
	);
</script>

<svelte:head><title>{t('install.title')} · Mirian</title></svelte:head>

<PageHeader title={t('install.title')} />

{#if loadError}
	<Card><p class="callout error" role="alert">{loadError}</p></Card>
{:else if defaults === null || job === null}
	<Card><Skeleton lines={4} /></Card>
{:else if showProgress}
	<div class="stack">
		<InstallProgress {job} onback={backToWizard} />
	</div>
{:else}
	<div class="stack">
		{#if step === 0}
			<p class="callout secondary intro">{t('install.intro')}</p>
		{/if}
		{#if !defaults.helper}
			<Card class="notice">
				<div class="notice-body">
					<CircleAlert size={20} aria-hidden="true" />
					<p class="callout">{t('install.helperMissing')}</p>
				</div>
			</Card>
		{/if}
		{#if defaults.connected && step === 0}
			<Card class="notice">
				<div class="notice-body">
					<TriangleAlert size={20} aria-hidden="true" />
					<p class="callout">{t('install.connected')}</p>
				</div>
			</Card>
		{/if}

		<nav class="stepper" aria-label={t('install.title')}>
			<p class="footnote secondary">
				{tf('install.stepOf', { step: step + 1, count: STEPS.length })}
			</p>
			<ol>
				{#each STEPS as name, index (name)}
					<li
						class:done={index < step}
						class:current={index === step}
						aria-current={index === step ? 'step' : undefined}
					>
						<span class="visually-hidden">{stepTitle(name)}</span>
					</li>
				{/each}
			</ol>
		</nav>

		<Card>
			<h2 class="title3 step-title">{stepTitle(current)}</h2>

			{#if current === 'detect'}
				{#if detection === null}
					<Skeleton lines={2} />
				{:else if runningNodes.length > 0}
					<p class="callout">{t('install.detect.found')}</p>
					<ul class="plain">
						{#each runningNodes as node (`${node.datadir}-${node.network}`)}
							<li class="callout mono">{node.datadir} · {node.network}</li>
						{/each}
					</ul>
				{:else}
					<p class="callout secondary">{t('install.detect.none')}</p>
				{/if}
			{:else if current === 'hardware'}
				{#if report === null}
					<Skeleton lines={4} />
				{:else}
					<dl class="facts">
						<div>
							<dt>{t('install.hw.os')}</dt>
							<dd>{report.os ?? '–'}</dd>
						</div>
						<div>
							<dt>{t('install.hw.arch')}</dt>
							<dd>{report.arch}</dd>
						</div>
						<div>
							<dt>{t('install.hw.cpus')}</dt>
							<dd>{formatNumber(report.cpus)}</dd>
						</div>
						<div>
							<dt>{t('install.hw.memory')}</dt>
							<dd>{formatBytes(report.memory_bytes)}</dd>
						</div>
						<div>
							<dt>{t('install.hw.chain')}</dt>
							<dd>
								{tf('install.hw.chainValue', {
									size: formatBytes(report.chain.bytes),
									growth: formatBytes(report.chain.growth_per_year)
								})}
								<span class="footnote secondary block">
									{tf(report.chain.online ? 'install.hw.chainOnline' : 'install.hw.chainEstimate', {
										date: date(report.chain.as_of)
									})}
								</span>
							</dd>
						</div>
					</dl>
				{/if}
			{:else if current === 'network'}
				<div class="field">
					<SegmentedControl
						options={networks}
						bind:value={network}
						label={t('install.review.network')}
					/>
					<p class="footnote secondary">{t(`install.network.${network}` as MessageKey)}</p>
				</div>
				<div class="toggles">
					<Toggle
						bind:checked={electrs}
						disabled={prune}
						label={t('install.electrs.label')}
						hint={tf('install.electrs.hint', { minutes: report?.electrs_build_minutes ?? '–' })}
					/>
					<Toggle
						bind:checked={prune}
						label={t('install.prune.label')}
						hint={t('install.prune.hint')}
					/>
					{#if prune}
						<TextField label={t('install.prune.size')} bind:value={pruneGb} inputmode="numeric" />
					{/if}
				</div>
			{:else if current === 'storage'}
				<TextField
					label={t('install.review.dir')}
					bind:value={baseDir}
					hint={t('install.storage.hint')}
					autocomplete="off"
					spellcheck={false}
				/>
				<div class="space" aria-live="polite">
					{#if checking || report === null}
						<p class="footnote secondary">{t('install.storage.checking')}</p>
					{:else}
						{#if report.disk}
							<p class="callout">
								{tf('install.storage.free', {
									free: formatBytes(report.disk.available),
									total: formatBytes(report.disk.total),
									kind: diskKind(report.disk.kind)
								})}
							</p>
							{#if report.disk.total > 0}
								<div
									class="meter"
									role="img"
									aria-label={tf('install.storage.needs', {
										total: formatBytes(report.needs.total_bytes)
									})}
								>
									<span
										class="used"
										use:widthPercent={((report.disk.total - report.disk.available) /
											report.disk.total) *
											100}
									></span>
									<span
										class="need"
										class:over={report.needs.total_bytes > report.disk.available}
										use:widthPercent={(report.needs.total_bytes / report.disk.total) * 100}
									></span>
								</div>
							{/if}
						{/if}
						<p class="footnote secondary">
							{report.needs.electrs_bytes > 0
								? tf('install.storage.needsSplit', {
										total: formatBytes(report.needs.total_bytes),
										bitcoin: formatBytes(report.needs.bitcoin_bytes),
										electrs: formatBytes(report.needs.electrs_bytes)
									})
								: tf('install.storage.needs', { total: formatBytes(report.needs.total_bytes) })}
						</p>
					{/if}
				</div>
			{:else if current === 'bitcoin'}
				{#if releaseError}
					<p class="callout error" role="alert">
						{tf('install.bitcoin.releaseError', { error: releaseError })}
					</p>
				{:else if release === null}
					<p class="footnote secondary">{t('install.bitcoin.loading')}</p>
				{:else}
					<p class="headline">{tf('install.bitcoin.version', { version: release })}</p>
				{/if}
				<div class="verify">
					<ShieldCheck size={20} aria-hidden="true" />
					<p class="callout secondary">{t('install.bitcoin.verify')}</p>
				</div>
				<div class="stepper-field">
					<div>
						<p class="body">{t('install.bitcoin.signatures')}</p>
						<p class="footnote secondary">{t('install.bitcoin.signaturesHint')}</p>
					</div>
					<div class="counter" role="group" aria-label={t('install.bitcoin.signatures')}>
						<button
							type="button"
							aria-label="−"
							disabled={minSignatures <= 1}
							onclick={() => (minSignatures = Math.max(1, minSignatures - 1))}
						>
							−
						</button>
						<output aria-live="polite">{minSignatures}</output>
						<button
							type="button"
							aria-label="+"
							disabled={minSignatures >= defaults.max_signatures}
							onclick={() =>
								(minSignatures = Math.min(defaults?.max_signatures ?? 10, minSignatures + 1))}
						>
							+
						</button>
					</div>
				</div>
			{:else if current === 'review'}
				<dl class="facts">
					<div>
						<dt>{t('install.review.network')}</dt>
						<dd>{networks.find((n) => n.value === network)?.label}</dd>
					</div>
					<div>
						<dt>{t('install.review.dir')}</dt>
						<dd class="mono">{choices.base_dir}</dd>
					</div>
					<div>
						<dt>{t('install.review.bitcoin')}</dt>
						<dd>
							{release ?? '–'} · {tf('install.review.signatures', { count: minSignatures })}
						</dd>
					</div>
					<div>
						<dt>{t('install.review.electrs')}</dt>
						<dd>
							{choices.electrs
								? tf('install.review.electrsValue', {
										version: defaults.electrs_version,
										minutes: report?.electrs_build_minutes ?? '–'
									})
								: t('install.review.off')}
						</dd>
					</div>
					<div>
						<dt>{t('install.review.prune')}</dt>
						<dd>
							{choices.prune_gb !== null
								? tf('install.review.pruneValue', { size: choices.prune_gb })
								: t('install.review.off')}
						</dd>
					</div>
					{#if report}
						<div>
							<dt>{t('install.review.space')}</dt>
							<dd>{formatBytes(report.needs.total_bytes)}</dd>
						</div>
					{/if}
				</dl>
				<p class="footnote secondary note">{t('install.review.note')}</p>
				{#if startError}<p class="callout error" role="alert">{startError}</p>{/if}
			{/if}

			{#if current !== 'review' && current !== 'detect'}
				{@const issues = issuesFor(current)}
				{#if issues.length > 0}
					<ul class="issues">
						{#each issues as issue (issue.code)}
							<li class={issue.severity}>
								{#if issue.severity === 'error'}
									<CircleAlert size={18} aria-hidden="true" />
								{:else}
									<TriangleAlert size={18} aria-hidden="true" />
								{/if}
								<span class="callout">{issueText(issue)}</span>
							</li>
						{/each}
					</ul>
				{/if}
			{/if}

			<div class="actions">
				{#if step > 0}
					<Button variant="plain" onclick={() => (step -= 1)}>{t('install.back')}</Button>
				{/if}
				{#if current === 'review'}
					<Button
						loading={starting}
						disabled={blocked || !defaults.helper}
						onclick={() => void start()}
					>
						{t('install.review.start')}
					</Button>
				{:else}
					<Button
						variant={current === 'detect' && runningNodes.length > 0 ? 'tinted' : 'filled'}
						disabled={blocked}
						onclick={() => (step += 1)}
					>
						{current === 'detect' && runningNodes.length > 0
							? t('install.detect.installAnyway')
							: t('install.next')}
					</Button>
					{#if current === 'detect' && runningNodes.length > 0}
						<a class="button-link" href={resolve('/settings/node')}>
							{t('install.detect.connect')}
						</a>
					{/if}
				{/if}
			</div>
		</Card>
	</div>
{/if}

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.stack {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-width: 720px;
	}

	.intro {
		margin: 0;
	}

	.step-title {
		margin-bottom: var(--space-2);
	}

	.stepper {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}

	.stepper p {
		margin: 0;
	}

	.stepper ol {
		list-style: none;
		display: flex;
		gap: 6px;
		margin: 0;
		padding: 0;
	}

	.stepper li {
		width: 24px;
		height: 6px;
		border-radius: var(--radius-full);
		background: var(--color-fill);
	}

	.stepper li.done {
		background: color-mix(in srgb, var(--color-accent-fill) 45%, transparent);
	}

	.stepper li.current {
		background: var(--color-accent-fill);
	}

	.visually-hidden {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
		white-space: nowrap;
	}

	.plain {
		list-style: none;
		margin: var(--space-1) 0 0;
		padding: 0;
	}

	.facts {
		margin: 0;
		display: flex;
		flex-direction: column;
	}

	.facts div {
		display: flex;
		justify-content: space-between;
		gap: var(--space-2);
		padding: 12px 0;
		border-bottom: 0.5px solid var(--color-separator);
	}

	.facts div:last-child {
		border-bottom: none;
	}

	.facts dt {
		color: var(--color-label-secondary);
		flex: none;
	}

	.facts dd {
		margin: 0;
		text-align: right;
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.block {
		display: block;
	}

	.field,
	.toggles {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.toggles {
		margin-top: var(--space-3);
		gap: var(--space-2);
	}

	.space {
		margin-top: var(--space-2);
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.meter {
		position: relative;
		height: 8px;
		border-radius: var(--radius-full);
		background: var(--color-fill);
		overflow: hidden;
		display: flex;
	}

	.meter .used {
		background: var(--color-label-tertiary);
	}

	.meter .need {
		background: var(--color-accent-fill);
	}

	.meter .need.over {
		background: var(--color-danger-fill);
	}

	.verify {
		display: flex;
		gap: var(--space-1);
		align-items: flex-start;
		margin: var(--space-2) 0;
		color: var(--color-success);
	}

	.verify p {
		margin: 0;
	}

	.stepper-field {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}

	.stepper-field p {
		margin: 0;
	}

	.counter {
		display: inline-flex;
		align-items: center;
		border-radius: var(--radius-sm);
		background: var(--color-fill-secondary);
		flex: none;
	}

	.counter button {
		width: 44px;
		height: 36px;
		border: none;
		background: none;
		color: var(--color-accent);
		font-size: 20px;
		cursor: pointer;
	}

	.counter button:disabled {
		color: var(--color-label-tertiary);
		cursor: default;
	}

	.counter output {
		min-width: 28px;
		text-align: center;
		font-variant-numeric: tabular-nums;
		font-weight: 600;
	}

	.note {
		margin-top: var(--space-2);
	}

	.issues {
		list-style: none;
		margin: var(--space-2) 0 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.issues li {
		display: flex;
		gap: var(--space-1);
		align-items: flex-start;
	}

	.issues .error {
		color: var(--color-danger);
	}

	.issues .warning {
		color: var(--color-warning);
	}

	.issues .callout {
		color: var(--color-label);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		justify-content: flex-end;
		gap: var(--space-1);
		margin-top: var(--space-3);
	}

	.button-link {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
		padding: 0 var(--space-2);
		border-radius: var(--radius-md);
		background: var(--color-accent-fill);
		color: var(--color-on-accent);
		font-weight: 600;
		text-decoration: none;
	}

	.mono {
		font-family: var(--font-mono);
	}

	.error {
		color: var(--color-danger);
	}

	:global(.notice) .notice-body {
		display: flex;
		gap: var(--space-1);
		align-items: flex-start;
		color: var(--color-warning);
	}

	.notice-body p {
		margin: 0;
		color: var(--color-label);
	}
</style>
