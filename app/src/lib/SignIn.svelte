<script lang="ts">
  // Signing in to Ask Autoheal: the page opens in the system browser (GitHub, Google or an email code; the invite code
  // is asked there), and the app asks the service every 2 s whether it's done. Used by Ask Autoheal, the tour, the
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

  function cancel() {
    gen++;
    show("");
  }
</script>

<div class="signin" bind:this={root}>
  {#if document.documentElement.dataset.os === "ios"}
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
  .signin p { margin: 0; }
  .row { display: flex; gap: 8px; flex-wrap: wrap; }
  .err { color: var(--warn); }
</style>
