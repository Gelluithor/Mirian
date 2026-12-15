import type { Component } from 'svelte';
import Bell from '@lucide/svelte/icons/bell';
import Bitcoin from '@lucide/svelte/icons/bitcoin';
import DatabaseZap from '@lucide/svelte/icons/database-zap';
import Ellipsis from '@lucide/svelte/icons/ellipsis';
import LayoutDashboard from '@lucide/svelte/icons/layout-dashboard';
import ScrollText from '@lucide/svelte/icons/scroll-text';
import Settings from '@lucide/svelte/icons/settings';
import { resolve } from '$app/paths';
import type { MessageKey } from './i18n/messages';

export type NavHref =
	| '/'
	| '/bitcoin'
	| '/bitcoin/config'
	| '/electrs'
	| '/electrs/config'
	| '/logs'
	| '/alerts'
	| '/settings'
	| '/settings/audit'
	| '/settings/node'
	| '/settings/two-factor'
	| '/settings/remote'
	| '/more';

export interface NavItem {
	href: NavHref;
	label: MessageKey;
	icon: Component;
}

/** Sidebar sections (desktop). */
export const sidebarItems: NavItem[] = [
	{ href: '/', label: 'nav.overview', icon: LayoutDashboard },
	{ href: '/bitcoin', label: 'nav.bitcoin', icon: Bitcoin },
	{ href: '/electrs', label: 'nav.electrs', icon: DatabaseZap },
	{ href: '/logs', label: 'nav.logs', icon: ScrollText },
	{ href: '/alerts', label: 'nav.alerts', icon: Bell },
	{ href: '/settings', label: 'nav.settings', icon: Settings }
];

/** Tab bar (mobile): at most five tabs, the rest under "More", as on iOS. */
export const tabItems: NavItem[] = [
	...sidebarItems.slice(0, 4),
	{ href: '/more', label: 'nav.more', icon: Ellipsis }
];

export const moreItems: NavItem[] = sidebarItems.slice(4);

/** Whether `href` is the active section for `pathname`. */
export function isActive(href: string, pathname: string): boolean {
	if (href === '/') return pathname === '/';
	if (href === '/more')
		return moreItems.some((item) => isActive(item.href, pathname)) || pathname === '/more';
	return pathname === href || pathname.startsWith(`${href}/`);
}

/** Resolves a navigation target to a URL path (respects the app base path). */
export function navUrl(href: NavHref): string {
	return resolve(href);
}
