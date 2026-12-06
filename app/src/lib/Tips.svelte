<script lang="ts">
  // A healthy (or fixed) result's tips, folded: numbered steps for when it still doesn't work although nothing is wrong. Under
  // the steps, "Not what you needed? Tell Autoheal" asks the assistant (only when `onstill` is given: it is online);
  // `hint`: its second line, until it was used once.
  import Icon from "./Icon.svelte";
  import Rows from "./Rows.svelte";
  import { stepRows } from "./run.svelte";
  import { catText, t } from "./strings.svelte";
  import type { Strings } from "./i18n/en";
  /** `s`: the words to use (an answer's own language, issue #29); default the app's. */
  let { category, tips, onstill, small = false, hint = false, s = t }: { category: string; tips: string[]; onstill?: () => void; small?: boolean; hint?: boolean; s?: Strings } =
    $props();
</script>

<details class="tips">
  <summary><Icon name="chevron" />{catText(category, s).stuck}</summary>
  <div class="body">
    <Rows rows={stepRows(tips)} label={catText(category, s).stuck} {small} />
    {#if onstill}<button class="btn tell" onclick={onstill}><span>{s.tellAutoheal}{#if hint}<small>{s.describeLabel}</small>{/if}</span></button>{/if}
  </div>
</details>

<style>
  summary {
    display: inline-flex; align-items: center; gap: 8px; padding: 8px 10px 8px 4px; border-radius: 8px;
    cursor: pointer; list-style: none; font-weight: 600; color: var(--w-fg);
  }
  summary::-webkit-details-marker { display: none; }
  summary:hover { background: var(--hair); }
  summary :global(.ic) { width: 16px; height: 16px; stroke-width: 2.4; color: var(--acc); transition: transform 0.15s; }
  details[open] summary :global(.ic) { transform: rotate(90deg); }
  .body { display: grid; gap: 12px; justify-items: start; margin-top: 8px; }
  .body > :global(ul) { justify-self: stretch; }
  .tell span { display: grid; text-align: left; line-height: 1.25; padding: 4px 0; }
  .tell small { font-weight: 400; font-size: 13px; color: var(--w-sub); }
  @media (prefers-reduced-motion: reduce) { summary :global(.ic) { transition: none; } }
</style>
