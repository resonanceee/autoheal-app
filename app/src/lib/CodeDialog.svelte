<script lang="ts">
  // Beta: the invite code asked in a popup before something that needs Ask Autoheal ("Let Autoheal do it" on a check's
  // result). `onredeem`: "" when the code worked, else its error id; `ondone(true)` then goes on with what was asked.
  import { t } from "./strings.svelte";

  let { why, onredeem, ondone }: { why: string; onredeem: (code: string) => Promise<string>; ondone: (ok: boolean) => void } = $props();
  let code = $state("");
  let err = $state("");
  let busy = $state(false);
  let dialog = $state<HTMLElement>();
  const codeWhy = $derived(err || (why === "code_disabled" ? "code_disabled" : ""));
  $effect(() => dialog?.querySelector("input")?.focus());

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    err = await onredeem(code.trim());
    busy = false;
    if (!err) ondone(true);
  }

  function onkeydown(e: KeyboardEvent) {
    if (!dialog) return;
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      ondone(false);
    } else if (e.key === "Tab") {
      const f = [...dialog.querySelectorAll<HTMLElement>("input, button:not(:disabled)")];
      const i = f.indexOf(document.activeElement as HTMLElement);
      e.preventDefault();
      f[i < 0 ? 0 : (i + (e.shiftKey ? -1 : 1) + f.length) % f.length]?.focus();
    }
  }
</script>

<svelte:window onkeydowncapture={onkeydown} />

<div class="scrim">
  <div class="box" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="code-title">
    <form onsubmit={submit}>
      <h2 id="code-title">{t.inviteTitle}</h2>
      <input bind:value={code} placeholder="AH-XXXX-XXXX" aria-labelledby="code-title" aria-describedby="code-err"
        autocomplete="off" autocapitalize="characters" spellcheck="false" />
      <p id="code-err" class="err" role="status">{codeWhy ? t.inviteError[codeWhy as keyof typeof t.inviteError] ?? t.inviteError.unreachable : ""}</p>
      <div class="actions">
        <button type="button" class="btn quiet" onclick={() => ondone(false)}>{t.cancel}</button>
        <span class="grow"></span>
        <button class="btn primary" disabled={!code.trim() || busy}>{t.continue}</button>
      </div>
    </form>
  </div>
</div>

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 11; display: grid; place-items: center; padding: 24px;
    background: rgba(0, 0, 0, 0.42);
  }
  .box {
    width: min(440px, 100%); padding: 22px 24px 20px;
    background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke);
    border-radius: calc(var(--r) + 4px); box-shadow: 0 24px 64px rgba(0, 0, 0, 0.35);
  }
  form { display: grid; gap: 12px; }
  h2 { font-size: 21px; font-weight: 600; line-height: 1.25; }
  input { padding: 11px 14px; border-radius: var(--r); border: 1px solid var(--edge); background: var(--pane); letter-spacing: 0.04em; }
  .err { margin: 0; min-height: 1.4em; color: var(--warn); }
  .actions { display: flex; align-items: center; gap: 10px; }
  .grow { flex: 1; }
  .quiet { background: none; border-color: transparent; box-shadow: none; color: var(--w-sub); }
  @media (prefers-reduced-motion: no-preference) { .scrim { animation: fade 0.18s ease-out; } }
  @keyframes fade { from { opacity: 0; } }
  @media (forced-colors: active) { .box { border: 2px solid CanvasText; } }
</style>
