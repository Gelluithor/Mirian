import { isMessageKey, t, tf } from './i18n/index.svelte.js';

/** Error returned by the Mirian API, carrying the server's stable error code. */
export class ApiError extends Error {
	constructor(
		readonly status: number,
		readonly code: string,
		message: string,
		readonly retryAfter?: number
	) {
		super(message);
	}
}

type Method = 'GET' | 'POST' | 'PUT' | 'DELETE';

/** Called when the server says the session is gone (set by the auth store). */
let onUnauthorized: (() => void) | null = null;
export function setUnauthorizedHandler(handler: () => void) {
	onUnauthorized = handler;
}

/**
 * Calls the API. State-changing requests carry the CSRF header the server requires.
 * Throws {@link ApiError}; network failures become code `network`.
 */
export async function request<T>(
	method: Method,
	path: string,
	body?: unknown,
	headers: Record<string, string> = {}
): Promise<T> {
	const init: RequestInit = {
		method,
		credentials: 'same-origin',
		headers: { accept: 'application/json', ...headers }
	};
	if (method !== 'GET') {
		init.headers = { ...init.headers, 'x-mirian-csrf': '1' };
	}
	if (body !== undefined) {
		init.headers = { ...init.headers, 'content-type': 'application/json' };
		init.body = JSON.stringify(body);
	}

	let response: Response;
	try {
		response = await fetch(path, init);
	} catch {
		throw new ApiError(0, 'network', 'Network error');
	}

	if (!response.ok) {
		let code = 'http_error';
		let message = response.statusText;
		let retryAfter: number | undefined;
		try {
			const data = (await response.json()) as {
				error?: { code?: string; message?: string; retry_after?: number };
			};
			code = data.error?.code ?? code;
			message = data.error?.message ?? message;
			retryAfter = data.error?.retry_after;
		} catch {
			// Not a JSON error body.
		}
		if (response.status === 401 && code === 'unauthorized') onUnauthorized?.();
		throw new ApiError(response.status, code, message, retryAfter);
	}
	const text = await response.text();
	return (text ? JSON.parse(text) : undefined) as T;
}

/** A localized, human-readable message for any error. */
export function errorMessage(error: unknown): string {
	if (error instanceof ApiError) {
		if (error.code === 'too_many_attempts') {
			return tf('error.too_many_attempts', { seconds: error.retryAfter ?? 1 });
		}
		const key = `error.${error.code}`;
		if (isMessageKey(key)) return t(key);
	}
	return t('error.generic');
}

// ---------------------------------------------------------------- endpoints

export interface Health {
	status: 'ok';
	version: string;
}

export interface UserInfo {
	username: string;
	authenticated_at: number;
}

export interface AuthState {
	setup_required: boolean;
	user: UserInfo | null;
	tls_fingerprint: string | null;
	/** Ways in from outside the local network that are on. */
	remote_access: RemoteWay[];
}

export type RemoteWay = 'tailscale' | 'tor' | 'proxy';

export interface TailscaleState {
	installed: boolean;
	running: boolean;
	/** The machine's name in the tailnet, e.g. node.tail1234.ts.net. */
	name: string | null;
	serving: boolean;
}

export interface TorState {
	installed: boolean;
	panel: boolean;
	electrs: boolean;
	panel_onion: string | null;
	electrs_onion: string | null;
}

export interface RemoteView {
	/** mirian-helper answers (Tailscale and Tor need it). */
	helper: boolean;
	tailscale: TailscaleState | null;
	tor: TorState | null;
	proxy: { enabled: boolean; domain: string; caddyfile: string | null };
	totp: boolean;
	active: RemoteWay[];
}

export interface Strength {
	score: 0 | 1 | 2 | 3 | 4;
	acceptable: boolean;
	problem?: 'too_short' | 'too_long' | 'too_weak';
	warning?: string;
	suggestions: string[];
}

export interface AuditEntry {
	id: number;
	at: number;
	actor: string | null;
	action: string;
	detail: string | null;
	ip: string | null;
}

export type Network = 'main' | 'testnet4' | 'signet' | 'regtest';

/** Service state reported by the collector. */
export type ServiceState =
	| 'ok'
	| 'starting'
	| 'unreachable'
	| 'unauthorized'
	| 'cookie_unreadable'
	| 'wrong_network'
	| 'timeout'
	| 'error';

export type ConfigWarning =
	| 'conf_unreadable'
	| 'rest_disabled'
	| 'pruned_with_electrs'
	| 'rpcpassword_set'
	| 'rpc_not_loopback';

export interface PeerSummary {
	total: number;
	inbound: number;
	outbound: number;
	by_network: Record<string, number>;
}

/** Fee rates are in sat/vB. */
export interface MempoolSummary {
	transactions: number;
	bytes: number;
	usage: number;
	max: number;
	min_fee: number;
	fee_fast: number | null;
	fee_medium: number | null;
	fee_slow: number | null;
}

export interface BitcoinSnapshot {
	state: ServiceState;
	message: string | null;
	version: string | null;
	subversion: string | null;
	chain: string | null;
	blocks: number | null;
	headers: number | null;
	progress: number | null;
	initial_block_download: boolean | null;
	eta_seconds: number | null;
	last_block_time: number | null;
	size_on_disk: number | null;
	pruned: boolean | null;
	uptime_seconds: number | null;
	warnings: string[];
	peers: PeerSummary | null;
	mempool: MempoolSummary | null;
	config_warnings: ConfigWarning[];
	/** With `cookie_unreadable`: a command that gives the panel access. */
	access_fix?: string;
}

export interface ElectrsMetrics {
	mempool_txs: number | null;
	index_height: number | null;
	rpc_requests: number | null;
	rpc_mean_seconds: number | null;
}

export interface ElectrsSnapshot {
	state: ServiceState;
	message: string | null;
	address: string | null;
	version: string | null;
	height: number | null;
	lag: number | null;
	clients: number | null;
	metrics: ElectrsMetrics | null;
}

export interface DiskStatus {
	path: string;
	mount_point: string;
	total: number;
	available: number;
	removable: boolean;
	kind: 'ssd' | 'hdd' | 'unknown';
	full_in_seconds: number | null;
}

export interface SystemStatus {
	hostname: string | null;
	os: string | null;
	arch: string;
	cpus: number;
	cpu_percent: number;
	load_average: [number, number, number];
	memory_total: number;
	memory_used: number;
	swap_total: number;
	swap_used: number;
	disk: DiskStatus | null;
	temperature_c: number | null;
	uptime_seconds: number;
}

export interface Snapshot {
	at: number;
	configured: boolean;
	network: Network | null;
	bitcoin: BitcoinSnapshot | null;
	electrs: ElectrsSnapshot | null;
	system: SystemStatus;
}

export type HistoryRange = '24h' | '7d' | '30d';

export type SeriesName =
	| 'blocks'
	| 'headers'
	| 'progress'
	| 'peers_in'
	| 'peers_out'
	| 'mempool_txs'
	| 'mempool_bytes'
	| 'mempool_min_fee'
	| 'fee_fast'
	| 'fee_medium'
	| 'fee_slow'
	| 'electrs_height'
	| 'electrs_clients'
	| 'cpu'
	| 'memory_used'
	| 'disk_used'
	| 'temperature';

export interface History {
	resolution: number;
	timestamps: number[];
	series: Partial<Record<SeriesName, (number | null)[]>>;
}

export interface Connection {
	network: Network;
	bitcoin_datadir: string;
	rpc_port: number | null;
	cookie_file: string | null;
	electrs_addr: string | null;
	electrs_monitoring_addr: string | null;
	bitcoin_conf?: string | null;
	electrs_conf?: string | null;
}

export interface Probe {
	ok: boolean;
	state: ServiceState;
	message: string | null;
	version: string | null;
	chain: string | null;
	height: number | null;
}

export interface ConnectionTest {
	bitcoin: Probe;
	electrs: Probe | null;
}

export interface BitcoinCandidate {
	datadir: string;
	conf_file: string | null;
	network: Network;
	rpc_port: number;
	cookie_file: string;
	cookie_readable: boolean;
	running: boolean;
	rpc_ok: boolean;
	rpc_error: ServiceState | null;
	rest: boolean | null;
	pruned: boolean | null;
	uses_rpcpassword: boolean;
	sources: string[];
}

export interface ElectrsCandidate {
	network: Network;
	electrum_addr: string;
	monitoring_addr: string;
	conf_file: string | null;
	daemon_dir: string | null;
	running: boolean;
	reachable: boolean;
	version: string | null;
	height: number | null;
	sources: string[];
}

export interface Detection {
	bitcoin: BitcoinCandidate[];
	electrs: ElectrsCandidate[];
}

export interface Peer {
	id: number;
	addr: string;
	network: string;
	inbound: boolean;
	connection_type: string;
	subver: string;
	version: number;
	conntime: number;
	pingtime: number | null;
	bytessent: number;
	bytesrecv: number;
	synced_blocks: number;
}

export type ServiceName = 'bitcoind' | 'electrs';
export type ServiceAction = 'start' | 'stop' | 'restart';

export interface ServiceStatus {
	service: ServiceName;
	unit: string;
	/** active, inactive, failed, activating, deactivating, missing or unknown. */
	state: string;
	sub_state: string | null;
	since: number | null;
	main_pid: number | null;
	unit_file_state: string | null;
}

export type LogLevel = 'error' | 'warning' | 'info' | 'debug';

export interface LogLine {
	at: number | null;
	level: LogLevel;
	message: string;
}

export interface LogInfo {
	source: 'journal' | 'file';
	path: string | null;
	file_available: boolean;
}

export type ConfigFileName = 'bitcoin' | 'electrs';

export interface ConfigProblem {
	line: number | null;
	severity: 'error' | 'warning';
	code: string;
	key?: string;
	value?: string;
}

export interface ConfigView {
	file: ConfigFileName;
	path: string | null;
	writer: 'helper' | 'direct' | 'none';
	exists: boolean;
	content: string;
	hash: string;
	problems: ConfigProblem[];
	service: ServiceName;
}

export interface DiffLine {
	kind: 'equal' | 'insert' | 'delete';
	old: number | null;
	new: number | null;
	text: string;
}

export interface ConfigCheck {
	problems: ConfigProblem[];
	diff: DiffLine[][];
}

export interface ConfigSaved {
	saved: boolean;
	hash: string;
	restarted: boolean | null;
	restart_error: string | null;
}

export interface ConfigVersion {
	id: number;
	saved_at: number;
	actor: string | null;
	path: string;
}

export interface Ban {
	address: string;
	ban_created: number | null;
	banned_until: number | null;
}

// --- Installation wizard -------------------------------------------------------------

export interface InstallDefaults {
	base_dir: string;
	helper: boolean;
	connected: boolean;
	min_signatures: number;
	max_signatures: number;
	electrs_version: string;
}

export interface InstallIssue {
	severity: 'error' | 'warning';
	code: string;
	message?: string;
}

export interface InstallReport {
	arch: string;
	os: string | null;
	cpus: number;
	memory_bytes: number;
	disk: DiskStatus | null;
	chain: { bytes: number; growth_per_year: number; as_of: number; online: boolean };
	needs: { bitcoin_bytes: number; electrs_bytes: number; total_bytes: number };
	electrs_build_minutes: number;
	issues: InstallIssue[];
}

export interface InstallChoices {
	network: Network;
	base_dir: string;
	electrs: boolean;
	prune_gb: number | null;
}

export interface InstallPlan extends InstallChoices {
	min_signatures: number;
}

export type StepState = 'pending' | 'running' | 'done' | 'failed' | 'skipped';

export interface InstallStep {
	id: string;
	state: StepState;
	done: number;
	total: number;
	detail: string | null;
}

export type Software = 'bitcoin' | 'electrs';

export interface UpdateTarget {
	software: Software;
	from: string | null;
	to: string;
}

export interface InstallJob {
	kind: 'install' | 'update';
	state: 'idle' | 'running' | 'failed' | 'done';
	plan: InstallPlan | null;
	update: UpdateTarget | null;
	steps: InstallStep[];
	bitcoin_version: string | null;
	electrs_version: string;
	rust_version: string;
	signers: { name: string; fingerprint: string }[];
	error: { step: string; code: string; message: string } | null;
	started_at: number | null;
	finished_at: number | null;
}

function installQuery(c: InstallChoices): string {
	const parts = [
		`network=${encodeURIComponent(c.network)}`,
		`base_dir=${encodeURIComponent(c.base_dir)}`,
		`electrs=${String(c.electrs)}`
	];
	if (c.prune_gb !== null) parts.push(`prune_gb=${String(c.prune_gb)}`);
	return parts.join('&');
}

// --- Updates ---------------------------------------------------------------------------

export interface MirianUpdateJob {
	state: 'idle' | 'running' | 'restarting' | 'failed';
	version: string | null;
	stage: 'download' | 'copy' | 'verify' | 'install' | null;
	done: number;
	total: number;
	error: string | null;
}

export interface MirianUpdate {
	current: string;
	latest: string | null;
	update_available: boolean;
	checked_at: number | null;
	/** How Mirian was installed; `null` when mirian-helper does not answer. */
	install: 'archive' | 'deb' | 'rpm' | null;
	job: MirianUpdateJob;
}

export interface ProgramUpdate {
	running: string | null;
	managed: { current: string | null; versions: string[] } | null;
	latest: string | null;
	update_available: boolean;
	/** A program Mirian did not install: where it runs and whether it can be updated. */
	external?: ExternalProgram;
}

export interface ExternalProgram {
	exe?: string;
	units: string[];
	/** Why the panel cannot update it, like `packaged` or `not_running`. */
	problem?: string;
	/** The version kept from before the last update. */
	previous?: string;
}

export interface UpdatesView {
	bitcoin: ProgramUpdate;
	electrs: ProgramUpdate;
	checked_at: number | null;
}

// --- Alerts ----------------------------------------------------------------------------

export type AlertLanguage = 'en' | 'cs';

export interface AlertRules {
	service_down: boolean;
	node_behind: boolean;
	behind_blocks: number;
	no_block: boolean;
	no_block_minutes: number;
	low_disk: boolean;
	low_disk_percent: number;
	few_peers: boolean;
	min_peers: number;
	new_version: boolean;
	new_login: boolean;
	language: AlertLanguage;
}

export type ChannelKind = 'ntfy' | 'email' | 'webhook';
export type SmtpSecurity = 'tls' | 'starttls' | 'none';

/**
 * Settings as sent to the server. Omitting a secret keeps the saved one; an empty
 * string removes it.
 */
export type ChannelConfig =
	| { kind: 'ntfy'; server: string; topic: string; token?: string }
	| {
			kind: 'email';
			host: string;
			port: number;
			security: SmtpSecurity;
			username?: string | null;
			password?: string;
			from: string;
			to: string;
	  }
	| { kind: 'webhook'; url: string; secret?: string };

/** Settings as the server shows them: secrets only as `<field>_set`. */
export type PublicChannelConfig =
	| { kind: 'ntfy'; server: string; topic: string; token_set?: boolean }
	| {
			kind: 'email';
			host: string;
			port: number;
			security: SmtpSecurity;
			username: string | null;
			password_set?: boolean;
			from: string;
			to: string;
	  }
	| { kind: 'webhook'; url: string; secret_set?: boolean };

export interface AlertChannel {
	id: number;
	name: string;
	enabled: boolean;
	kind: ChannelKind;
	config: PublicChannelConfig;
	created_at: number;
	last_sent_at: number | null;
	last_error: string | null;
}

export interface AlertEvent {
	id: number;
	rule: string;
	severity: 'critical' | 'warning' | 'info';
	title: string;
	body: string;
	started_at: number;
	resolved_at: number | null;
	delivery: string | null;
}

export interface AlertsOverview {
	rules: AlertRules;
	channels: AlertChannel[];
	events: AlertEvent[];
}

export interface ChannelInput {
	name: string;
	enabled: boolean;
	config: ChannelConfig;
}

// --- Two-factor authentication -------------------------------------------------------

/** The password was right; the login continues with a code. */
export interface TotpChallenge {
	totp_required: true;
	challenge: string;
}

export interface TotpStatus {
	enabled: boolean;
	backup_codes_left: number;
}

export const SETUP_TOKEN_HEADER = 'x-mirian-setup-token';

export const api = {
	health: () => request<Health>('GET', '/api/health'),
	authState: () => request<AuthState>('GET', '/api/auth/state'),
	login: (username: string, password: string) =>
		request<UserInfo | TotpChallenge>('POST', '/api/auth/login', { username, password }),
	loginCode: (challenge: string, code: string) =>
		request<UserInfo>('POST', '/api/auth/login/totp', { challenge, code }),
	totpStatus: () => request<TotpStatus>('GET', '/api/auth/totp'),
	totpSetup: () => request<{ secret: string; uri: string }>('POST', '/api/auth/totp/setup'),
	totpEnable: (code: string) =>
		request<{ backup_codes: string[] }>('POST', '/api/auth/totp/enable', { code }),
	totpDisable: (code: string) => request<void>('POST', '/api/auth/totp/disable', { code }),
	totpBackupCodes: () => request<{ backup_codes: string[] }>('POST', '/api/auth/totp/backup-codes'),
	remote: () => request<RemoteView>('GET', '/api/remote'),
	remoteTailscale: (enable: boolean) =>
		request<RemoteView>('POST', '/api/remote/tailscale', { enable }),
	remoteTor: (panel: boolean, electrs: boolean) =>
		request<RemoteView>('POST', '/api/remote/tor', { panel, electrs }),
	remoteProxy: (enabled: boolean, domain: string) =>
		request<RemoteView>('PUT', '/api/remote/proxy', { enabled, domain }),
	remoteOff: () => request<RemoteView>('POST', '/api/remote/off'),
	logout: () => request<void>('POST', '/api/auth/logout'),
	logoutAll: () => request<{ sessions_ended: number }>('POST', '/api/auth/logout-all'),
	reauth: (password: string) => request<UserInfo>('POST', '/api/auth/reauth', { password }),
	setupVerify: (code: string) =>
		request<{ setup_token: string }>('POST', '/api/setup/verify', { code }),
	setupComplete: (token: string, username: string, password: string, locale: string) =>
		request<UserInfo>(
			'POST',
			'/api/setup/complete',
			{ username, password, locale },
			{ [SETUP_TOKEN_HEADER]: token }
		),
	strength: (password: string, username: string, setupToken?: string) =>
		request<Strength>(
			'POST',
			'/api/password/strength',
			{ password, username },
			setupToken ? { [SETUP_TOKEN_HEADER]: setupToken } : {}
		),
	generatePassphrase: (setupToken?: string) =>
		request<{ passphrase: string }>(
			'POST',
			'/api/password/generate',
			undefined,
			setupToken ? { [SETUP_TOKEN_HEADER]: setupToken } : {}
		),
	overview: () => request<Snapshot>('GET', '/api/overview'),
	history: (range: HistoryRange, series: SeriesName[]) =>
		request<History>(
			'GET',
			`/api/history?range=${range}&series=${encodeURIComponent(series.join(','))}`
		),
	connection: () => request<{ connection: Connection | null }>('GET', '/api/node/connection'),
	testConnection: (connection: Connection) =>
		request<ConnectionTest>('POST', '/api/node/test', connection),
	saveConnection: (connection: Connection) =>
		request<ConnectionTest>('PUT', '/api/node/connection', connection),
	detect: () => request<Detection>('GET', '/api/node/detect'),
	peers: () => request<Peer[]>('GET', '/api/bitcoin/peers'),
	disconnectPeer: (id: number) => request<void>('POST', `/api/bitcoin/peers/${id}/disconnect`),
	bans: () => request<Ban[]>('GET', '/api/bitcoin/bans'),
	ban: (address: string, hours: number) =>
		request<void>('POST', '/api/bitcoin/bans', { address, hours }),
	unban: (address: string) => request<void>('POST', '/api/bitcoin/bans/remove', { address }),
	services: () => request<ServiceStatus[]>('GET', '/api/services'),
	serviceAction: (service: ServiceName, action: ServiceAction) =>
		request<ServiceStatus>('POST', `/api/services/${service}/${action}`),
	config: (file: ConfigFileName) => request<ConfigView>('GET', `/api/config/${file}`),
	checkConfig: (file: ConfigFileName, content: string) =>
		request<ConfigCheck>('POST', `/api/config/${file}/check`, { content }),
	saveConfig: (file: ConfigFileName, content: string, baseHash: string, restart: boolean) =>
		request<ConfigSaved>('PUT', `/api/config/${file}`, {
			content,
			base_hash: baseHash,
			restart
		}),
	configVersions: (file: ConfigFileName) =>
		request<ConfigVersion[]>('GET', `/api/config/${file}/versions`),
	configVersion: (file: ConfigFileName, id: number) =>
		request<{ content: string }>('GET', `/api/config/${file}/versions/${id}`),
	exportSettings: () => request<Record<string, unknown>>('GET', '/api/settings/export'),
	importSettings: (data: unknown) =>
		request<{ imported: string[] }>('POST', '/api/settings/import', data),
	installDefaults: () => request<InstallDefaults>('GET', '/api/install/defaults'),
	installCheck: (choices: InstallChoices) =>
		request<InstallReport>('GET', `/api/install/check?${installQuery(choices)}`),
	installRelease: () => request<{ version: string }>('GET', '/api/install/release'),
	installJob: () => request<InstallJob>('GET', '/api/install/job'),
	startInstall: (plan: InstallPlan) => request<InstallJob>('POST', '/api/install/job', plan),
	lowerDbcache: () => request<{ dbcache_mib: number }>('POST', '/api/install/dbcache'),
	updates: (refresh = false) =>
		request<UpdatesView>('GET', `/api/updates${refresh ? '?refresh=true' : ''}`),
	startUpdate: (software: Software, minSignatures?: number) =>
		request<InstallJob>(
			'POST',
			`/api/updates/${software}`,
			minSignatures === undefined ? {} : { min_signatures: minSignatures }
		),
	rollback: (software: Software, version: string) =>
		request<void>('POST', `/api/updates/${software}/rollback`, { version }),
	mirianUpdate: (refresh = false) =>
		request<MirianUpdate>('GET', `/api/mirian/update${refresh ? '?refresh=true' : ''}`),
	startMirianUpdate: (version: string) =>
		request<MirianUpdateJob>('POST', '/api/mirian/update', { version }),
	alerts: () => request<AlertsOverview>('GET', '/api/alerts'),
	saveAlertRules: (rules: AlertRules) => request<AlertRules>('PUT', '/api/alerts/rules', rules),
	createChannel: (channel: ChannelInput) =>
		request<AlertChannel>('POST', '/api/alerts/channels', channel),
	updateChannel: (id: number, channel: ChannelInput) =>
		request<AlertChannel>('PUT', `/api/alerts/channels/${id}`, channel),
	deleteChannel: (id: number) => request<void>('DELETE', `/api/alerts/channels/${id}`),
	testChannel: (id: number, language: AlertLanguage) =>
		request<{ sent: true }>('POST', `/api/alerts/channels/${id}/test`, { language }),
	audit: (before?: number) =>
		request<{ entries: AuditEntry[]; next_before: number | null }>(
			'GET',
			`/api/audit${before ? `?before=${before}` : ''}`
		)
};
