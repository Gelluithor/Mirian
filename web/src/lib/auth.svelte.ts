import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import {
	api,
	setUnauthorizedHandler,
	type AuthState,
	type RemoteWay,
	type UserInfo
} from './api.js';

let state = $state<AuthState | null>(null);

/** Session state shared by the whole app. */
export const auth = {
	get loaded(): boolean {
		return state !== null;
	},
	get setupRequired(): boolean {
		return state?.setup_required ?? false;
	},
	get user(): UserInfo | null {
		return state?.user ?? null;
	},
	get tlsFingerprint(): string | null {
		return state?.tls_fingerprint ?? null;
	},

	/** Remote access that is on, shown in the header. */
	get remoteAccess(): RemoteWay[] {
		return state?.remote_access ?? [];
	},

	set remoteAccess(active: RemoteWay[]) {
		if (state) state = { ...state, remote_access: active };
	},

	async refresh(): Promise<void> {
		state = await api.authState();
	},

	signedIn(user: UserInfo) {
		state = {
			setup_required: false,
			user,
			tls_fingerprint: state?.tls_fingerprint ?? null,
			remote_access: state?.remote_access ?? []
		};
		// The header learns about remote access from the server.
		void this.refresh().catch(() => undefined);
	},

	async logout(): Promise<void> {
		await api.logout();
		this.signedOut();
	},

	async logoutAll(): Promise<void> {
		await api.logoutAll();
		this.signedOut();
	},

	signedOut() {
		if (state) state = { ...state, user: null };
		void goto(resolve('/login'));
	}
};

setUnauthorizedHandler(() => auth.signedOut());
