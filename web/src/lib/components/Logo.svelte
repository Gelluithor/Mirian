<script lang="ts">
	let { size = 28 }: { size?: number } = $props();
	// Each instance needs its own gradient id: several logos can be on one page.
	const uid = $props.id();
	const gradient = `mirian-gold-${uid}`;
</script>

<svg class="logo" viewBox="0 0 64 64" width={size} height={size} aria-hidden="true">
	<defs>
		<linearGradient id={gradient} x1="0" y1="0" x2="1" y2="1">
			<stop offset="0" stop-color="#fbcf5a" />
			<stop offset="0.5" stop-color="#f2a93b" />
			<stop offset="1" stop-color="#e5861a" />
		</linearGradient>
	</defs>
	<circle cx="32" cy="32" r="31" fill="url(#{gradient})" />
	<circle class="rim" cx="32" cy="32" r="24.5" />
	<path class="block" d="M32 17.5 44.5 24.75v14.5L32 46.5 19.5 39.25v-14.5Z" />
	<path class="edges" d="M19.5 24.75 32 32l12.5-7.25M32 32v14.5" />
</svg>

<style>
	.rim {
		fill: none;
		stroke: #fff;
		stroke-opacity: 0.6;
		stroke-width: 2.2;
	}
	.block {
		fill: #fff;
	}
	.edges {
		fill: none;
		stroke: #ee9a2a;
		stroke-width: 3;
		stroke-linejoin: round;
	}
</style>
