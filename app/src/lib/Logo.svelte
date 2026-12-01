<script lang="ts">
  // The "ah." mark (branding round 5, icon 4), drawn inline so it is vector at every size and scale (no image file
  // rasterised and scaled). Strokes, no font; the full stop is the status light. `size`: width in px. Decorative: the
  // text beside it names Autoheal. 16 px and below use the small cut (heavier strokes), above that the regular cut.
  import { look } from "./theme.svelte";
  let { size }: { size: number } = $props();
  const small = $derived(size <= 16);
  const w = $derived(small ? 9.5 : 7.4);
</script>

<!-- Width-only sizing: the height follows the viewBox, so the mark is never letterboxed off the pixel grid. -->
<svg class="logo-mark" viewBox="0 8 71 46" width={size} height={(size * 46) / 71} aria-hidden="true">
  <g fill="none" stroke={look.dark ? "#eef1f6" : "#16181d"} stroke-width={w} stroke-linecap="round" stroke-linejoin="round">
    <circle cx="14.5" cy="39.4" r={small ? 9.2 : 9.6} />
    <path d="M24.1 29.8V49" />
    <path d="M35 13V49M35 40c0-6.4 4.3-10.2 9.4-10.2S53.8 33.4 53.8 40V49" />
  </g>
  <circle cx="64.5" cy="46" r={small ? 5.6 : 4.9} fill={look.dark ? "#60cdff" : "#0b6bcb"} />
</svg>

<style>
  .logo-mark { display: block; flex: none; }
</style>
