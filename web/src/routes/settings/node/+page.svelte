<script lang="ts">
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onMount } from 'svelte';
	import CircleCheck from '@lucide/svelte/icons/circle-check';
	import CircleX from '@lucide/svelte/icons/circle-x';
	import RefreshCw from '@lucide/svelte/icons/refresh-cw';
	import {
		api,
		ApiError,
		errorMessage,
		type BitcoinCandidate,
		type Connection,
		type ConnectionTest,
		type Detection,
		type Network,
		type Probe
	} from '#lib/api.js';
	import Button from '#lib/components/Button.svelte';
	import Card from '#lib/components/Card.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import ReauthSheet from '#lib/components/ReauthSheet.svelte';
	import SegmentedControl from '#lib/components/SegmentedControl.svelte';
	import Skeleton from '#lib/components/Skeleton.svelte';
	import TextField from '#lib/components/TextField.svelte';
	import { formatNumber, t, tDynamic, tf } from '#lib/i18n/index.svelte.js';

	const DEFAULT_PORTS: Record<Network, { rpc: number; electrum: number; monitoring: number }> = {
		main: { rpc: 8332, electrum: 50001, monitoring: 4224 },
		testnet4: { rpc: 48332, electrum: 40001, monitoring: 44224 },
		signet: { rpc: 38332, electrum: 60601, monitoring: 34224 },
		regtest: { rpc: 18443, electrum: 60401, monitoring: 24224 }
	};

	let network = $state<Network>('main');
	let datadir = $state('');
	let rpcPort = $state('');
	let cookieFile = $state('');
	let electrsAddr = $state('');
	let monitoringAddr = $state('');
	let bitcoinConf = $state('');
	let electrsConf = $state('');

	let detection = $state<Detection | null>(null);
	let detecting = $state(false);
	let detectError = $state<string | null>(null);

	let testing = $state(false);
	let saving = $state(false);
	let result = $state<ConnectionTest | null>(null);
	let formError = $state<string | null>(null);
	let reauthOpen = $state(false);

	const networks = [
		{ value: 'main' as const, label: 'Mainnet' },
		{ value: 'testnet4' as const, label: 'Testnet4' },
		{ value: 'signet' as const, label: 'Signet' },
		{ value: 'regtest' as const, label: 'Regtest' }
	];

	function fill(c: Connection) {
		network = c.network;
		datadir = c.bitcoin_datadir;
		rpcPort = c.rpc_port === null ? '' : String(c.rpc_port);
		cookieFile = c.cookie_file ?? '';
		electrsAddr = c.electrs_addr ?? '';
		monitoringAddr = c.electrs_monitoring_addr ?? '';
		bitcoinConf = c.bitcoin_conf ?? '';
		electrsConf = c.electrs_conf ?? '';
	}

	async function detect() {
		detecting = true;
		detectError = null;
		try {
			detection = await api.detect();
		} catch (err) {
			detectError = errorMessage(err);
		} finally {
			detecting = false;
		}
	}

	onMount(() => {
		void (async () => {
			try {
				const saved = await api.connection();
				if (saved.connection) fill(saved.connection);
			} catch {
				// The form stays empty; detection can still fill it.
			}
		})();
		void detect();
	});

	function useCandidate(candidate: BitcoinCandidate) {
		network = candidate.network;
		datadir = candidate.datadir;
		rpcPort =
			candidate.rpc_port === DEFAULT_PORTS[candidate.network].rpc ? '' : String(candidate.rpc_port);
		cookieFile = '';
		const electrs =
			detection?.electrs.find((e) => e.network === candidate.network && e.reachable) ??
			detection?.electrs.find((e) => e.network === candidate.network);
		electrsAddr = electrs?.electrum_addr ?? '';
		monitoringAddr = electrs?.monitoring_addr ?? '';
		const defaultConf = `${candidate.datadir.replace(/\/$/, '')}/bitcoin.conf`;
		bitcoinConf =
			candidate.conf_file && candidate.conf_file !== defaultConf ? candidate.conf_file : '';
		electrsConf = electrs?.conf_file ?? '';
		result = null;
		formError = null;
	}

	const ADDRESS = /^(?:\d{1,3}(?:\.\d{1,3}){3}|\[[0-9a-fA-F:]+\]):\d{1,5}$/;

	function normalizeAddress(value: string): string | null {
		const v = value.trim().replace(/^localhost:/i, '127.0.0.1:');
		return v === '' ? null : v;
	}

	function addressError(value: string): string | null {
		const v = normalizeAddress(value);
		return v !== null && !ADDRESS.test(v) ? t('node.addressInvalid') : null;
	}

	const electrsError = $derived(addressError(electrsAddr));
	const monitoringError = $derived(addressError(monitoringAddr));
	const portError = $derived(
		rpcPort.trim() !== '' && !/^\d{1,5}$/.test(rpcPort.trim()) ? t('node.portInvalid') : null
	);

	function connection(): Connection | null {
		if (!datadir.trim().startsWith('/')) {
			formError = t('error.datadir_not_absolute');
			return null;
		}
		if (electrsError || monitoringError || portError) return null;
		const absolute = (v: string) => v.trim() === '' || v.trim().startsWith('/');
		if (!absolute(bitcoinConf) || !absolute(electrsConf)) {
			formError = t('error.conf_not_absolute');
			return null;
		}
		formError = null;
		return {
			network,
			bitcoin_datadir: datadir.trim(),
			rpc_port: rpcPort.trim() === '' ? null : Number(rpcPort.trim()),
			cookie_file: cookieFile.trim() === '' ? null : cookieFile.trim(),
			electrs_addr: normalizeAddress(electrsAddr),
			electrs_monitoring_addr: normalizeAddress(monitoringAddr),
			bitcoin_conf: bitcoinConf.trim() === '' ? null : bitcoinConf.trim(),
			electrs_conf: electrsConf.trim() === '' ? null : electrsConf.trim()
		};
	}

	async function test() {
		const c = connection();
		if (!c) return;
		testing = true;
		result = null;
		try {
			result = await api.testConnection(c);
		} catch (err) {
			formError = errorMessage(err);
		} finally {
			testing = false;
		}
	}

	async function save() {
		const c = connection();
		if (!c) return;
		saving = true;
		try {
			result = await api.saveConnection(c);
			await goto(resolve('/'));
		} catch (err) {
			if (err instanceof ApiError && err.code === 'reauth_required') {
				reauthOpen = true;
			} else if (err instanceof ApiError && err.status === 502) {
				formError = tDynamic(`state.bitcoin.${err.code}`, err.message);
			} else {
				formError = errorMessage(err);
			}
		} finally {
			saving = false;
		}
	}

	function probeText(p: Probe): string {
		if (!p.ok) return tDynamic(`state.bitcoin.${p.state}`, p.message ?? p.state);
		const parts = [p.version, p.chain].filter((v): v is string => Boolean(v));
		if (p.height !== null) parts.push(tf('node.height', { height: formatNumber(p.height) }));
		return parts.join(' · ');
	}

	function candidateStatus(c: BitcoinCandidate): string {
		if (c.rpc_ok) return t('node.candidate.ok');
		if (!c.cookie_readable) return t('node.candidate.cookie');
		return tDynamic(`state.bitcoin.${c.rpc_error ?? 'unreachable'}`, c.rpc_error ?? '');
	}
</script>

<svelte:head><title>{t('node.connection')} · Mirian</title></svelte:head>

<PageHeader title={t('node.connection')} />

<div class="stack">
	<section aria-labelledby="found-title">
		<div class="section-head">
			<h2 id="found-title" class="title3">{t('node.found')}</h2>
			<Button variant="plain" onclick={detect} loading={detecting}>
				<RefreshCw size={16} aria-hidden="true" />
				{t('node.searchAgain')}
			</Button>
		</div>
		{#if detectError}
			<Card><p class="callout secondary">{detectError}</p></Card>
		{:else if detection === null}
			<Card>
				<p class="footnote secondary">{t('node.searching')}</p>
				<Skeleton lines={2} />
			</Card>
		{:else if detection.bitcoin.length === 0}
			<Card>
				<p class="callout secondary">{t('node.noneFound')}</p>
				<p class="install-link">
					<a href={resolve('/install')}>{t('overview.sync.install')}</a>
				</p>
			</Card>
		{:else}
			<ul class="candidates">
				{#each detection.bitcoin as c (`${c.datadir}-${c.network}`)}
					<li>
						<Card>
							<div class="candidate">
								<div class="candidate-text">
									<p class="body mono">{c.datadir}</p>
									<p class="footnote secondary">
										{c.network} · RPC {c.rpc_port}{c.running
											? ` · ${t('node.candidate.running')}`
											: ''}
									</p>
									<p class="footnote" class:ok={c.rpc_ok} class:warn={!c.rpc_ok}>
										{candidateStatus(c)}
									</p>
									{#if !c.cookie_readable}
										<p class="footnote secondary">{t('node.candidate.cookieHint')}</p>
									{/if}
									{#if c.rest !== true}
										<p class="footnote secondary">{t('configWarning.rest_disabled')}</p>
									{/if}
								</div>
								<Button variant="tinted" onclick={() => useCandidate(c)}>{t('node.use')}</Button>
							</div>
						</Card>
					</li>
				{/each}
			</ul>
		{/if}
	</section>

	<section aria-labelledby="form-title">
		<h2 id="form-title" class="title3 section-head">{t('node.manual')}</h2>
		<Card>
			<form
				class="form"
				onsubmit={(e) => {
					e.preventDefault();
					void save();
				}}
			>
				<div class="field">
					<span class="subheadline secondary">{t('node.network')}</span>
					<SegmentedControl options={networks} bind:value={network} label={t('node.network')} />
				</div>
				<TextField
					label={t('node.datadir')}
					bind:value={datadir}
					placeholder="/var/lib/bitcoind"
					hint={t('node.datadirHint')}
					autocomplete="off"
					spellcheck={false}
					required
				/>
				<TextField
					label={t('node.rpcPort')}
					bind:value={rpcPort}
					inputmode="numeric"
					placeholder={String(DEFAULT_PORTS[network].rpc)}
					hint={t('node.rpcPortHint')}
					error={portError}
				/>
				<TextField
					label={t('node.cookie')}
					bind:value={cookieFile}
					placeholder={t('node.cookiePlaceholder')}
					autocomplete="off"
					spellcheck={false}
				/>
				<TextField
					label={t('node.electrs')}
					bind:value={electrsAddr}
					placeholder={`127.0.0.1:${DEFAULT_PORTS[network].electrum}`}
					hint={t('node.electrsHint')}
					error={electrsError}
					autocomplete="off"
					spellcheck={false}
				/>
				<TextField
					label={t('node.monitoring')}
					bind:value={monitoringAddr}
					placeholder={`127.0.0.1:${DEFAULT_PORTS[network].monitoring}`}
					hint={t('node.monitoringHint')}
					error={monitoringError}
					autocomplete="off"
					spellcheck={false}
				/>
				<TextField
					label={t('node.bitcoinConf')}
					bind:value={bitcoinConf}
					placeholder={t('node.bitcoinConfPlaceholder')}
					autocomplete="off"
					spellcheck={false}
				/>
				<TextField
					label={t('node.electrsConf')}
					bind:value={electrsConf}
					placeholder="/etc/electrs/config.toml"
					hint={t('node.electrsConfHint')}
					autocomplete="off"
					spellcheck={false}
				/>

				{#if result}
					<ul class="results" aria-live="polite">
						<li class:ok={result.bitcoin.ok} class:warn={!result.bitcoin.ok}>
							{#if result.bitcoin.ok}
								<CircleCheck size={18} aria-hidden="true" />
							{:else}
								<CircleX size={18} aria-hidden="true" />
							{/if}
							<span class="callout">
								<strong>Bitcoin Core</strong> · {probeText(result.bitcoin)}
							</span>
						</li>
						{#if result.electrs}
							<li class:ok={result.electrs.ok} class:warn={!result.electrs.ok}>
								{#if result.electrs.ok}
									<CircleCheck size={18} aria-hidden="true" />
								{:else}
									<CircleX size={18} aria-hidden="true" />
								{/if}
								<span class="callout">
									<strong>electrs</strong> ·
									{result.electrs.ok
										? probeText(result.electrs)
										: tDynamic(`state.electrs.${result.electrs.state}`, result.electrs.state)}
								</span>
							</li>
						{/if}
					</ul>
				{/if}
				{#if formError}<p class="callout error" role="alert">{formError}</p>{/if}

				<div class="actions">
					<Button variant="tinted" onclick={test} loading={testing}>{t('node.test')}</Button>
					<Button type="submit" loading={saving}>{t('node.save')}</Button>
				</div>
				<p class="footnote secondary">{t('node.saveHint')}</p>
			</form>
		</Card>
	</section>
</div>

<ReauthSheet bind:open={reauthOpen} onconfirmed={() => void save()} />

<style>
	.install-link {
		margin: var(--space-1) 0 0;
	}

	.install-link a {
		color: var(--color-accent);
		font-weight: 600;
	}

	.stack {
		display: flex;
		flex-direction: column;
		gap: var(--space-4);
	}

	.section-head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		margin-bottom: var(--space-2);
	}

	.candidates {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.candidate {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}

	.candidate-text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
		flex: 1 1 260px;
	}

	.mono {
		font-family: var(--font-mono);
		word-break: break-all;
	}

	.form {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.field {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.results {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.results li {
		display: flex;
		gap: var(--space-1);
		align-items: flex-start;
	}

	.ok {
		color: var(--color-success);
	}

	.warn {
		color: var(--color-warning);
	}

	.results li span {
		color: var(--color-label);
	}

	.error {
		color: var(--color-danger);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1);
		justify-content: flex-end;
	}
</style>
