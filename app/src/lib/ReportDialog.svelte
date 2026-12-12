<script lang="ts">
  // "Report a problem" (Ask Autoheal's heading, a History entry): an optional comment, and behind "What is sent" the
  // exact JSON that goes to Autoheal (the service builds and redacts it; the comment is put in as typed). One send.
  import { reportProblem, type ReportAbout } from "./api";
  import { t } from "./strings.svelte";

  let { about, onclose }: { about: ReportAbout; onclose: () => void } = $props();
  let dialog = $state<HTMLElement>();
  let comment = $state("");
  let body = $state<Record<string, unknown> | null>(null);
  let phase = $state<"" | "sending" | "sent" | "rate_limited" | "failed">("");
  const shown = $derived(body ? JSON.stringify({ ...body, comment }, null, 2) : "");

  $effect(() => void reportProblem(about, "", false).then((b) => (body = b), () => (phase = "failed")));
  $effect(() => dialog?.querySelector<HTMLElement>("textarea")?.focus());

  async function send() {
    phase = "sending";
    try {
      const r = await reportProblem(about, comment, true);
      phase = r.error === "rate_limited" ? "rate_limited" : r.error ? "failed" : "sent";
    } catch {
      phase = "failed";
    }
    if (phase === "sent") dialog?.querySelector<HTMLElement>(".primary")?.focus();
  }

  function onkeydown(e: KeyboardEvent) {
    if (!dialog) return;
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onclose();
    } else if (e.key === "Tab") {
      const f = [...dialog.querySelectorAll<HTMLElement>("textarea:not(:disabled), summary, pre, button:not(:disabled)")];
      const i = f.indexOf(document.activeElement as HTMLElement);
      e.preventDefault();
      f[i < 0 ? 0 : (i + (e.shiftKey ? -1 : 1) + f.length) % f.length]?.focus();
    }
  }
</script>

<svelte:window onkeydowncapture={onkeydown} />

<div class="scrim">
  <div class="box" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="report-title">
    <h2 id="report-title">{t.report.action}</h2>
    {#if phase === "sent"}
      <p role="status">{t.report.done}</p>
      <div class="actions"><button type="button" class="btn primary" onclick={onclose}>{t.done}</button></div>
    {:else}
      <label for="report-comment">{t.report.comment}</label>
      <textarea id="report-comment" bind:value={comment} maxlength="1000" rows="4" disabled={phase === "sending"}></textarea>
      {#if body}
        <details>
          <summary>{t.report.sent}</summary>
          <!-- Focusable so a keyboard can scroll it. -->
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <pre tabindex="0">{shown}</pre>
        </details>
      {/if}
      {#if phase === "rate_limited" || phase === "failed"}<p class="err" role="alert">{phase === "rate_limited" ? t.report.rateLimited : t.report.failed}</p>{/if}
      <div class="actions">
        <button type="button" class="btn quiet" onclick={onclose}>{t.cancel}</button>
        <button type="button" class="btn primary" onclick={send} disabled={!body || phase === "sending" || phase === "rate_limited"}>{t.report.send}</button>
      </div>
    {/if}
  </div>
</div>

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 11; display: grid; place-items: center; padding: 24px;
    background: rgba(0, 0, 0, 0.42);
  }
  .box {
    width: min(520px, 100%); max-height: 100%; overflow: auto; padding: 22px 24px 20px; display: grid; gap: 12px;
    background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke);
    border-radius: calc(var(--r) + 4px); box-shadow: 0 24px 64px rgba(0, 0, 0, 0.35);
  }
  h2 { font-size: 21px; font-weight: 600; line-height: 1.25; }
  label { font-weight: 600; }
  textarea {
    width: 100%; resize: vertical; padding: 10px 12px; font: inherit; color: inherit;
    background: var(--cardm); border: 1px solid var(--hair); border-radius: var(--r);
  }
  summary { cursor: pointer; color: var(--w-sub); font-weight: 600; font-size: 14px; }
  pre {
    margin: 8px 0 0; max-height: 220px; overflow: auto; padding: 10px 12px; border-radius: var(--r); border: 1px solid var(--hair);
    font: 12px/1.45 ui-monospace, Menlo, Consolas, monospace; white-space: pre-wrap; overflow-wrap: anywhere; color: var(--w-sub);
  }
  p { margin: 0; }
  .err { color: var(--bad); }
  .actions { display: flex; justify-content: flex-end; gap: 8px; flex-wrap: wrap; }
  .quiet { background: none; border-color: transparent; box-shadow: none; color: var(--w-sub); }
  @media (prefers-reduced-motion: no-preference) { .scrim { animation: fade 0.18s ease-out; } }
  @keyframes fade { from { opacity: 0; } }
  @media (forced-colors: active) { .box, textarea, pre { border: 2px solid CanvasText; } }
</style>
