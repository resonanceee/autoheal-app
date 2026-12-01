<script lang="ts">
  // Where Autoheal's dot is. Windows: the ^ overflow next to the clock, and the dot dragged from it onto the taskbar.
  // macOS: the menu bar with the notch in the middle and the dot on the right. Drawn, not screenshots; colours follow
  // the theme.
  import { t } from "./strings.svelte";
  let { os = "windows" }: { os?: string } = $props();
</script>

{#if os === "macos"}
  <svg class="pic" viewBox="0 0 320 70" role="img" aria-label={t.tour.tray.mac.picture}>
    <!-- menu bar: menus on the left, status items on the right, the notch in the middle -->
    <rect class="bar" x="0" y="6" width="320" height="24" rx="6" />
    <g class="other">
      <rect x="10" y="15" width="6" height="6" rx="2" />
      <rect x="24" y="15" width="20" height="6" rx="3" />
      <rect x="50" y="15" width="16" height="6" rx="3" />
      <rect x="72" y="15" width="22" height="6" rx="3" />
      <rect x="182" y="12" width="12" height="12" rx="3" />
      <rect x="200" y="12" width="12" height="12" rx="3" />
    </g>
    <path class="notch" d="M112 6h56v14a10 10 0 0 1-10 10h-36a10 10 0 0 1-10-10z" />
    <circle class="dot" cx="226" cy="18" r="4" />
    <!-- Control Center: two toggles -->
    <g class="sys">
      <path d="M241 14.5h10M241 21.5h10" />
      <circle cx="249" cy="14.5" r="1.6" />
      <circle cx="243" cy="21.5" r="1.6" />
    </g>
    <text class="clock" x="287" y="22" text-anchor="middle">12:30</text>
    <!-- point at the dot -->
    <circle class="hot" cx="226" cy="18" r="10" />
    <path class="drag" d="M226 62C226 50 226 40 226 32" />
    <path class="drag head" d="M221 37l5-6 5 6" />
  </svg>
{:else}
  <svg class="pic" viewBox="0 0 320 124" role="img" aria-label={t.tour.tray.picture}>
    <!-- taskbar -->
    <rect class="bar" x="0" y="94" width="320" height="30" rx="6" />
    <g class="sys">
      <path d="M232 112l5-5 5 5" />
      <path d="M253 109a7 7 0 0 1 10 0M255.5 111.5a3.5 3.5 0 0 1 5 0" />
      <path d="M269 106h3l4-3v12l-4-3h-3z" />
    </g>
    <text class="clock" x="299" y="113" text-anchor="middle">12:30</text>
    <rect class="hot" x="226" y="97" width="22" height="24" rx="4" />
    <!-- the overflow it opens -->
    <rect class="pop" x="193" y="8" width="88" height="64" rx="8" />
    <g class="other">
      <rect x="235" y="20" width="14" height="14" rx="3" />
      <rect x="257" y="20" width="14" height="14" rx="3" />
      <rect x="213" y="46" width="14" height="14" rx="3" />
      <rect x="235" y="46" width="14" height="14" rx="3" />
    </g>
    <circle class="dot" cx="212" cy="27" r="4.5" />
    <!-- drag it out, next to the ^ -->
    <path class="drag" d="M204 35C186 56 184 80 200 100" />
    <path class="drag head" d="M194 95l6 6 3-8" />
    <circle class="dot ghost" cx="211" cy="109" r="4.5" />
  </svg>
{/if}

<style>
  .pic { width: 100%; max-width: 360px; height: auto; color: var(--w-sub); }
  .bar { fill: var(--hair); stroke: var(--card-stroke); }
  .sys path, .other rect { fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
  .sys path:first-child { stroke: var(--w-fg); stroke-width: 2; }
  .sys circle { fill: var(--surface); stroke: var(--w-fg); stroke-width: 1.5; }
  .clock { fill: currentColor; font: 600 10px var(--f-text); }
  .hot { fill: none; stroke: var(--acc); stroke-width: 1.5; }
  .pop { fill: var(--surface); stroke: var(--card-stroke); filter: drop-shadow(0 4px 8px rgba(0, 0, 0, 0.18)); }
  .other rect { opacity: 0.6; }
  .notch { fill: #000; }
  .dot { fill: var(--acc); }
  .ghost { opacity: 0.9; }
  .drag { fill: none; stroke: var(--acc); stroke-width: 1.8; stroke-dasharray: 4 4; stroke-linecap: round; }
  .drag.head { stroke-dasharray: none; stroke-linejoin: round; }
  @media (forced-colors: active) {
    .pic { forced-color-adjust: auto; }
  }
</style>
