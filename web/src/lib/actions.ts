/**
 * Sets an element's width as a percentage through the CSSOM. The Content Security
 * Policy forbids inline `style` attributes, but changing `element.style` from a
 * script is allowed.
 */
export function widthPercent(node: HTMLElement, percent: number) {
	const apply = (value: number) => {
		node.style.width = `${String(Math.min(100, Math.max(0, value)))}%`;
	};
	apply(percent);
	return { update: apply };
}
