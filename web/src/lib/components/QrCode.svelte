<script lang="ts">
	import { encode } from 'uqr';

	/** QR code drawn as one SVG path (no inline HTML, so it works under a strict CSP). */
	let { text, label, size = 168 }: { text: string; label: string; size?: number } = $props();

	const qr = $derived(encode(text, { ecc: 'M', border: 2 }));
	const path = $derived(
		qr.data.flatMap((row, y) => row.map((dark, x) => (dark ? `M${x} ${y}h1v1h-1z` : ''))).join('')
	);
</script>

<svg
	class="qr"
	width={size}
	height={size}
	viewBox={`0 0 ${qr.size} ${qr.size}`}
	role="img"
	aria-label={label}
	shape-rendering="crispEdges"
>
	<rect width={qr.size} height={qr.size} fill="#fff" />
	<path d={path} fill="#000" />
</svg>

<style>
	.qr {
		border-radius: var(--radius-medium, 10px);
		flex-shrink: 0;
	}
</style>
