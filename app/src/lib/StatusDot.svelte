<script lang="ts">
  // The "ah." full stop as the health status (branding round 5): fine = one blue dot ("ah."), fixing = three dots that
  // pulse in turn ("ah..."), needs a look = amber diamond. Shape carries the state as well as colour; sizes follow the
  // brand's status glyph (ah-icons.js). Decorative: the text next to it says the state.
  import type { TrayState } from "./api";
  let { state, size = 16 }: { state: TrayState; size?: number } = $props();
</script>

<svg class="sd {state}" viewBox="0 0 16 16" width={size} height={size} aria-hidden="true">
  {#if state === "ok"}
    <circle class="fill" cx="8" cy="8" r="4.6" />
  {:else if state === "fixing"}
    {#each [3, 8, 13] as cx}<circle class="fill dot" {cx} cy="8" r="2" />{/each}
  {:else}
    <polygon class="look" points="8,2.5 13.5,8 8,13.5 2.5,8" />
  {/if}
</svg>

<style>
  .sd { flex: none; overflow: visible; }
  .fill { fill: var(--acc); }
  .look { fill: var(--dot-look); stroke: var(--dot-look-edge); stroke-width: 1; stroke-linejoin: round; }
  @media (prefers-reduced-motion: no-preference) {
    .dot { animation: pulse 1.2s ease-in-out infinite; }
    .dot:nth-child(2) { animation-delay: 0.2s; }
    .dot:nth-child(3) { animation-delay: 0.4s; }
  }
  @keyframes pulse { 50% { opacity: 0.5; } }
  @media (forced-colors: active) {
    .fill, .look { fill: CanvasText; stroke: none; }
  }
</style>
