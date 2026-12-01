<script lang="ts">
  // The glass result orb: one glance tells the state. Decorative; headings carry the meaning.
  import Icon from "./Icon.svelte";
  import type { IconName } from "./icons";
  type Tone = "working" | "ok" | "warn" | "bad" | "info" | "ask" | "calm";
  let { tone, size = 96 }: { tone: Tone; size?: number } = $props();
  const glyph: Record<Tone, IconName | null> = { working: null, ok: "check", warn: "warn", bad: "warn", info: "restart", ask: "ask", calm: "dash" };
</script>

<span class="orb {tone}" style="--size:{size}px" aria-hidden="true">
  {#if glyph[tone]}<Icon name={glyph[tone]!} />{/if}
</span>

<style>
  .orb {
    --c: var(--acc);
    --soft: var(--acc-soft);
    width: var(--size);
    height: var(--size);
    flex: none;
    border-radius: 50%;
    display: grid;
    place-items: center;
    color: var(--c);
    background: radial-gradient(circle at 35% 30%, var(--spec), transparent 55%), var(--soft);
    border: 1px solid var(--edge);
    box-shadow: inset 0 1px 0 var(--spec), 0 10px 28px var(--soft);
  }
  .ok { --c: var(--ok); --soft: var(--ok-soft); }
  .warn { --c: var(--warn); --soft: var(--warn-soft); }
  .bad { --c: var(--bad); --soft: var(--bad-soft); }
  .orb :global(.ic) { width: 45%; height: 45%; stroke-width: 2.4; }
  .working { animation: breathe 2.6s ease-in-out infinite; }
  .working::after {
    content: "";
    width: 46%;
    height: 46%;
    border-radius: 50%;
    border: 3px solid var(--acc-soft);
    border-top-color: var(--c);
    animation: spin 1.1s linear infinite;
  }
  @keyframes breathe { 50% { transform: scale(0.95); } }
  @keyframes spin { to { transform: rotate(1turn); } }
  /* Dark (Graphite): no specular or halo, a tinted ring instead; they fog up on Mica. */
  :global(:where([data-theme="dark"])) .orb { background: var(--soft); box-shadow: none; border: 1.5px solid color-mix(in srgb, var(--c) 40%, transparent); }
  @media (prefers-reduced-motion: reduce) {
    .working, .working::after { animation: none; }
  }
  @media (forced-colors: active) {
    .orb { forced-color-adjust: none; border: 2px solid CanvasText; background: Canvas; color: CanvasText; }
  }
</style>
