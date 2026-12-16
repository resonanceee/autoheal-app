<script lang="ts">
  import * as api from "./api";
  import { save, shortWhen, when } from "./report";
  import Icon from "./Icon.svelte";
  import Rows from "./Rows.svelte";
  import Tips from "./Tips.svelte";
  import { checkRows, pastOutcome, pastState, stepRows } from "./run.svelte";
  import { catText, osName, t } from "./strings.svelte";
  import { fileName } from "./savedfile";
  import { tick } from "svelte";

  /** `focus`: a run_id whose entry opens and takes focus (a result's "Details" link). */
  // `onreport`: "Report a problem" about that run; missing: no button.
  // `chat`: an Ask Autoheal entry's way back to the chat (continue it, or a new chat about it); null: none.
  let { focus = null, onreport, chat }: { focus?: string | null; onreport?: (r: api.Result) => void; chat?: (r: api.Result) => { label: string; run: () => void } | null } = $props();

  let runs = $state<api.Result[] | null>(null);
  let notes = $state<Record<string, string>>({});
  api.history().then(async (r) => {
    runs = r;
    if (!focus) return;
    await tick();
    const el = document.getElementById("run-" + focus)?.querySelector("summary");
    el?.scrollIntoView({ block: "nearest" });
    el?.focus();
  }, () => (runs = []));

  let busy = $state<string | null>(null);

  async function undoOne(r: api.Result) {
    busy = r.run_id;
    try {
      const back = await api.rollback(r.run_id);
      // macOS asks for the user's approval to put it back: its line, nothing marked undone yet.
      if (back?.status === "needs_user") {
        notes[r.run_id] = back.summary;
        busy = null;
        return;
      }
      // Trust the service's updated actions; fall back to marking them undone if it sent none.
      r.actions = back?.actions ?? r.actions.map((a) => (a.status === "applied" ? { ...a, status: "rolled_back" } : a));
      delete saved[r.run_id];
      notes[r.run_id] = t.undone;
    } catch {
      delete saved[r.run_id]; // the reveal button goes with the save note only
      notes[r.run_id] = t.undoFailed;
    }
    busy = null;
  }

  /** Where each saved report went, for "Show in Finder" (the path itself is never shown). */
  let saved = $state<Record<string, string>>({});

  async function saveOne(r: api.Result) {
    try {
      saved[r.run_id] = await save(r);
      notes[r.run_id] = t.savedTo(fileName(saved[r.run_id]));
    } catch {
      delete saved[r.run_id];
      notes[r.run_id] = t.saveFailed;
    }
  }
</script>

{#if runs && runs.length === 0}
  <p class="empty">{t.historyEmpty}</p>
{:else if runs}
  <ul class="group">
    {#each runs as r (r.run_id)}
      <li>
        <details id="run-{r.run_id}" open={r.run_id === focus}>
          <summary>
            <span class="tile {pastState(r)}" aria-hidden="true"><Icon name={pastState(r) === "ok" ? "check" : "dash"} /></span>
            <span class="head">
              <b>{catText(r.category).label}: {t.outcome[pastOutcome(r)]}</b>
              <span class="sum">{r.summary}</span>
            </span>
            <span class="end" title={when(r)}>{shortWhen(r)}</span>
          </summary>
          <div class="body">
            <p class="when">{when(r)}</p>
            {#if r.details}
              <h3 class="label">{t.details}</h3>
              <p class="details">{r.details}</p>
            {/if}
            {#if r.findings.length}
              <h3 class="label">{t.historyChecked}</h3>
              <Rows small rows={checkRows(r)} />
            {/if}
            {#if r.actions.length}
              <h3 class="label">{t.historyChanged}</h3>
              <Rows small rows={r.actions.map((a) => ({ state: a.status === "failed" ? "bad" : "ok", text: a.summary + t.actionStatus[a.status] }))} />
            {/if}
            {#if r.steps_for_user.length}
              <h3 class="label">{t.historySteps}</h3>
              <Rows small rows={stepRows(r.steps_for_user)} />
            {/if}
            {#if (r.status === "healthy" || r.status === "fixed") && r.tips?.length}<Tips category={r.category} tips={r.tips} small />{/if}
            <div class="actions">
              {#if chat?.(r)}{@const c = chat(r)!}<button class="btn primary" onclick={c.run}>{c.label}</button>{/if}
              {#if r.actions.some((a) => a.status === "applied")}
                <button class="btn" onclick={() => undoOne(r)} disabled={busy === r.run_id}>{busy === r.run_id ? t.undoing : t.undo}</button>
              {/if}
              <button class="btn" onclick={() => saveOne(r)}>{t.saveReport}</button>
              {#if onreport}<button class="btn" onclick={() => onreport(r)}>{t.report.action}</button>{/if}
            </div>
            {#if notes[r.run_id]}
              <p role="status" class="note">
                {notes[r.run_id]}
                {#if saved[r.run_id]}
                  <button class="btn" onclick={() => api.revealFile(saved[r.run_id]).catch(console.error)}>{t.showIn(osName)}</button>
                {/if}
              </p>
            {/if}
          </div>
        </details>
      </li>
    {/each}
  </ul>
{/if}

<style>
  ul { list-style: none; padding: 0; margin: 0; }
  li + li { border-top: 1px solid var(--hair); }
  summary { display: flex; gap: 14px; align-items: center; padding: 12px 16px; min-height: 60px; cursor: pointer; list-style: none; }
  summary::-webkit-details-marker { display: none; }
  summary:hover { background: var(--hair); }
  .head { display: grid; min-width: 0; }
  .sum { color: var(--w-sub); font-size: 14.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  details[open] .sum { white-space: normal; }
  .end { margin-left: auto; color: var(--chev); font-size: 14px; white-space: nowrap; }
  .tile { width: 30px; height: 30px; border-radius: 8px; flex: none; display: grid; place-items: center; background: var(--acc-soft); color: var(--acc); }
  .tile :global(.ic) { width: 16px; height: 16px; stroke-width: 2.4; }
  .ok { background: var(--ok-soft); color: var(--ok); }
  .past { background: var(--hair); color: var(--w-sub); }
  .body { padding: 0 16px 16px 60px; display: grid; gap: 10px; }
  .when, .note { color: var(--w-sub); margin: 0; font-size: 14px; }
  .details { margin: 0; font-size: 14.5px; }
  .note { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  h3.label { font-size: 13px; margin: 4px 2px -4px; }
  .actions { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 4px; }
  .empty { color: var(--w-sub); }
</style>
