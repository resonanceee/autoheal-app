<script lang="ts">
  // Ask Autoheal's card of big files (issue #48): each file with its folder, size and date, none ticked; the ticked
  // ones go to the Trash (Windows: the Recycle Bin) with Undo, or are copied first to a drive or folder the user picks.
  // The buttons are the real choices; the answer is `trash:<ids>`, `copy:<ids>|<folder>` or `keep`.
  import { untrack } from "svelte";
  import type { NeedsUser } from "./api";
  import { openFile, pickFolder } from "./api";
  import { joinPath } from "./opensafe";
  import { sizeText } from "./found";
  import Icon from "./Icon.svelte";
  import type { Strings } from "./i18n/en";

  let { need, s, active, onreply }: { need: NeedsUser; s: Strings; active: boolean; onreply: (value: string) => void } = $props();
  const files = $derived(need.files ?? []);
  // Copied already: the user picked these, so they stay ticked for the move. Each card is its own component.
  let picked = $state<string[]>(untrack(() => (need.copied ? files.map((f) => f.id) : [])));
  let choosing = $state(false);
  const bytes = $derived(files.filter((f) => picked.includes(f.id)).reduce((n, f) => n + f.size, 0));
  const total = $derived(files.reduce((n, f) => n + f.size, 0));
  const win = typeof document !== "undefined" && document.documentElement.dataset.os === "windows";
  const day = (w?: string | null) => (w ? new Date(w).toLocaleDateString(s.locale, { day: "numeric", month: "short", year: "numeric" }) : "");
  const ids = () => picked.join(",");
  async function other() {
    const dir = await pickFolder().catch(() => null);
    if (dir) onreply(`copy:${ids()}|${dir}`);
  }
</script>

<ul class="files">
  {#each files as f (f.id)}
    <!-- The checkbox picks; a click on the file itself opens it to check what it is (programs only show in their folder). -->
    <li class:on={picked.includes(f.id)}>
      <input type="checkbox" value={f.id} bind:group={picked} disabled={!active} aria-label={f.name} />
      <button class="open" onclick={() => openFile(joinPath(f.from, f.name)).catch(() => {})}>
        <span class="tile" aria-hidden="true"><Icon name={f.video ? "camera" : "file"} /></span>
        <span class="what">
          <b>{f.name}</b>
          <small>{f.from}</small>
          <small>{sizeText(f.size)}{f.when ? ` · ${day(f.when)}` : ""}</small>
        </span>
      </button>
    </li>
  {/each}
</ul>
<p class="total" aria-live="polite">{picked.length ? s.trash.picked(s.recover.files(picked.length), sizeText(bytes)) : s.trash.total(sizeText(total))}</p>
{#if active}
  {#if choosing}
    <div class="chips" role="group" aria-label={s.trash.copyTo}>
      <span class="to">{s.trash.copyTo}</span>
      {#each need.destinations ?? [] as d (d.path)}
        <button class="chip big" onclick={() => onreply(`copy:${ids()}|${d.path}`)}>{d.name}</button>
      {/each}
      <button class="chip big" onclick={other}>{s.trash.other}</button>
    </div>
  {:else}
    <div class="chips" role="group" aria-label={need.prompt}>
      <button class="chip big yes" disabled={!picked.length} onclick={() => onreply(`trash:${ids()}`)}>{win ? s.trash.moveBin : s.trash.move}</button>
      {#if !need.copied}<button class="chip big" disabled={!picked.length} onclick={() => (choosing = true)}>{s.trash.copy}</button>{/if}
      <button class="chip big" onclick={() => onreply("keep")}>{s.trash.keep}</button>
    </div>
  {/if}
{/if}

<style>
  .files { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; }
  .files li { display: flex; align-items: flex-start; gap: 10px; padding: 10px 12px; border-radius: var(--r); border: 1px solid var(--hair); background: var(--cardm); }
  .files li.on { border-color: var(--acc); }
  .files input { width: 18px; height: 18px; margin: 7px 0 0; flex: none; accent-color: var(--acc); cursor: pointer; }
  .files input:disabled { cursor: default; }
  .open { flex: 1; min-width: 0; display: flex; align-items: flex-start; gap: 10px; padding: 0; border: 0; background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; }
  .open:hover b, .open:focus-visible b { text-decoration: underline; }
  .tile { width: 32px; height: 32px; border-radius: 8px; flex: none; display: grid; place-items: center; background: var(--acc-soft); color: var(--acc); }
  .what { flex: 1; display: grid; min-width: 0; }
  b { font-weight: 600; overflow-wrap: anywhere; }
  small { color: var(--w-sub); font-size: 13.5px; overflow-wrap: anywhere; }
  .total { margin: 0; color: var(--w-sub); font-variant-numeric: tabular-nums; }
  .chips { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; }
  .to { color: var(--w-sub); font-weight: 600; margin-right: 2px; }
  .chip.big { min-height: 44px; padding: 0 22px; font-weight: 600; font-size: 15px; }
  .chip:disabled { opacity: 0.55; cursor: not-allowed; }
</style>
