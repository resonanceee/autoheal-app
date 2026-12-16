<script lang="ts" module>
  /** `past`: a finished run that didn't fix anything, shown neutrally (no alarm colour for something already read).
   *  `act`: a quiet link at the row's end (Undo on a change). */
  export interface Row {
    state: "ok" | "bad" | "warn" | "wait" | "step" | "info" | "past";
    text: string;
    end?: string;
    act?: { label: string; onclick: () => void; disabled?: boolean };
    /** The whole row opens something (a "Recently" row: its History entry). */
    open?: () => void;
  }
</script>

<script lang="ts">
  // A grouped list (Windows 11 settings style): status tile, text, optional right-hand note.
  import Icon from "./Icon.svelte";
  import UiText from "./UiText.svelte";
  import { t } from "./strings.svelte";
  /** `current`: the step shown right now (a guide playing along), highlighted. */
  let { rows, small = false, label, current }: { rows: Row[]; small?: boolean; label?: string; current?: number } = $props();
</script>

<ul class="group" class:small aria-label={label}>
  {#each rows as r, i}
    <li class="row" class:on={current === i} aria-current={current === i ? "step" : undefined}>
      {#if r.open}<button class="row open" onclick={r.open}>{@render body(r, i)}</button>{:else}{@render body(r, i)}{/if}
    </li>
  {/each}
</ul>

{#snippet body(r: Row, i: number)}
      <!-- One step alone gets no number (issue #49). -->
      <span class="tile {r.state}" aria-hidden="true">
        {#if r.state === "ok"}<Icon name="check" />
        {:else if r.state === "bad"}<Icon name="x" />
        {:else if r.state === "warn"}<Icon name="warn" />
        {:else if r.state === "step"}{#if rows.length > 1}{i + 1}{:else}<Icon name="chevron" />{/if}
        {:else if r.state === "info"}<Icon name="chevron" />
        {:else if r.state === "past"}<Icon name="dash" />
        {:else}<span class="spin"></span>{/if}
      </span>
      <span class="text">
        {#if r.state === "ok" || r.state === "bad"}<span class="sr-only">{r.state === "ok" ? t.rowOk : t.rowProblem}</span>{/if}
        <UiText text={r.text} />
      </span>
      {#if r.end}<span class="end">{r.end}</span>{/if}
      {#if r.act}<button class="act" onclick={r.act.onclick} disabled={r.act.disabled} aria-label="{r.act.label}: {r.text}">{r.act.label}</button>{/if}
{/snippet}

<style>
  ul { list-style: none; margin: 0; padding: 0; }
  .row { display: flex; align-items: center; gap: 12px; padding: 11px 14px; min-height: 48px; }
  .row + .row { border-top: 1px solid var(--hair); }
  .row:has(> .open) { padding: 0; }
  .open { width: 100%; background: none; border: 0; border-radius: inherit; text-align: left; font: inherit; color: inherit; }
  .open:hover { background: var(--row-hover); }
  .open:active { background: var(--row-press); }
  .small .row { padding: 8px 12px; min-height: 40px; font-size: 15px; }
  .text { min-width: 0; flex: 1 1 0; }
  /* At most half the row: a long note (speed "0.5 Mbps, was 15 Mbps" at large text) wraps, never runs over the label. */
  .end { margin-left: auto; color: var(--chev); font-size: 14px; text-align: right; flex: 0 1 auto; max-width: 50%; }
  /* Quiet: a text link, never a button shape. */
  .act {
    margin-left: auto; flex: none; background: none; border: 0; padding: 6px 8px; border-radius: 8px;
    color: var(--acc); font-size: 14px; font-weight: 600;
  }
  /* A phone at large text: the link (Undo) goes under the line, never squeezing it to a word per line. */
  :global([data-phone]) .row:has(.act) { flex-wrap: wrap; }
  :global([data-phone]) .row:has(.act) .text { flex-basis: calc(100% - 40px); }
  .act:hover:not(:disabled) { background: var(--row-hover); }
  .act:disabled { color: var(--w-sub); cursor: not-allowed; }
  .tile {
    width: 28px; height: 28px; border-radius: 7px; flex: none; display: grid; place-items: center;
    background: var(--acc-soft); color: var(--acc); font-weight: 700; font-size: 14px;
  }
  .tile :global(.ic) { width: 16px; height: 16px; stroke-width: 2.4; }
  .on { background: var(--row-hover); }
  .on .tile { background: var(--acc-fill); color: var(--on-acc); }
  .ok { background: var(--ok-soft); color: var(--ok); }
  .bad { background: var(--bad-soft); color: var(--bad); }
  .warn { background: var(--warn-soft); color: var(--warn); }
  .past { background: var(--hair); color: var(--w-sub); }
  .spin { width: 14px; height: 14px; border-radius: 50%; border: 2px solid var(--acc-soft); border-top-color: var(--acc); animation: spin 1s linear infinite; }
  @keyframes spin { to { transform: rotate(1turn); } }
  @media (prefers-reduced-motion: reduce) { .spin { animation: none; } }
</style>
