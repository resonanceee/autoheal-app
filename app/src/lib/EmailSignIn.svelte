<script lang="ts">
  // The iPhone's sign-in: the emailed six-digit code inside the app, no browser and no other providers (App Store
  // guidelines 4.0 and 4.8). Same flow as the browser's (`signIn` starts it), its email and code steps through the
  // proxy's in-app API. Same props as SignIn.svelte, which shows this on iOS.
  import { tick } from "svelte";
  import * as api from "./api";
  import { lang, languages, t as appT, type Lang } from "./strings.svelte";

  let { other = false, language, ondone }: { other?: boolean; language?: Lang; ondone: () => void | Promise<void> } = $props();
  const t = $derived(language ? languages[language].strings : appT);
  let step = $state<"email" | "code">("email");
  let email = $state("");
  let code = $state("");
  let flow = "";
  let busy = $state(false);
  let err = $state("");
  let root: HTMLElement;

  const say = (e: string) => (err = t.mobile.errors[e] ?? t.account.unreachable);

  async function send(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    err = "";
    if (other) await api.signOut().catch(() => {});
    // A flow lives 10 minutes: a new one for every code asked.
    const s = await api.signIn(language ?? lang.current).catch(() => ({ error: "unreachable" }));
    const r = "error" in s ? s : await api.signInEmail((flow = s.flow), email.trim()).catch(() => ({ error: "unreachable" }));
    busy = false;
    if ("error" in r) return say(r.error);
    step = "code";
    code = "";
    await tick();
    root.querySelector<HTMLInputElement>("#signin-code")?.focus();
  }

  async function verify(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    err = "";
    const r = await api.signInCode(flow, code).catch(() => ({ error: "unreachable" }));
    busy = false;
    if ("error" in r) return say(r.error === "expired" ? "code_expired" : r.error);
    if (r.status === "done") return ondone();
    say("unreachable");
  }
</script>

<div class="signin" bind:this={root}>
  {#if other && step === "email"}<p>{t.account.codeDisabled}</p>{/if}
  {#if step === "email"}
    <form onsubmit={send}>
      <label for="signin-email">{t.mobile.email}</label>
      <input id="signin-email" type="email" autocomplete="email" inputmode="email" autocapitalize="off" spellcheck="false" maxlength="254" required bind:value={email} />
      <button class="btn primary" disabled={busy || !email.trim()}>{t.mobile.sendCode}</button>
    </form>
  {:else}
    <form onsubmit={verify}>
      <label for="signin-code">{t.mobile.codeSent(email.trim())}</label>
      <input id="signin-code" class="code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9 ]{"{6,7}"}" maxlength="7" required bind:value={code} />
      <button class="btn primary" disabled={busy || code.replace(/\s/g, "").length !== 6}>{t.mobile.verify}</button>
      <button type="button" class="link" onclick={() => ((step = "email"), (err = ""))}>{t.mobile.otherEmail}</button>
    </form>
  {/if}
  {#if err}<p class="err" role="alert">{err}</p>{/if}
</div>

<style>
  .signin, form { display: grid; gap: 8px; justify-items: start; }
  .signin p { margin: 0; }
  label { font-weight: 600; }
  input {
    width: 100%; max-width: 360px; padding: 11px 14px; border-radius: var(--r); border: 1.5px solid color-mix(in srgb, var(--w-fg) 40%, transparent);
    background: var(--pane); font: inherit; color: inherit;
  }
  .code { letter-spacing: 0.2em; max-width: 200px; }
  .err { color: var(--warn); }
  .link { background: none; border: 0; padding: 0; color: var(--w-sub); text-decoration: underline; font: inherit; cursor: pointer; }
</style>
