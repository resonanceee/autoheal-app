<script lang="ts">
  // First-run tour: a modal, keyboard-only friendly overlay. The page makes everything behind it inert;
  // Tab cycles inside, Esc or Skip closes it, and the primary button takes focus on every step.
  import { tick } from "svelte";
  import { lang, languages, setLang, t, type Lang } from "./strings.svelte";
  import { declineTray, promoteTray, setPrefs, trayHost, type TrayHost } from "./api";
  import SignIn from "./SignIn.svelte";
  import Icon from "./Icon.svelte";
  import TrayPicture from "./TrayPicture.svelte";
  import UiText from "./UiText.svelte";
  import type { IconName } from "./icons";

  /** `chat`: Ask Autoheal is there (on Linux only while the service says the assistant can run), so the tour explains it.
   *  `speed`: the page shows the Wi-Fi speed row, so the tour explains it.
   *  `brightness`: the service keeps preferences, so the tour asks about a very dark screen (default off).
   *  `bluetooth`: the service can warn when Bluetooth is off and this computer has the row, so the tour asks (default off).
   *  `tray`: the OS, for a last step on where Autoheal's dot is. Windows asks to keep it next to the clock; macOS shows
   *  the menu bar and what to do when the dot is missing; Linux says what this desktop shows, or that the window is
   *  the way in.
   *  `signIn`: the service says Ask Autoheal needs signing in (never with a local key); `onsignedin`: signed in (the
   *  page refreshes its status).
   *  The first step picks the language (the system's is chosen until the user picks another); every later step is
   *  already in it. */
  let { count, chat = true, speed = false, brightness = false, bluetooth = false, sharing, tray = "", signIn = false, onsignedin, onclose, onprefs }: {
    count: number; chat?: boolean; speed?: boolean; brightness?: boolean; bluetooth?: boolean; sharing?: boolean; tray?: string; signIn?: boolean;
    onsignedin?: () => Promise<void>; onclose: () => void; onprefs?: () => void;
  } = $props();
  type Step = { icon: string; title: string; body: string | ((n: number) => string); tray?: true; pref?: "auto_brightness" | "warn_bluetooth"; lang?: true; share?: true; account?: true };
  // The sign-in step joins only while the language step shows (status can answer after the tour opened), so no step
  // moves under the user; it leaves once signed in, which shows the next step. Ask Autoheal keeps its own sign-in.
  let i = $state(0);
  let askSignIn = $state(false);
  $effect(() => {
    if (signIn && i === 0 && onsignedin) askSignIn = true;
  });
  const steps = $derived<Step[]>([
    { icon: "globe", title: t.tour.language.title, body: "", lang: true },
    ...(askSignIn ? [{ icon: "lock", title: t.account.title, body: "", account: true as const }] : []),
    ...("phone" in document.documentElement.dataset ? t.mobile.tourSteps : t.tour.steps).filter((s) => (chat || s.icon !== "chat") && (speed || s.icon !== "speed")),
    // Beta: a notice that Ask Autoheal conversations are shared (on by default), with the switch to turn it off.
    ...(chat && sharing !== undefined ? [{ icon: "chat", title: t.tour.share.title, body: t.tour.share.body, share: true as const }] : []),
    ...(brightness ? [{ icon: "sun", title: t.tour.brightness.title, body: "", pref: "auto_brightness" as const }] : []),
    ...(bluetooth ? [{ icon: "bluetooth", title: t.tour.bluetooth.title, body: "", pref: "warn_bluetooth" as const }] : []),
    ...(tray ? [{ icon: "tray", title: tray === "macos" ? t.tour.tray.mac.title : tray === "linux" ? t.tour.tray.linux.title : t.tour.tray.title, body: "", tray: true as const }] : []),
  ]);
  let dialog = $state<HTMLElement>();
  const step = $derived(steps[i]);
  const body = $derived(typeof step.body === "function" ? step.body(count) : step.body);
  const last = $derived(i === steps.length - 1);
  // The tray step asks first; after the answer it shows what happened, then the normal Next / Finish.
  let trayState = $state<"ask" | "busy" | "done" | "manual" | "failed">("ask");
  const asking = $derived(!!step.tray && tray === "windows" && (trayState === "ask" || trayState === "busy"));
  // Linux: what this desktop shows (asked once; null until known, or when it can't be asked).
  let host = $state<TrayHost | null>(null);
  $effect(() => {
    if (tray === "linux") trayHost().then((h) => (host = h));
  });
  const gnome = $derived(/GNOME|Unity|ubuntu/i.test(host?.desktop ?? ""));
  const linuxText = $derived.by(() => {
    const l = t.tour.tray.linux;
    if (host?.watcher === false) return [l.none, ...(gnome ? [l.gnomeNone] : [])];
    return [/KDE/i.test(host?.desktop ?? "") ? l.kde : gnome ? l.gnome : l.other];
  });

  $effect(() => {
    void [i, asking];
    // setTimeout, not just tick: on first launch SvelteKit moves focus back to <body> after hydration.
    tick().then(() => setTimeout(() => dialog?.querySelector<HTMLElement>(".primary")?.focus(), 30));
  });

  /** A yes/no question's answer (very dark screen, Bluetooth off) goes to the service; either way the tour moves on
   *  (Settings shows what was kept). */
  let saving = $state(false);
  async function prefAnswer(on: boolean) {
    saving = true;
    await setPrefs({ [step.pref!]: on }).then(() => onprefs?.(), () => {});
    saving = false;
    if (last) onclose();
    else i++;
  }

  // The sharing switch shows what the service keeps; off takes effect at once.
  let shareOn = $state(true);
  $effect(() => {
    if (sharing !== undefined) shareOn = sharing;
  });
  async function setShare(on: boolean) {
    shareOn = on;
    await setPrefs({ share_chats: on }).then((p) => ((shareOn = p.share_chats ?? on), onprefs?.()), () => (shareOn = !on));
  }

  async function trayYes() {
    trayState = "busy";
    trayState = (await promoteTray()) ? "done" : "failed";
  }

  function trayNo() {
    declineTray();
    trayState = "manual";
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      onclose();
    } else if (e.key === "Tab" && dialog) {
      const f = [...dialog.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)")];
      const [first, end] = [f[0], f[f.length - 1]];
      if (!dialog.contains(document.activeElement)) {
        e.preventDefault();
        first.focus();
      } else if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        end.focus();
      } else if (!e.shiftKey && document.activeElement === end) {
        e.preventDefault();
        first.focus();
      }
    }
  }
</script>

<svelte:window {onkeydown} />

<div class="scrim">
  <div class="tour" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="tour-title" aria-describedby="tour-body">
    <p class="count">{t.tour.step(i + 1, steps.length)}</p>
    {#key i}
      <div class="text" aria-live="polite">
        <span class="tile" aria-hidden="true"><Icon name={step.icon as IconName} /></span>
        <h2 id="tour-title">{step.title}</h2>
        {#if step.lang}
          <div id="tour-body" class="langs" role="group" aria-labelledby="tour-title">
            {#each Object.entries(languages) as [code, l]}
              <button class="chip" class:yes={lang.current === code} aria-pressed={lang.current === code} lang={code}
                onclick={() => setLang(code as Lang)}>{l.name}</button>
            {/each}
          </div>
        {:else if step.account}
          <div id="tour-body" class="account">
            <SignIn ondone={async () => { await onsignedin?.(); askSignIn = false; }} />
            <button type="button" class="link" onclick={() => i++}>{t.later}</button>
          </div>
        {:else if step.share}
          <p id="tour-body">{body}</p>
          <label class="share">
            <input class="switch" type="checkbox" role="switch" checked={shareOn} onchange={(e) => setShare(e.currentTarget.checked)} />
            {t.tour.share.switch}
          </label>
        {:else if !step.tray}
          {#if body}<p id="tour-body">{body}</p>{/if}
        {:else if tray === "macos"}
          <div id="tour-body" class="manual">
            <TrayPicture os="macos" />
            <p>{t.tour.tray.mac.where}</p>
            <p><UiText text={t.tour.tray.mac.missing} /></p>
            <p>{t.tour.tray.mac.notch}</p>
          </div>
        {:else if tray === "linux"}
          <div id="tour-body" class="manual">
            {#each linuxText as line}<p><UiText text={line} /></p>{/each}
          </div>
        {:else if trayState === "done"}
          <p id="tour-body" class="done"><Icon name="check" />{t.tour.tray.done}</p>
        {:else if trayState === "manual" || trayState === "failed"}
          <div id="tour-body" class="manual">
            {#if trayState === "failed"}<p>{t.tour.tray.failed}</p>{/if}
            <TrayPicture />
            <p>{t.tour.tray.manual}</p>
          </div>
        {/if}
      </div>
    {/key}
    <div class="dots" aria-hidden="true">
      {#each steps as _, k}<i class:on={k === i}></i>{/each}
    </div>
    <div class="actions">
      {#if !last || (step.tray && tray !== "windows")}<button class="btn quiet" onclick={onclose}>{t.tour.skip}</button>{/if}
      <span class="grow"></span>
      {#if i > 0}<button class="btn" onclick={() => i--}>{t.tour.back}</button>{/if}
      {#if step.pref}
        {@const q = step.pref === "auto_brightness" ? t.tour.brightness : t.tour.bluetooth}
        <button class="btn" onclick={() => prefAnswer(false)} disabled={saving}>{q.no}</button>
        <button class="btn primary" onclick={() => prefAnswer(true)} disabled={saving}>{q.yes}</button>
      {:else if asking}
        <button class="btn" onclick={trayNo} disabled={trayState === "busy"}>{t.tour.tray.no}</button>
        <button class="btn primary" onclick={trayYes} disabled={trayState === "busy"}>
          {trayState === "busy" ? t.tour.tray.working : t.tour.tray.yes}
        </button>
      {:else if !step.account}
        <button class="btn primary" onclick={() => (last ? onclose() : i++)}>{last ? t.tour.finish : t.tour.next}</button>
      {/if}
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 10; display: grid; place-items: center; padding: 24px;
    background: rgba(0, 0, 0, 0.42);
  }
  /* The phones: clear of the notch and the home bar. */
  :global([data-phone]) .scrim { padding: max(16px, env(safe-area-inset-top)) 16px max(16px, env(safe-area-inset-bottom)); }
  /* minmax(0, 1fr): a long word or a button row never widens the card past a phone's screen; taller than the window
     (a phone with large text, a short window): the card scrolls instead of losing its buttons. */
  .tour {
    width: min(480px, 100%); max-height: 100%; overflow-y: auto; padding: 22px 24px 20px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px;
    background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke);
    border-radius: calc(var(--r) + 4px); box-shadow: 0 24px 64px rgba(0, 0, 0, 0.35);
  }
  .count { margin: 0; font-size: 13px; font-weight: 600; color: var(--w-sub); }
  .text { display: grid; gap: 10px; }
  .tile { width: 48px; height: 48px; border-radius: 12px; display: grid; place-items: center; background: var(--acc-soft); color: var(--acc); }
  .tile :global(.ic) { width: 26px; height: 26px; }
  h2 { font-size: 21px; font-weight: 600; line-height: 1.25; }
  p { margin: 0; }
  .done { display: flex; align-items: center; gap: 8px; }
  .done :global(.ic) { color: var(--ok); }
  .manual { display: grid; gap: 10px; justify-items: start; }
  .langs { display: flex; flex-wrap: wrap; gap: 8px; }
  .account { display: grid; gap: 8px; justify-items: start; }
  .link { background: none; border: 0; padding: 0; color: var(--w-sub); text-decoration: underline; font-size: 13px; cursor: pointer; }
  .share { display: flex; align-items: center; gap: 10px; font-weight: 600; }
  .dots { display: flex; gap: 6px; }
  .dots i { width: 7px; height: 7px; border-radius: 50%; background: var(--hair); }
  .dots i.on { background: var(--acc); }
  /* One row on every step, in every language, at the smallest window: Skip is a small text link on the left. */
  .actions { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 8px; margin-top: 4px; }
  .actions .btn { white-space: nowrap; padding: 6px 18px; }
  .grow { flex: 1; }
  /* The phones (large text too): the main button takes the row's room and wraps its words instead of running off. */
  :global([data-phone]) .actions .primary { flex: 1 1 auto; min-width: 0; white-space: normal; }
  .actions .quiet { background: none; border-color: transparent; box-shadow: none; color: var(--w-sub); padding: 6px 2px; font-weight: 500; font-size: 14px; }
  @media (prefers-reduced-motion: no-preference) {
    .scrim { animation: fade 0.18s ease-out; }
    .tour { animation: rise 0.22s ease-out; }
    .text { animation: fade 0.2s ease-out; }
  }
  @keyframes fade { from { opacity: 0; } }
  @keyframes rise { from { opacity: 0; transform: translateY(8px); } }
  @media (forced-colors: active) { .tour { border: 2px solid CanvasText; } }
</style>
