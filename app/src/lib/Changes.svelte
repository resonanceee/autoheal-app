<script lang="ts">
  // "What Autoheal changed" on a result. Undo is a quiet link: on the change itself when there is one; several are
  // undone together, newest first, by one link under them (a later change may rely on an earlier one).
  import Rows from "./Rows.svelte";
  import { actionRows, type Run } from "./run.svelte";
  import { answerStrings } from "./strings.svelte";
  let { run, onundo, small = false }: { run: Run; onundo?: () => void; small?: boolean } = $props();
  // The answer's own language (issue #29).
  const t = $derived(answerStrings(run.result));
  const busy = $derived(run.undo === "busy");
  const undo = $derived(!!onundo && run.canUndo);
  const rows = $derived.by(() => {
    const r = actionRows(run.result!);
    if (undo && r.length === 1) r[0].act = { label: busy ? t.undoing : t.undoChange, onclick: onundo!, disabled: busy };
    return r;
  });
</script>

<h2 class="label">{t.whatIDid}</h2>
<Rows {rows} {small} label={t.whatIDid} />
{#if undo && rows.length > 1}
  <button class="undo" onclick={onundo} disabled={busy}>{busy ? t.undoing : t.undoAll}</button>
{/if}

<style>
  .label { margin-bottom: -4px; }
  .undo {
    justify-self: end; background: none; border: 0; padding: 6px 8px; border-radius: 8px; margin-top: -6px;
    color: var(--acc); font-size: 14px; font-weight: 600;
  }
  .undo:hover:not(:disabled) { background: var(--row-hover); }
  .undo:disabled { color: var(--w-sub); cursor: not-allowed; }
</style>
