<script lang="ts">
	import { onMount } from 'svelte';
	import CircleAlert from '@lucide/svelte/icons/circle-alert';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import {
		api,
		errorMessage,
		type ConfigCheck,
		type ConfigFileName,
		type ConfigProblem,
		type ConfigVersion,
		type ConfigView
	} from '#lib/api.js';
	import { formatAgo } from '#lib/format.js';
	import { t, tDynamic, tf, tfDynamic } from '#lib/i18n/index.svelte.js';
	import { Reauth } from '#lib/reauth.svelte.js';
	import Button from './Button.svelte';
	import Card from './Card.svelte';
	import ReauthSheet from './ReauthSheet.svelte';
	import Sheet from './Sheet.svelte';
	import Skeleton from './Skeleton.svelte';

	/** Editor for bitcoin.conf or electrs config.toml with checks and a diff before saving. */
	let { file }: { file: ConfigFileName } = $props();

	let view = $state<ConfigView | null>(null);
	let loadError = $state<string | null>(null);
	let content = $state('');
	let check = $state<ConfigCheck | null>(null);
	let versions = $state<ConfigVersion[]>([]);
	let reviewOpen = $state(false);
	let restart = $state(true);
	let saving = $state(false);
	let saveError = $state<string | null>(null);
	let notice = $state<string | null>(null);
	let textarea: HTMLTextAreaElement | undefined = $state();
	let gutter: HTMLElement | undefined = $state();
	const reauth = new Reauth();

	const changed = $derived(view !== null && content !== view.content);
	const problems = $derived<ConfigProblem[]>(check?.problems ?? view?.problems ?? []);
	const errors = $derived(problems.filter((p) => p.severity === 'error'));
	const lineCount = $derived(Math.max(1, content.split('\n').length));
	const readOnly = $derived(view?.writer === 'none');
	const serviceName = $derived(file === 'bitcoin' ? 'Bitcoin Core' : 'electrs');
	const fileName = $derived(file === 'bitcoin' ? 'bitcoin.conf' : 'config.toml');
	const changedLines = $derived(
		(check?.diff ?? []).flat().filter((line) => line.kind !== 'equal').length
	);

	async function load() {
		try {
			view = await api.config(file);
			content = view.content;
			check = null;
			loadError = null;
			versions = await api.configVersions(file);
		} catch (err) {
			loadError = errorMessage(err);
		}
	}

	onMount(() => void load());

	// Check the text shortly after typing stops.
	let timer: ReturnType<typeof setTimeout> | undefined;
	$effect(() => {
		const text = content;
		if (!view) return;
		clearTimeout(timer);
		if (text === view.content) {
			check = null;
			return;
		}
		timer = setTimeout(() => void recheck(text), 350);
		return () => clearTimeout(timer);
	});

	async function recheck(text: string) {
		try {
			check = await api.checkConfig(file, text);
		} catch {
			// Saving reports the error.
		}
	}

	function syncGutter() {
		if (gutter && textarea) gutter.scrollTop = textarea.scrollTop;
	}

	function goToLine(line: number | null) {
		if (!textarea || line === null) return;
		const lines = content.split('\n');
		const start = lines.slice(0, line - 1).reduce((n, l) => n + l.length + 1, 0);
		textarea.focus();
		textarea.setSelectionRange(start, start + (lines[line - 1]?.length ?? 0));
		const lineHeight = parseFloat(getComputedStyle(textarea).lineHeight) || 20;
		textarea.scrollTop = Math.max(0, (line - 4) * lineHeight);
		syncGutter();
	}

	function problemText(problem: ConfigProblem): string {
		return tfDynamic(
			`config.problem.${problem.code}`,
			{ key: problem.key ?? '', value: problem.value ?? '' },
			problem.code
		);
	}

	async function review() {
		saveError = null;
		try {
			check = await api.checkConfig(file, content);
			reviewOpen = true;
		} catch (err) {
			saveError = errorMessage(err);
		}
	}

	async function save() {
		if (!view) return;
		const current = view;
		saving = true;
		saveError = null;
		await reauth.run(
			async () => {
				const result = await api.saveConfig(file, content, current.hash, restart);
				reviewOpen = false;
				if (result.restarted === false) {
					notice = tf('config.savedRestartFailed', { error: result.restart_error ?? '' });
				} else {
					notice = result.restarted
						? tf('config.savedRestarted', { name: serviceName })
						: t('config.saved');
				}
				await load();
			},
			(err) => (saveError = errorMessage(err))
		);
		saving = false;
	}

	async function loadVersion(id: number) {
		try {
			const version = await api.configVersion(file, id);
			content = version.content;
			notice = t('config.versionLoaded');
		} catch (err) {
			notice = errorMessage(err);
		}
	}

	/** electrs listens on loopback by default; wallets elsewhere on the network need 0.0.0.0. */
	const electrumLine = $derived(
		file === 'electrs'
			? content.split('\n').findIndex((l) => /^\s*electrum_rpc_addr\s*=/.test(l))
			: -1
	);
	const lanOpen = $derived(
		electrumLine >= 0 && /=\s*"0\.0\.0\.0:/.test(content.split('\n')[electrumLine] ?? '')
	);

	function openToNetwork() {
		const lines = content.split('\n');
		const port = /:(\d+)"/.exec(lines[electrumLine] ?? '')?.[1] ?? '50001';
		const line = `electrum_rpc_addr = "0.0.0.0:${port}"`;
		if (electrumLine >= 0) lines[electrumLine] = line;
		else lines.splice(lines[lines.length - 1] === '' ? lines.length - 1 : lines.length, 0, line);
		content = lines.join('\n');
	}
</script>

{#if loadError}
	<Card><p class="callout secondary">{loadError}</p></Card>
{:else if view === null}
	<Card><Skeleton lines={8} /></Card>
{:else}
	<div class="meta footnote secondary">
		<span class="path">{view.path ?? t('config.noPath')}</span>
		<span>·</span>
		<span>{t(`config.writer.${view.writer}`)}</span>
	</div>
	{#if readOnly}
		<p class="callout notice warn">{t('config.readOnlyHint')}</p>
	{/if}
	{#if !view.exists && view.path}
		<p class="callout notice">{t('config.missingFile')}</p>
	{/if}
	{#if notice}
		<p class="callout notice" role="status">{notice}</p>
	{/if}

	<Card padded={false}>
		<div class="editor">
			<pre class="gutter" bind:this={gutter} aria-hidden="true">{Array.from(
					{ length: lineCount },
					(_, i) => i + 1
				).join('\n')}</pre>
			<textarea
				bind:this={textarea}
				bind:value={content}
				onscroll={syncGutter}
				spellcheck="false"
				autocapitalize="off"
				autocomplete="off"
				wrap="off"
				readonly={readOnly}
				aria-label={tf('config.editorLabel', { file: fileName })}></textarea>
		</div>
	</Card>

	{#if problems.length > 0}
		<ul class="problems" aria-label={t('config.problems')}>
			{#each problems as problem, index (index)}
				<li>
					<button
						type="button"
						class="problem {problem.severity}"
						onclick={() => goToLine(problem.line)}
					>
						{#if problem.severity === 'error'}
							<CircleAlert size={16} aria-hidden="true" />
						{:else}
							<TriangleAlert size={16} aria-hidden="true" />
						{/if}
						<span class="callout">
							{#if problem.line !== null}<span class="line-ref">
									{tf('config.line', { line: problem.line })}
								</span>{/if}
							{problemText(problem)}
						</span>
					</button>
				</li>
			{/each}
		</ul>
	{/if}

	<div class="actions">
		{#if file === 'electrs' && !lanOpen && !readOnly}
			<Button variant="plain" onclick={openToNetwork}>{t('config.openToNetwork')}</Button>
		{/if}
		<span class="spacer"></span>
		{#if changed}
			<Button variant="plain" onclick={() => (content = view?.content ?? '')}>
				{t('config.discard')}
			</Button>
		{/if}
		<Button disabled={!changed || readOnly || errors.length > 0} onclick={review}>
			{t('config.review')}
		</Button>
	</div>
	{#if saveError && !reviewOpen}<p class="footnote error" role="alert">{saveError}</p>{/if}

	{#if versions.length > 0}
		<h2 class="title3 section-title">{t('config.versions')}</h2>
		<Card padded={false}>
			<ul class="versions">
				{#each versions as version (version.id)}
					<li>
						<span class="callout">
							{formatAgo(version.saved_at)}
							<span class="secondary">· {version.actor ?? '—'}</span>
						</span>
						<Button variant="plain" onclick={() => loadVersion(version.id)}>
							{t('config.loadVersion')}
						</Button>
					</li>
				{/each}
			</ul>
		</Card>
		<p class="footnote secondary">{t('config.versionsFooter')}</p>
	{/if}
{/if}

<Sheet bind:open={reviewOpen} title={tf('config.reviewTitle', { file: fileName })} wide>
	<p>{tf('config.reviewBody', { count: changedLines })}</p>
	<div class="diff" role="table" aria-label={t('config.diff')}>
		{#each check?.diff ?? [] as hunk, h (h)}
			{#if h > 0}<div class="hunk-gap" aria-hidden="true">⋯</div>{/if}
			{#each hunk as line, i (i)}
				<div class="diff-line {line.kind}" role="row">
					<span class="num" role="cell">{line.old ?? ''}</span>
					<span class="num" role="cell">{line.new ?? ''}</span>
					<span class="sign" role="cell" aria-hidden="true">
						{line.kind === 'insert' ? '+' : line.kind === 'delete' ? '−' : ' '}
					</span>
					<span class="text" role="cell">{line.text}</span>
				</div>
			{/each}
		{/each}
	</div>
	{#if problems.length > 0}
		<p class="footnote">{tf('config.reviewWarnings', { count: problems.length })}</p>
	{/if}
	<label class="restart">
		<input type="checkbox" bind:checked={restart} />
		<span>{tf('config.restartAfter', { name: serviceName })}</span>
	</label>
	{#if restart}<p class="footnote">
			{tDynamic(`service.impact.${view?.service ?? 'bitcoind'}.restart`, '')}
		</p>{/if}
	{#if saveError}<p class="footnote error" role="alert">{saveError}</p>{/if}
	{#snippet actions()}
		<Button variant="plain" onclick={() => (reviewOpen = false)}>{t('common.cancel')}</Button>
		<Button loading={saving} onclick={save}>
			{restart ? t('config.saveRestart') : t('config.save')}
		</Button>
	{/snippet}
</Sheet>

<ReauthSheet bind:open={reauth.open} onconfirmed={() => reauth.confirmed()} />

<style>
	.meta {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		margin-bottom: var(--space-1-5);
	}

	.path {
		font-family: var(--font-mono);
		word-break: break-all;
	}

	.notice {
		margin: 0 0 var(--space-1-5);
		padding: var(--space-1) var(--space-1-5);
		border-radius: var(--radius-md);
		background: var(--color-accent-tint);
	}

	.notice.warn {
		background: color-mix(in srgb, var(--color-warning) 16%, transparent);
	}

	.editor {
		display: grid;
		grid-template-columns: max-content 1fr;
		height: min(60dvh, 560px);
		min-height: 280px;
		font-family: var(--font-mono);
		font-size: 13px;
		line-height: 20px;
	}

	.gutter {
		margin: 0;
		padding: var(--space-1-5) var(--space-1) var(--space-1-5) var(--space-1-5);
		overflow: hidden;
		text-align: right;
		color: var(--color-label-tertiary);
		background: var(--color-fill-secondary);
		user-select: none;
		font: inherit;
		line-height: inherit;
	}

	textarea {
		border: none;
		resize: none;
		padding: var(--space-1-5);
		font: inherit;
		line-height: inherit;
		color: var(--color-label);
		background: transparent;
		white-space: pre;
		overflow: auto;
		tab-size: 4;
	}

	textarea:focus-visible {
		outline: 2px solid var(--color-focus);
		outline-offset: -2px;
	}

	.problems {
		list-style: none;
		margin: var(--space-1-5) 0 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.problem {
		display: flex;
		gap: var(--space-1);
		align-items: flex-start;
		width: 100%;
		text-align: left;
		border: none;
		background: none;
		padding: 6px 0;
		cursor: pointer;
		color: var(--color-label);
	}

	.problem :global(svg) {
		flex: none;
		margin-top: 3px;
	}

	.problem.error :global(svg) {
		color: var(--color-danger);
	}

	.problem.warning :global(svg) {
		color: var(--color-warning);
	}

	.line-ref {
		color: var(--color-label-secondary);
		margin-right: 4px;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1);
		align-items: center;
		margin-top: var(--space-2);
	}

	.spacer {
		flex: 1;
	}

	.error {
		color: var(--color-danger);
	}

	.section-title {
		margin: var(--space-4) 0 var(--space-2);
	}

	.versions {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.versions li {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-0-5, 4px) var(--space-1) var(--space-0-5, 4px) var(--space-2);
	}

	.versions li + li {
		border-top: 0.5px solid var(--color-separator);
	}

	.diff {
		font-family: var(--font-mono);
		font-size: 12.5px;
		line-height: 1.6;
		color: var(--color-label);
		background: var(--color-fill-secondary);
		border-radius: var(--radius-md);
		padding: var(--space-1) 0;
		overflow: auto;
		max-height: 45dvh;
		margin: var(--space-1) 0;
	}

	.diff-line {
		display: grid;
		grid-template-columns: 3ch 3ch 2ch 1fr;
		gap: 6px;
		padding: 0 var(--space-1);
		white-space: pre;
	}

	.diff-line.insert {
		background: color-mix(in srgb, var(--color-success) 16%, transparent);
	}

	.diff-line.delete {
		background: color-mix(in srgb, var(--color-danger) 14%, transparent);
	}

	.num {
		color: var(--color-label-tertiary);
		text-align: right;
	}

	.hunk-gap {
		text-align: center;
		color: var(--color-label-tertiary);
	}

	.restart {
		display: flex;
		gap: var(--space-1);
		align-items: center;
		color: var(--color-label);
		min-height: 44px;
	}

	.restart input {
		width: 20px;
		height: 20px;
		accent-color: var(--color-accent);
	}
</style>
