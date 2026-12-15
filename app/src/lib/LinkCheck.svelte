<script lang="ts">
  // The phones: "Check with your computer" (issue #42). Asks the computer signed in to the same account to open Autoheal
  // and check this phone over USB, then follows it every 2 s: opened, phone seen, checking, the result. No computer
  // within 30 s (or signed out): how to get Autoheal there, with the plug-in steps (`onsteps`). Android also says when
  // a cable is in (its own USB state); the iPhone can't tell an app.
  import { onDestroy, onMount } from "svelte";
  import * as api from "./api";
  import { t } from "./strings.svelte";

  let { signedIn, onsteps, onclose }: { signedIn: boolean; onsteps: () => void; onclose: () => void } = $props();
  const ios = document.documentElement.dataset.os === "ios";
  const L = $derived(t.mobile.link);
  let phase = $state("pending");
  let summary = $state("");
  let findings = $state<string[]>([]);
  let cable = $state(false);
  let fallback = $state(false);
  let timer: ReturnType<typeof setInterval> | undefined;
  const started = Date.now();
  const closed = (s: string) => ["done", "failed", "expired"].includes(s);

  onMount(async () => {
    if (!signedIn) return void (fallback = true);
    const link = await api.linkStart().catch(() => null);
    if (!link?.id) return void (fallback = true);
    timer = setInterval(async () => {
      const s = await api.linkState(link.id).catch(() => null);
      if (s) {
        phase = s.state;
        summary = s.summary ?? "";
        findings = s.findings ?? [];
      }
      if (!ios) cable = !!(await api.usbState().catch(() => null))?.connected;
      if (phase === "pending" && Date.now() - started > 30_000) fallback = true;
      if (closed(phase)) clearInterval(timer);
    }, 2000);
  });
  onDestroy(() => clearInterval(timer));

  const line = $derived(
    phase === "opened" ? (ios ? L.openedIos : L.opened)
    : phase === "phone_seen" ? (ios ? L.seenIos : L.seen)
    : phase === "checking" ? L.checking
    : phase === "failed" || phase === "expired" ? L.failed
    : ios ? L.openingIos : L.opening,
  );
</script>

<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="link-title">
  <div class="sheet">
    <h2 id="link-title">{ios ? L.titleIos : L.title}</h2>
    {#if phase !== "done"}
      <svg class="anim" class:live={!fallback} viewBox="0 0 220 90" aria-hidden="true">
        <rect x="8" y="14" width="34" height="62" rx="7" class="dev" />
        <rect x="150" y="16" width="62" height="42" rx="4" class="dev" />
        <path d="M140 66h82" class="dev" />
        <path d="M25 76 C25 88, 70 88, 110 70 S 175 62, 181 58" class="cable" />
      </svg>
      {#if fallback}
        <p>{ios ? L.fallbackIos : L.fallback}</p>
        <div class="row">
          <button class="btn primary" onclick={() => api.openDownload(api.DOWNLOAD).catch(console.error)}>{L.get}</button>
          <button class="btn" onclick={onsteps}>{L.steps}</button>
        </div>
      {:else}
        <p role="status" aria-live="polite">{line}</p>
        {#if cable && phase === "pending"}<p class="sub">{L.cable}</p>{/if}
      {/if}
    {:else}
      <p role="status">{summary}</p>
      {#if findings.length}<ul>{#each findings as f}<li>{f}</li>{/each}</ul>{/if}
    {/if}
    <div class="row end"><button class="btn" onclick={onclose}>{closed(phase) || fallback ? t.done : t.cancel}</button></div>
  </div>
</div>

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 20; display: grid; place-items: end center;
    padding: 16px 12px max(16px, env(safe-area-inset-bottom)); background: rgba(0, 0, 0, 0.42);
  }
  .sheet {
    width: min(480px, 100%); max-height: 100%; overflow-y: auto; display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px;
    padding: 20px; background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke); border-radius: calc(var(--r) + 4px);
  }
  h2 { margin: 0; font-size: 20px; font-weight: 600; }
  p, ul { margin: 0; }
  ul { padding-left: 20px; }
  .sub { color: var(--w-sub); }
  .row { display: flex; flex-wrap: wrap; gap: 8px; }
  .row.end { justify-content: flex-end; }
  .btn { min-height: 44px; }
  .anim { width: 100%; max-width: 280px; height: auto; justify-self: center; }
  .dev { fill: none; stroke: var(--w-fg); stroke-width: 3; }
  .cable { fill: none; stroke: var(--acc); stroke-width: 3; stroke-linecap: round; stroke-dasharray: 6 6; }
  @media (prefers-reduced-motion: no-preference) {
    .live .cable { animation: flow 1s linear infinite; }
  }
  @keyframes flow { to { stroke-dashoffset: -12; } }
</style>
