<script lang="ts" module>
  /** Windows File Recovery for files named like `query`, from `drive` to E: (the user's USB drive; source and
   *  destination must differ). `extensive`: the slower mode for when regular finds nothing (regular may fail on SSDs). */
  export function winfr(drive: string, query: string, extensive = false) {
    const name = `*${query.replace(/"/g, "")}*`;
    return `winfr ${drive} E: /${extensive ? "extensive" : "regular"} /n ${/\s/.test(name) ? `"${name}"` : name}`;
  }
  // Self-check of the command shape (runs once at module load, dev and prod alike; cheap).
  console.assert(winfr("C:", "budget") === "winfr C: E: /regular /n *budget*" && winfr("D:", 'my "plan"', true) === 'winfr D: E: /extensive /n "*my plan*"', "winfr");
</script>

<script lang="ts">
  // Recover a deleted file or folder: search by part of the name, or compare a place with an earlier copy of it
  // (Windows: restore point, File History; macOS: Time Machine; Linux: snapshots) to see what is gone; copy a find back
  // to the Desktop, or, when nothing is found, honest next steps (Windows SSD: unlikely; HDD: Windows File Recovery;
  // macOS and Linux: gone once out of the Trash) and the cloud recycle bins. macOS first needs Full Disk Access.
  import { onDestroy, onMount, tick } from "svelte";
  import * as api from "./api";
  import FdaGuide from "./FdaGuide.svelte";
  import Icon from "./Icon.svelte";
  import Lamp from "./Lamp.svelte";
  import Rows from "./Rows.svelte";
  import { stepRows } from "./run.svelte";
  import { t } from "./strings.svelte";

  // `start`: the search box filled in (the website demo, or the file the chat heard); `auto`: search for it at once.
  // The demo has no folder to show and no File History to open.
  let { onback, start = "", auto = false }: { onback: () => void; start?: string; auto?: boolean } = $props();
  const demo = import.meta.env.VITE_AUTOHEAL_DEMO === "1";
  const os = document.documentElement.dataset.os;
  const windows = os === "windows";
  const mac = os === "macos";

  const folders = ["anywhere", "desktop", "documents", "downloads", "pictures"] as const;
  // svelte-ignore state_referenced_locally
  let query = $state(start); // only the first value: the visitor edits it from there
  let folder = $state<(typeof folders)[number]>("anywhere");
  let searching = $state(false);
  let error = $state("");
  let res = $state<(api.RecoverSearch & { query: string }) | null>(null); // query: what was searched for
  /** "Show what's missing here": that copy's items gone from the place now (shown instead of the search results). */
  let miss = $state<{ results: api.Found[]; truncated: boolean } | null>(null);
  let comparing = $state(false);
  /** Earlier copies of the chosen place (restore points, File History), newest first. */
  let points = $state<api.RecoverPoint[]>([]);
  let searchNo = 0;
  /** Per result id: what is going on (restore / undo, a folder's progress), the copy made, or why it failed. */
  let copies = $state<Record<string, { busy?: "restore" | "undo"; step?: string; stopping?: boolean; path?: string; run_id?: string; error?: string }>>({});
  /** macOS: false while the service lacks Full Disk Access (the guide shows); undefined elsewhere or not known yet. */
  let fda = $state<boolean | undefined>();
  /** "For next time" (File History, Time Machine): asked first, then opened; or it couldn't be opened. */
  let askNext = $state(false);
  let nextError = $state(false);
  /** Which command was just copied (0 regular, 1 extensive; -1 none). */
  let copied = $state(-1);
  const q = $derived(query.trim());
  const place = $derived(folder === "anywhere" ? undefined : folder);
  const list = $derived(miss ? miss.results : (res?.results ?? []));

  let pointsNo = 0;
  /** `clear`: another place (its old copies go at once); a re-ask after Full Disk Access keeps them until the answer. */
  function loadPoints(clear: boolean) {
    const my = ++pointsNo;
    if (clear) points = [];
    return api.recoverPoints(place).then((r) => {
      if (my !== pointsNo) return;
      points = r.points;
      if (r.full_disk_access !== undefined) fda = r.full_disk_access;
      if (fdaAsk && fda) (fdaAsk = false), search(); // granted while the popup was open: the search it held runs
    }, console.error);
  }
  $effect(() => void loadPoints(true));
  onMount(() => {
    if (auto) search();
  });
  /** Back from System Settings after "Not now": the next search knows whether access is there. */
  const refocus = () => {
    if (fda === false && !searching) loadPoints(false);
  };
  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
  const focus = async (sel: string) => {
    await tick();
    // No scroll jump: the outcome sits right under the form, which stays in view.
    document.querySelector<HTMLElement>(sel)?.focus({ preventScroll: true });
  };

  /** macOS without Full Disk Access: the popup that asks for it (FdaGuide), opened by a search. */
  let fdaAsk = $state(false);
  /** "Not now": search anyway (only Dropbox is readable without the access). */
  const fdaLater = () => ((fdaAsk = false), res?.query !== q && search(true));

  async function search(anyway = false) {
    if (!q || searching) return;
    if (mac && fda === false && !anyway) return void (fdaAsk = true);
    const my = ++searchNo;
    searching = true;
    error = "";
    res = miss = null;
    copies = {};
    askNext = nextError = false;
    if (fda === false) loadPoints(false);
    try {
      const r = await api.recoverSearch(q, folder === "anywhere" ? undefined : folder);
      if (my !== searchNo) return;
      res = { ...r, query: q };
      if (r.full_disk_access !== undefined) fda = r.full_disk_access;
      if (mac && fda === false && !anyway) fdaAsk = true; // not known before this search (an automatic one)
    } catch (e) {
      if (my !== searchNo) return; // stopped
      error = msg(e);
    }
    searching = false;
    focus("#recover-out");
  }

  async function showMissing(pt: api.RecoverPoint) {
    if (searching) return;
    const my = ++searchNo;
    searching = comparing = true;
    error = "";
    res = miss = null;
    copies = {};
    try {
      const r = await api.recoverMissing(place, pt);
      if (my !== searchNo) return;
      miss = r;
    } catch (e) {
      if (my !== searchNo) return; // stopped
      error = msg(e);
    }
    searching = comparing = false;
    focus("#recover-out");
  }

  /** Back to the form, query kept; closing the connection stops the service's search. */
  function stop() {
    searchNo++;
    api.cancel();
    searching = comparing = false;
    focus("#recover-q");
  }
  onDestroy(() => {
    if (searching) api.cancel();
  });

  async function restore(f: api.Found, i: number) {
    copies[f.id] = { busy: "restore" };
    try {
      const c = await api.recoverRestore(f.id, (p) => {
        if (copies[f.id]?.busy === "restore") copies[f.id].step = p.step;
      });
      copies[f.id] = c;
      api.revealFile(c.path).catch(console.error);
      focus(`#hit-${i} .acts .btn`);
    } catch (e) {
      // Stopped: the service removed what it had copied so far.
      copies[f.id] = { error: copies[f.id]?.stopping ? t.recover.stoppedCopy : msg(e) };
      focus(`#hit-${i} > .btn`);
    }
  }

  /** Closing the connection stops a folder's copy; the service then removes the partial copy. */
  function stopCopy(f: api.Found) {
    copies[f.id].stopping = true;
    api.cancel();
  }

  /** Deletes only the copy (the service's rollback of that run); the row offers Restore again. */
  async function undo(f: api.Found, i: number) {
    const c = copies[f.id];
    copies[f.id] = { ...c, busy: "undo", error: undefined };
    try {
      await api.rollback(c.run_id!);
      copies[f.id] = {};
      focus(`#hit-${i} > .btn`);
    } catch (e) {
      copies[f.id] = { ...c, busy: undefined, error: msg(e) };
    }
  }

  /** "28 Nov, 14:00" (the year only when not this one); Dropbox's cache time is only a day. */
  function whenText(f: { when: string; source: string }) {
    const d = new Date(f.when);
    return d.toLocaleString(t.locale, {
      day: "numeric",
      month: "short",
      ...(d.getFullYear() !== new Date().getFullYear() && { year: "numeric" }),
      ...(f.source !== "dropbox_cache" && { hour: "2-digit", minute: "2-digit" }),
    });
  }
  const pointText = (pt: api.RecoverPoint) => (pt.when ? t.recover.source[pt.source](whenText({ when: pt.when, source: pt.source })) : t.recover.fhPoint);
  /** Like Explorer: KB at least, then MB and GB (1024-based). */
  function sizeText(b: number) {
    const i = b < 1024 ** 2 ? 0 : b < 1024 ** 3 ? 1 : 2;
    const n = Math.max(b / 1024 ** (i + 1), i ? 0 : 1);
    return `${n.toLocaleString(t.locale, { maximumFractionDigits: i && n < 10 ? 1 : 0 })} ${t.recover.units[i]}`;
  }
  /** The folder on the Desktop the copy went into ("Recovered by Autoheal"). */
  const parent = (path: string) => path.split(/[\\/]/).slice(-2, -1)[0] ?? "";

  async function copyCmd(n: number) {
    try {
      await navigator.clipboard.writeText(winfr(res!.drive, res!.query, n === 1));
      copied = n;
      setTimeout(() => (copied = -1), 2000);
    } catch {} // no clipboard access: the command stays selectable
  }

  /** What "For next time" offers after nothing was found: File History on Windows, Time Machine on macOS. */
  const nextFor = (r: api.RecoverSearch) =>
    windows && r.file_history === "off"
      ? { title: t.recover.fhNext, open: t.recover.fhOpen, ask: t.recover.fhAsk, failed: t.recover.fhFailed, run: api.openFileHistory }
      : mac && r.time_machine === "off"
        ? { title: t.recover.tmNext, open: t.recover.tmOpen, ask: t.recover.tmAsk, failed: t.recover.tmFailed, run: api.openTimeMachine }
        : null;

  async function openNext(run: () => Promise<void>) {
    askNext = false;
    try {
      await run();
    } catch {
      nextError = true;
    }
  }
</script>

{#snippet hits(items: api.Found[])}
  <ul class="group hits">
    {#each items as f, i (f.id)}
      {@const c = copies[f.id] ?? {}}
      <li id="hit-{i}">
        <span class="tile" aria-hidden="true"><Icon name={f.kind === "folder" ? "folder" : "file"} /></span>
        <span class="what">
          <b id="hit-{i}-name">{f.name}</b>
          <small>{f.from}</small>
          <small>{t.recover.source[f.source]?.(whenText(f)) ?? whenText(f)} · {f.kind === "folder" ? `${t.recover.files(f.files ?? 0)} · ` : ""}{sizeText(f.size)}</small>
          {#if c.path}
            <span class="done" role="status"><Icon name="check" />{t.recover.copied(parent(c.path))}</span>
            <span class="acts">
              {#if !demo}<button class="btn" onclick={() => api.revealFile(c.path!).catch(console.error)}>{t.showInFolder}</button>{/if}
              <button class="btn" onclick={() => undo(f, i)} disabled={c.busy === "undo"}>{c.busy === "undo" ? t.recover.undoing : t.recover.undo}</button>
            </span>
          {/if}
          {#if c.error}<small class="err" role="status">{c.error}</small>{/if}
        </span>
        {#if c.busy === "restore" && c.step}
          <!-- A folder: files copied so far, and Stop (the partial copy is removed). -->
          <span class="prog" role="status">{c.step}</span>
          <button class="btn" onclick={() => stopCopy(f)} disabled={c.stopping} aria-describedby="hit-{i}-name">{t.stop}</button>
        {:else if !c.path}
          <button class="btn" onclick={() => restore(f, i)} disabled={c.busy === "restore"} aria-describedby="hit-{i}-name">
            {c.busy === "restore" ? t.recover.restoring : t.recover.restore}
          </button>
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet cloud(text: string, label: string, link: keyof typeof api.LINKS)}
  <div class="section">
    <p>{text}</p>
    <button class="btn" onclick={() => api.openLink(link).catch(console.error)}>{label}</button>
  </div>
{/snippet}

{#snippet command(cmd: string, n: number)}
  <div class="cmd">
    <code>{cmd}</code>
    <button class="btn" onclick={() => copyCmd(n)}>{copied === n ? t.recover.copiedCmd : t.recover.copy}</button>
  </div>
{/snippet}

{#snippet onedrive(r: api.RecoverSearch)}
  <div class="section">
    <p>{t.recover.onedrive(r.onedrive_business)}</p>
    <Rows rows={stepRows(t.recover.onedriveSteps(r.onedrive_business))} />
    <button class="btn" onclick={() => api.openLink("onedrive").catch(console.error)}>{t.recover.onedriveOpen}</button>
  </div>
{/snippet}

<svelte:window onfocus={refocus} />

{#if fdaAsk}<FdaGuide check={() => loadPoints(false)} onlater={fdaLater} />{/if}

<div class="scroll">
  <h1 tabindex="-1">{t.recover.title}</h1>
  {#if searching}
    <div class="hero" role="status">
      <Lamp tone="working" />
      <p>{comparing ? t.recover.comparing : t.recover.searching}</p>
    </div>
  {:else}
    <form class="group form" onsubmit={(e) => { e.preventDefault(); search(); }}>
      <div class="line">
        <label class="sr-only" for="recover-q">{t.recover.query}</label>
        <input id="recover-q" bind:value={query} placeholder={t.recover.query} maxlength="100" autocomplete="off" spellcheck="false" />
        <button class="btn primary" disabled={!q}>{t.recover.search}</button>
      </div>
      <div class="chips" role="group" aria-label={t.recover.where}>
        {#each folders as f}
          <button type="button" class="chip" class:yes={folder === f} aria-pressed={folder === f} onclick={() => (folder = f)}>{t.recover.folders[f]}</button>
        {/each}
      </div>
    </form>

    {#if points.length}
      <!-- Earlier copies of the chosen place: what they had that is gone now, for when the names are unknown. -->
      <h2 class="label">{t.recover.earlier}</h2>
      <ul class="group hits points">
        {#each points as pt, i (pt.source + (pt.when ?? ""))}
          <li>
            <span class="what"><b id="pt-{i}">{pointText(pt)}</b></span>
            <button class="btn" onclick={() => showMissing(pt)} aria-describedby="pt-{i}">{t.recover.showMissing}</button>
          </li>
        {/each}
      </ul>
    {/if}

    <div id="recover-out" class="out" tabindex="-1">
      {#if error}
        <p class="note" role="alert">{error}</p>
      {:else if miss}
        <h2 class="label">{miss.results.length ? t.recover.missing(miss.results.length) : t.recover.missingNone}</h2>
        {#if miss.results.length}{@render hits(list)}{/if}
        {#if miss.truncated}<p class="note">{t.recover.truncated}</p>{/if}
      {:else if res?.results.length}
        <h2 class="label">{t.recover.found(res.results.length)}</h2>
        {@render hits(list)}
        {#if res.truncated}<p class="note">{t.recover.truncated}</p>{/if}
        {#if res.onedrive}{@render onedrive(res)}{/if}
      {:else if res}
        <h2 class="head">{res.disk === "hdd" ? t.recover.noneHdd : t.recover.none}</h2>
        {#if res.truncated}<p class="note">{t.recover.truncated}</p>{/if}
        {#if res.file_history === "unreachable" && windows}<Rows rows={stepRows([t.recover.fhUnreachable])} />{/if}
        {#if res.time_machine === "unreachable"}<Rows rows={stepRows([t.recover.tmUnreachable])} />{/if}
        {#if !windows}
          <!-- No raw-disk recovery here: on a Mac the SSD clears the space, on Linux Autoheal has no tool for it. -->
          <p>{mac ? t.recover.macNone : t.recover.linuxNone}</p>
        {:else if res.disk === "ssd"}
          <p>{t.recover.ssd}</p>
        {:else}
          <!-- HDD (and unknown, under the softer heading): the data may still be there until something overwrites it. -->
          <div class="section">
            <Rows rows={stepRows(t.recover.hddSteps(res.drive))} label={t.userStepsTitle(4)} />
            {@render command(winfr(res.drive, res.query), 0)}
            <p class="note">{t.recover.winfrMore}</p>
            {@render command(winfr(res.drive, res.query, true), 1)}
            <p class="note">{t.recover.winfrWhere}</p>
          </div>
        {/if}
        {#if res.onedrive}{@render onedrive(res)}{/if}
        {#if res.google_drive}{@render cloud(t.recover.google, t.recover.googleOpen, "google_drive")}{/if}
        {#if res.dropbox}{@render cloud(t.recover.dropbox, t.recover.dropboxOpen, "dropbox")}{/if}
        {#if res.icloud && mac}{@render cloud(t.recover.icloud, t.recover.icloudOpen, "icloud")}{/if}
        {@const next = demo ? null : nextFor(res)}
        {#if next}
          <!-- Only ever opened after the user says yes: it needs a drive the user has to provide. -->
          <h3 class="label">{next.title}</h3>
          {#if askNext}
            <div class="group ask" role="group" aria-labelledby="fh-q">
              <p id="fh-q" class="question">{next.ask}</p>
              <div class="acts">
                <button class="btn primary" onclick={() => openNext(next.run)}>{t.yes}</button>
                <button class="btn" onclick={() => { askNext = false; focus(".fh"); }}>{t.no}</button>
              </div>
            </div>
          {:else}
            <button class="btn fh" onclick={() => { askNext = true; nextError = false; focus(".ask .primary"); }}>{next.open}</button>
          {/if}
          {#if nextError}<p class="note" role="status">{next.failed}</p>{/if}
        {/if}
      {/if}
    </div>
  {/if}
</div>

<div class="float end">
  {#if searching}
    <button class="btn" onclick={stop}>{t.stop}</button>
  {:else}
    <button class="btn" onclick={onback}>{t.back}</button>
  {/if}
</div>

<style>
  /* The page's scroll pane (its .scroll is scoped there). */
  .scroll { height: 100%; overflow: hidden auto; padding: 26px 30px 0; display: grid; grid-auto-rows: max-content; gap: 16px; align-content: start; }
  .scroll::after { content: ""; height: var(--below-capsule); }
  h1 { font-size: 26px; font-weight: 600; line-height: 1.2; letter-spacing: -0.01em; }
  h1:focus, .out:focus { outline: none; }
  .float.end { background: none; border: 0; box-shadow: none; padding: 0; }

  .form { padding: 14px; display: grid; gap: 12px; }
  .line { display: flex; gap: 10px; }
  input {
    flex: 1; min-width: 0; padding: 10px 14px; border-radius: var(--r); border: 1px solid var(--hair); background: var(--pane);
  }
  input::placeholder { color: var(--w-sub); }
  .chips { display: flex; flex-wrap: wrap; gap: 8px; }
  .chip { min-height: 36px; }

  .hero { display: grid; justify-items: center; gap: 14px; padding: 40px 0; text-align: center; }
  .hero p { margin: 0; font-weight: 600; }

  .out { display: grid; gap: 14px; min-width: 0; }
  .out p { margin: 0; }
  .label { margin-bottom: -6px; }
  .head { font-size: 19px; font-weight: 600; line-height: 1.3; }
  .note, .err { color: var(--w-sub); font-size: 15px; }
  .section { display: grid; gap: 12px; justify-items: start; }
  .section > :global(ul) { justify-self: stretch; }

  .hits { list-style: none; margin: 0; padding: 0; }
  .hits li { display: flex; align-items: center; gap: 12px; padding: 12px 14px; }
  .hits li + li { border-top: 1px solid var(--hair); }
  .tile { width: 36px; height: 36px; border-radius: 9px; flex: none; display: grid; place-items: center; background: var(--acc-soft); color: var(--acc); align-self: start; }
  .what { flex: 1; display: grid; min-width: 0; }
  .what b { font-weight: 600; overflow-wrap: anywhere; }
  .what small { color: var(--w-sub); font-size: 14px; overflow-wrap: anywhere; }
  .done { display: flex; align-items: center; gap: 6px; margin-top: 6px; color: var(--ok); font-weight: 600; font-size: 14.5px; }
  .done :global(.ic) { width: 16px; height: 16px; stroke-width: 2.4; }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 8px; }
  .hits .btn { min-height: 36px; padding: 0 16px; }
  .points li { padding: 8px 8px 8px 14px; }
  .prog { color: var(--w-sub); font-size: 14px; font-variant-numeric: tabular-nums; white-space: nowrap; }

  .cmd { justify-self: stretch; display: flex; align-items: center; gap: 10px; padding: 10px 10px 10px 14px; border-radius: var(--r); background: var(--cardm); border: 1px solid var(--card-stroke); }
  code { flex: 1; min-width: 0; font: 500 14.5px/1.4 ui-monospace, "Cascadia Mono", Consolas, monospace; overflow-wrap: anywhere; user-select: all; }
  .cmd .btn { min-height: 36px; padding: 0 16px; }

  .fh { justify-self: start; }
  .ask { padding: 16px; display: grid; gap: 12px; }
  .question { font-weight: 600; }
</style>
