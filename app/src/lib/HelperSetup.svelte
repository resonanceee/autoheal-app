<script lang="ts">
  // macOS, installed from the DMG (helper.rs): on start, when no service answers or it is older than the app, asks to
  // set up the helper behind macOS's password prompt; "Not now" leaves the app in its limited mode (Settings shows the
  // helper as not running) and it asks again on the next start. The app menu's "Uninstall Autoheal…" confirms here.
  // Elsewhere (Windows, Linux, dev builds, a browser) helper_needed answers null and nothing shows.
  // While open it owns the keyboard (capture phase, so the first-run tour behind it gets no keys).
  import { onMount, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { t } from "./strings.svelte";

  /** `onchange`: the helper was just set up; the page asks the service again. */
  let { onchange }: { onchange: () => void } = $props();
  let mode = $state<"missing" | "outdated" | "uninstall" | null>(null);
  let busy = $state(false);
  let error = $state("");
  let dialog = $state<HTMLElement>();
  const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

  onMount(() => {
    if (!inTauri) return;
    check();
    const off = listen("uninstall-request", () => open("uninstall"));
    return () => off.then((f) => f());
  });
  // The menu item follows the app's language.
  $effect(() => {
    const label = t.setup.uninstallMenu;
    if (inTauri) invoke("helper_menu", { label }).catch(() => {});
  });

  /** Asks for the helper set-up when it is missing or older than the app; true when it did. The page's "Update now" calls
   *  it when there is no newer app: then the proxy's "update required" is about the helper, not the app. */
  export async function check(): Promise<boolean> {
    if (!inTauri) return false;
    const m = await invoke<"missing" | "outdated" | null>("helper_needed").catch(() => null);
    if (m) open(m);
    return !!m;
  }

  async function open(m: NonNullable<typeof mode>) {
    [mode, error] = [m, ""];
    await tick();
    dialog?.querySelector<HTMLElement>(".primary")?.focus();
  }

  async function confirm() {
    busy = true;
    error = "";
    const removing = mode === "uninstall";
    try {
      // helper_uninstall quits the app when it is done.
      if (removing) await invoke("helper_uninstall", { prompt: t.setup.uninstallPrompt });
      else {
        await invoke("helper_install", { prompt: t.setup.prompt });
        await invoke("helper_needed"); // waits until the new service answers
        mode = null;
        onchange();
      }
    } catch (e) {
      if (e !== "cancelled") error = (removing ? t.setup.uninstallFailed : t.setup.failed)(String(e));
    }
    busy = false;
  }

  function onkeydown(e: KeyboardEvent) {
    if (!mode || !dialog) return;
    e.stopPropagation();
    if (!dialog.contains(document.activeElement)) {
      // The tour behind may have taken focus as it opened: no key may act on it.
      e.preventDefault();
      dialog.querySelector<HTMLElement>(".primary")?.focus();
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (!busy) mode = null;
    } else if (e.key === "Tab") {
      const f = [...dialog.querySelectorAll<HTMLElement>("button:not(:disabled)")];
      const i = f.indexOf(document.activeElement as HTMLElement);
      e.preventDefault();
      f[(i + (e.shiftKey ? -1 : 1) + f.length) % f.length]?.focus();
    }
  }
</script>

<svelte:window onkeydowncapture={onkeydown} />

{#if mode}
  <div class="scrim">
    <div class="box" bind:this={dialog} role="alertdialog" aria-modal="true" aria-labelledby="setup-title" aria-describedby="setup-body">
      <h2 id="setup-title">{mode === "uninstall" ? t.setup.uninstallTitle : t.setup.title}</h2>
      <p id="setup-body">{mode === "uninstall" ? t.setup.uninstallBody : t.setup[mode]}</p>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button class="btn" onclick={() => (mode = null)} disabled={busy}>{mode === "uninstall" ? t.cancel : t.setup.later}</button>
        <button class="btn primary" onclick={confirm} disabled={busy}>
          {mode === "uninstall" ? t.setup.uninstall : busy ? t.setup.working : t.setup.ok}
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  /* Above the "Update required" screen (z-index 20): an outdated helper is often why that screen shows. */
  .scrim {
    position: fixed; inset: 0; z-index: 21; display: grid; place-items: center; padding: 24px;
    background: rgba(0, 0, 0, 0.42);
  }
  .box {
    width: min(440px, 100%); padding: 22px 24px 20px; display: grid; gap: 12px;
    background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke);
    border-radius: calc(var(--r) + 4px); box-shadow: 0 24px 64px rgba(0, 0, 0, 0.35);
  }
  h2 { font-size: 21px; font-weight: 600; line-height: 1.25; }
  p { margin: 0; }
  .error { color: var(--w-sub); }
  .actions { display: flex; justify-content: flex-end; gap: 10px; margin-top: 4px; flex-wrap: wrap; }
  @media (forced-colors: active) { .box { border: 2px solid CanvasText; } }
</style>
