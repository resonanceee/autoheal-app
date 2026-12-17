<script lang="ts">
  // Signing in to Ask Autoheal: the page opens in the system browser (Apple, GitHub, Google or an email code; the invite
  // code is asked there), and the app asks the service every 2 s whether it's done. The iPhone: Apple, Google and GitHub
  // in the app's own browser sheet, and the emailed code in the app (EmailSignIn). Used by Ask Autoheal, the tour, the
  // popup before "Let Autoheal do it" and Settings. `other`: signed in, but that account's invite code no longer works:
  // signs out first. `ondone`: signed in (the page refreshes its status). `language`: in the thread after an answer, that
  // answer's language (issue #29); else the app's.
  import { onDestroy, tick } from "svelte";
  import * as api from "./api";
  import EmailSignIn from "./EmailSignIn.svelte";
  import { lang, languages, t as appT, type Lang } from "./strings.svelte";

  let { other = false, language, ondone }: { other?: boolean; language?: Lang; ondone: () => void | Promise<void> } = $props();
  const t = $derived(language ? languages[language].strings : appT);
  let state = $state<"" | "busy" | "wait" | "expired" | "unreachable">("");
  let url = "";
  let root: HTMLElement;
  // Bumped by Cancel and on leaving: a poll loop that sees another number stops.
  let gen = 0;
  onDestroy(() => gen++);
  // Coming back to the app (the phones' autoheal://signed-in link, or switching back from the browser) polls at once.
  const wait = (ms: number) =>
    new Promise<void>((r) => {
      const back = () => document.visibilityState === "visible" && done();
      const done = () => (clearTimeout(timer), document.removeEventListener("visibilitychange", back), r());
      const timer = setTimeout(done, ms);
      document.addEventListener("visibilitychange", back);
    });
  // The clicked button goes away: focus moves to this piece's first button, unless the user is elsewhere by then.
  async function show(s: typeof state) {
    const here = root.contains(document.activeElement) || document.activeElement === document.body;
    state = s;
    await tick();
    if (here) root.querySelector<HTMLElement>("button")?.focus();
  }

  async function begin() {
    const me = ++gen;
    state = "busy";
    if (other) await api.signOut().catch(() => {});
    const r = await api.signIn(language ?? lang.current).catch(() => ({ error: "unreachable" }));
    if (me !== gen) return;
    if ("error" in r) return show("unreachable");
    url = r.url;
    api.openAccountPage(url).catch(console.error);
    show("wait");
    for (const end = Date.now() + 10 * 60_000; Date.now() < end; ) {
      await wait(2000);
      if (me !== gen) return;
      const p = await api.signInPoll(r.flow).catch(() => ({ error: "unreachable" }));
      if (me !== gen) return;
      if (!("status" in p) || p.status === "pending") continue; // unreachable is transient
      if (p.status === "done") {
        gen++;
        state = "";
        return ondone();
      }
      break;
    }
    if (me === gen) show("expired");
  }

  // The iPhone (App Store guideline 4.8: Sign in with Apple next to Google and GitHub): that provider's page in the
  // app's own browser sheet, which closes itself once signed in; one poll then fetches the session. Closed by the user:
  // the buttons again.
  async function inApp(via: "apple" | "google" | "github") {
    const me = ++gen;
    state = "busy";
    if (other) await api.signOut().catch(() => {});
    const r = await api.signIn(language ?? lang.current).catch(() => ({ error: "unreachable" }));
    if (me !== gen) return;
    if ("error" in r) return show("unreachable");
    await api.authSession(`${r.url}&via=${via}`).catch(console.error);
    const p = await api.signInPoll(r.flow).catch(() => ({ error: "unreachable" }));
    if (me !== gen) return;
    if ("status" in p && p.status === "done") {
      gen++;
      state = "";
      return ondone();
    }
    show("status" in p ? (p.status === "expired" ? "expired" : "") : "unreachable");
  }

  function cancel() {
    gen++;
    show("");
  }
</script>

<div class="signin" bind:this={root}>
  {#if document.documentElement.dataset.os === "ios"}
    {#if other && state === ""}<p>{t.account.codeDisabled}</p>{/if}
    {#if state === "expired" || state === "unreachable"}<p class="err" role="status">{state === "expired" ? t.account.expired : t.account.unreachable}</p>{/if}
    <!-- Apple's button: Apple's logo artwork (as its own web button draws it) as tall as the button, black or white only,
         its title Apple's wording (HIG, Sign in with Apple). Google's "G" unchanged. -->
    <button class="idp apple" onclick={() => inApp("apple")} disabled={state === "busy"}>
      <svg viewBox="6 6 44 44" aria-hidden="true"><path d="M28.2226562,20.3846154 C29.0546875,20.3846154 30.0976562,19.8048315 30.71875,19.0317864 C31.28125,18.3312142 31.6914062,17.352829 31.6914062,16.3744437 C31.6914062,16.2415766 31.6796875,16.1087095 31.65625,16 C30.7304687,16.0362365 29.6171875,16.640178 28.9492187,17.4494596 C28.421875,18.06548 27.9414062,19.0317864 27.9414062,20.0222505 C27.9414062,20.1671964 27.9648438,20.3121424 27.9765625,20.3604577 C28.0351562,20.3725366 28.1289062,20.3846154 28.2226562,20.3846154 Z M25.2929688,35 C26.4296875,35 26.9335938,34.214876 28.3515625,34.214876 C29.7929688,34.214876 30.109375,34.9758423 31.375,34.9758423 C32.6171875,34.9758423 33.4492188,33.792117 34.234375,32.6325493 C35.1132812,31.3038779 35.4765625,29.9993643 35.5,29.9389701 C35.4179688,29.9148125 33.0390625,28.9122695 33.0390625,26.0979021 C33.0390625,23.6579784 34.9140625,22.5588048 35.0195312,22.474253 C33.7773438,20.6382708 31.890625,20.5899555 31.375,20.5899555 C29.9804688,20.5899555 28.84375,21.4596313 28.1289062,21.4596313 C27.3554688,21.4596313 26.3359375,20.6382708 25.1289062,20.6382708 C22.8320312,20.6382708 20.5,22.5950413 20.5,26.2911634 C20.5,28.5861411 21.3671875,31.013986 22.4335938,32.5842339 C23.3476562,33.9129053 24.1445312,35 25.2929688,35 Z" /></svg>
      <span>{t.mobile.apple}</span>
    </button>
    <button class="idp" onclick={() => inApp("google")} disabled={state === "busy"}>
      <svg viewBox="0 0 48 48" aria-hidden="true"><path fill="#EA4335" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"/><path fill="#4285F4" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"/><path fill="#FBBC05" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"/><path fill="#34A853" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"/></svg>
      <span>{t.mobile.google}</span>
    </button>
    <button class="idp" onclick={() => inApp("github")} disabled={state === "busy"}>
      <svg viewBox="0 0 98 96" aria-hidden="true"><path class="gh" d="M41.4395 69.3848C28.8066 67.8535 19.9062 58.7617 19.9062 46.9902C19.9062 42.2051 21.6289 37.0371 24.5 33.5918C23.2559 30.4336 23.4473 23.7344 24.8828 20.959C28.7109 20.4805 33.8789 22.4902 36.9414 25.2656C40.5781 24.1172 44.4062 23.543 49.0957 23.543C53.7852 23.543 57.6133 24.1172 61.0586 25.1699C64.0254 22.4902 69.2891 20.4805 73.1172 20.959C74.457 23.543 74.6484 30.2422 73.4043 33.4961C76.4668 37.1328 78.0937 42.0137 78.0937 46.9902C78.0937 58.7617 69.1934 67.6621 56.3691 69.2891C59.623 71.3945 61.8242 75.9883 61.8242 81.252L61.8242 91.2051C61.8242 94.0762 64.2168 95.7031 67.0879 94.5547C84.4102 87.9512 98 70.6289 98 49.1914C98 22.1074 75.9883 0 48.9043 0C21.8203 0 0 22.1074 0 49.1914C0 70.4375 13.4941 88.0469 31.6777 94.6504C34.2617 95.6074 36.75 93.8848 36.75 91.3008L36.75 83.6445C35.4102 84.2188 33.6875 84.6016 32.1562 84.6016C25.8398 84.6016 22.1074 81.1563 19.4277 74.7441C18.375 72.1602 17.2266 70.6289 15.0254 70.3418C13.877 70.2461 13.4941 69.7676 13.4941 69.1934C13.4941 68.0449 15.4082 67.1836 17.3223 67.1836C20.0977 67.1836 22.4902 68.9063 24.9785 72.4473C26.8926 75.2227 28.9023 76.4668 31.2949 76.4668C33.6875 76.4668 35.2187 75.6055 37.4199 73.4043C39.0469 71.7773 40.291 70.3418 41.4395 69.3848Z"/></svg>
      <span>{t.mobile.github}</span>
    </button>
    <p class="or">{t.mobile.or}</p>
    <EmailSignIn {other} {language} {ondone} />
  {:else}
  {#if other && state === ""}<p>{t.account.codeDisabled}</p>{/if}
  {#if state === "wait"}
    <p role="status">{t.account.waiting}</p>
    <div class="row">
      <button class="btn" onclick={cancel}>{t.cancel}</button>
      <button class="btn" onclick={() => api.openAccountPage(url).catch(console.error)}>{t.account.openAgain}</button>
    </div>
  {:else}
    {#if state === "expired" || state === "unreachable"}<p class="err" role="status">{state === "expired" ? t.account.expired : t.account.unreachable}</p>{/if}
    <div class="row">
      <button class="btn primary" onclick={begin} disabled={state === "busy"}>
        {state === "expired" || state === "unreachable" ? t.tryAgain : other ? t.account.other : t.account.signIn}
      </button>
    </div>
  {/if}
  {/if}
</div>

<style>
  .signin { display: grid; gap: 8px; justify-items: start; }
  /* The iPhone's provider buttons: one size for all three (Apple's no smaller than the others), 44 pt tall, the title
     43% of that (HIG, Sign in with Apple); each logo's centre and each title's start line up. */
  .idp {
    display: flex; align-items: center; width: 100%; max-width: 360px; min-height: 44px; padding: 0 12px; border-radius: var(--r);
    background: #fff; color: #1f1f1f; border: 1px solid #747775; font: 500 19px/1 system-ui, -apple-system, sans-serif; cursor: pointer;
  }
  .idp svg { flex: none; width: 20px; height: 20px; margin-right: 10px; }
  .idp span { flex: 1; padding-right: 30px; text-align: center; }
  .idp:disabled { opacity: 0.6; }
  .gh { fill: currentColor; }
  .apple { background: #000; color: #fff; border-color: #000; }
  .apple svg { width: 44px; height: 44px; margin: 0 -2px 0 -12px; fill: currentColor; }
  :global([data-theme="dark"]) .idp { background: #131314; color: #e3e3e3; border-color: #8e918f; }
  :global([data-theme="dark"]) .apple { background: #fff; color: #000; border-color: #fff; }
  .or { display: flex; align-items: center; gap: 12px; width: 100%; max-width: 360px; color: var(--w-sub); }
  .or::before, .or::after { content: ""; flex: 1; height: 1px; background: currentColor; opacity: 0.4; }
  .signin p { margin: 0; }
  .row { display: flex; gap: 8px; flex-wrap: wrap; }
  .err { color: var(--warn); }
</style>
