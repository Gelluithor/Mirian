import { ApiError } from './api.js';

/**
 * Runs actions that may need a recent password entry. When the server answers
 * `reauth_required`, `open` becomes true (bind it to a ReauthSheet) and the action is
 * retried once the password has been confirmed. Other errors go to `onError`.
 */
export class Reauth {
	open = $state(false);
	#retry: (() => void) | null = null;

	async run(action: () => Promise<void>, onError: (error: unknown) => void): Promise<void> {
		try {
			await action();
		} catch (error) {
			if (error instanceof ApiError && error.code === 'reauth_required') {
				this.#retry = () => void this.run(action, onError);
				this.open = true;
			} else {
				onError(error);
			}
		}
	}

	/** Call from the sheet's `onconfirmed`. */
	confirmed() {
		const retry = this.#retry;
		this.#retry = null;
		retry?.();
	}
}
