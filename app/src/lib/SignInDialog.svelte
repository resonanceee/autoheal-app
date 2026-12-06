<script lang="ts">
  // Sign-in asked in a popup before something that needs Ask Autoheal ("Let Autoheal do it" on a check's result).
  // `ondone(true)`: signed in (status refreshed), then goes on with what was asked. `other`: see SignIn.
  import { t } from "./strings.svelte";
  import SignIn from "./SignIn.svelte";

  let { other = false, onsignedin, ondone }: { other?: boolean; onsignedin: () => Promise<void>; ondone: (ok: boolean) => void } = $props();
  let dialog = $state<HTMLElement>();
  $effect(() => dialog?.querySelector<HTMLElement>(".primary")?.focus());

  function onkeydown(e: KeyboardEvent) {
    if (!dialog) return;
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      ondone(false);
    } else if (e.key === "Tab") {
      const f = [...dialog.querySelectorAll<HTMLElement>("button:not(:disabled)")];
      const i = f.indexOf(document.activeElement as HTMLElement);
      e.preventDefault();
      f[i < 0 ? 0 : (i + (e.shiftKey ? -1 : 1) + f.length) % f.length]?.focus();
    }
  }
</script>

<svelte:window onkeydowncapture={onkeydown} />

<div class="scrim">
  <div class="box" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="signin-title">
    <h2 id="signin-title">{t.account.title}</h2>
    <SignIn {other} ondone={async () => { await onsignedin(); ondone(true); }} />
    <div class="actions">
      <button type="button" class="btn quiet" onclick={() => ondone(false)}>{t.later}</button>
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 11; display: grid; place-items: center; padding: 24px;
    background: rgba(0, 0, 0, 0.42);
  }
  .box {
    width: min(440px, 100%); padding: 22px 24px 20px; display: grid; gap: 14px;
    background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke);
    border-radius: calc(var(--r) + 4px); box-shadow: 0 24px 64px rgba(0, 0, 0, 0.35);
  }
  h2 { font-size: 21px; font-weight: 600; line-height: 1.25; }
  .actions { display: flex; justify-content: flex-start; }
  .quiet { background: none; border-color: transparent; box-shadow: none; color: var(--w-sub); padding-left: 2px; }
  @media (prefers-reduced-motion: no-preference) { .scrim { animation: fade 0.18s ease-out; } }
  @keyframes fade { from { opacity: 0; } }
  @media (forced-colors: active) { .box { border: 2px solid CanvasText; } }
</style>
