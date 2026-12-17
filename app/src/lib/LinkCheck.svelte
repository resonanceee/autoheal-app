<script lang="ts">
  // The phones: "Check with your computer" (issue #42). Asks the computer signed in to the same account to open Autoheal
  // and check this phone over USB, then follows it every 2 s: opened, phone seen, checking, the result. No computer
  // within 30 s (or signed out): how to get Autoheal there, with the plug-in steps (`onsteps`); the request closes then,
  // as it does when the sheet closes, so the computer's view closes too (linkwait.ts). Android also says when
  // a cable is in (its own USB state); the iPhone can't tell an app.
  import { onDestroy, onMount } from "svelte";
  import * as api from "./api";
  import LinkArt from "./LinkArt.svelte";
  import { closed, giveUp } from "./linkwait";
  import { t } from "./strings.svelte";

  let { signedIn, onsteps, onclose }: { signedIn: boolean; onsteps: () => void; onclose: () => void } = $props();
  const ios = document.documentElement.dataset.os === "ios";
  const ipad = "ipad" in document.documentElement.dataset;
  const L = $derived(t.mobile.link);
  let phase = $state("pending");
  let summary = $state("");
  let findings = $state<string[]>([]);
  let cable = $state(false);
  let fallback = $state(false);
  let timer: ReturnType<typeof setInterval> | undefined;
  const started = Date.now();
  let id = "";
  let left = false;
  let told = false;

  // The phone stops following (sheet closed, no computer in time): the request closes on the proxy too, so a computer
  // that picks it up later, or is waiting for the cable, drops its view at its next poll.
  function stop() {
    clearInterval(timer);
    if (!id || told || closed(phase)) return;
    told = true;
    api.linkCancel(id).catch(() => {});
  }

  onMount(async () => {
    if (!signedIn) return void (fallback = true);
    const link = await api.linkStart().catch(() => null);
    if (!link?.id) return void (fallback = true);
    id = link.id;
    if (left) return stop();
    timer = setInterval(async () => {
      const s = await api.linkState(link.id).catch(() => null);
      if (s && !told) {
        phase = s.state;
        summary = s.summary ?? "";
        findings = s.findings ?? [];
      }
      if (!ios) cable = !!(await api.usbState().catch(() => null))?.connected;
      // Also after the app was in the background: the clock, not the ticks.
      const end = giveUp(phase, Date.now() - started, link.expires_in);
      if (end) stop();
      if (end === "fallback") fallback = true;
      if (end === "expired") phase = "expired";
      if (closed(phase)) clearInterval(timer);
    }, 2000);
  });
  onDestroy(() => {
    left = true;
    stop();
  });

  const line = $derived(
    phase === "opened" ? (ipad ? L.openedIpad : ios ? L.openedIos : L.opened)
    : phase === "phone_seen" ? (ipad ? L.seenIpad : ios ? L.seenIos : L.seen)
    : phase === "checking" ? L.checking
    : phase === "failed" || phase === "expired" ? L.failed
    : ios ? L.openingIos : L.opening,
  );
</script>

<div class="scrim" role="dialog" aria-modal="true" aria-labelledby="link-title">
  <div class="sheet">
    <h2 id="link-title">{ios ? L.titleIos : L.title}</h2>
    <LinkArt {phase} {ios} loose={fallback} />
    {#if phase !== "done"}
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
</style>
