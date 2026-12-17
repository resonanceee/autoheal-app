<script lang="ts">
  // The phone check on the computer (issue #42): the Phone tile (no `link`), or a phone signed in to the same account
  // that asked for one (`link`, the service's link.rs). Waits for the phone on USB, running the service's phone check
  // every 3 s until it reads one, then shows the result. With a link every step goes back to the phone: opened,
  // phone_seen, checking, done; failed when the view closes without a result, and at once for an iPhone on Windows.
  // Gone on the proxy (`gone`, or "closed" from a report: expired, the phone gave up): the view closes quietly.
  import { onDestroy, onMount } from "svelte";
  import * as api from "./api";
  import Rows from "./Rows.svelte";
  import { checkRows, stepRows } from "./run.svelte";
  import { t } from "./strings.svelte";

  let { link, gone = false, onback }: { link?: api.PhoneLinkEvent; gone?: boolean; onback: () => void } = $props();
  const windows = document.documentElement.dataset.os === "windows";
  const P = $derived(t.phoneCheck);
  // The phone that asked, else Windows checks Android phones only; undefined: an iPhone or an Android phone.
  // svelte-ignore state_referenced_locally
  const platform = link?.platform ?? (windows ? "android" : undefined);
  const macOnly = windows && platform === "ios";
  let result = $state<api.PhoneResult | null>(null);
  /** The check's line while the phone is there but can't be read yet (not answering, not unlocked since a restart, not trusted, not allowed). */
  let seen = $state("");
  let steps = $state(false);
  let alive = true;
  /** Done or failed went to the phone: nothing more does. */
  let ended = false;

  function quietly() {
    ended = true;
    alive = false;
    onback();
  }

  async function send(state: api.LinkState, summary?: string, findings?: string[]) {
    if (!link || ended) return;
    if (state === "done" || state === "failed") ended = true;
    const res = await api.linkReport({ id: link.id, state, ...(summary && { summary }), ...(findings && { findings }) }).catch(() => null);
    if (res?.error === "closed" && alive && !result) quietly();
  }

  async function watch() {
    let told = false;
    let checking = false;
    while (alive) {
      // The phone was there but not readable: this round may read it.
      if (told && !checking) {
        checking = true;
        send("checking");
      }
      const r = await api.phoneCheck().catch(() => null);
      if (!alive) return;
      if (r?.phone === "read") {
        result = r;
        // Lines with names that stay on this computer (`evidence.local`: the apps that crash) don't go to the phone.
        const out = { ...r, findings: r.findings.filter((f) => !(f.evidence as { local?: unknown } | undefined)?.local) };
        send("done", r.summary, checkRows(out).map((x) => x.text));
        return;
      }
      seen = r?.phone === "seen" ? r.summary : "";
      if (seen && !told) {
        told = true;
        send("phone_seen");
      }
      await new Promise((res) => setTimeout(res, 3000));
    }
  }

  function again() {
    result = null;
    seen = "";
    alive = true;
    watch();
  }

  onMount(() => {
    if (macOnly) return void send("failed", P.macOnly);
    send("opened");
    watch();
  });
  onDestroy(() => {
    alive = false;
    if (!result) send("failed");
  });
  $effect(() => {
    if (gone && !ended) quietly();
  });

  const stepLines = $derived(platform === "ios" ? [P.stepIos] : platform === "android" ? P.stepsAndroid : [P.stepIos, ...P.stepsAndroid]);
</script>

<div class="scroll">
  <h1 tabindex="-1">{link ? (link.platform === "ios" ? P.titleIos : P.title) : P.titleTile}</h1>
  {#if macOnly}
    <p class="head" role="status">{P.macOnly}</p>
  {:else if result}
    <div class="out" role="status">
      <p class="head">{result.summary}</p>
      <Rows rows={checkRows(result)} />
      {#if result.steps_for_user.length}<Rows rows={stepRows(result.steps_for_user)} />{/if}
    </div>
  {:else}
    <div class="wait">
      <svg class="cable" viewBox="0 0 260 110" aria-hidden="true">
        <rect x="14" y="18" width="40" height="72" rx="8" class="dev" />
        <path d="M30 82h8" class="dev" />
        <rect x="150" y="20" width="92" height="58" rx="5" class="dev" />
        <path d="M136 90h120" class="dev" />
        <path d="M34 90 C34 106, 90 106, 120 88 S 150 72, 158 78" class="wire" />
      </svg>
      <p class="head" role="status" aria-live="polite">{seen || (platform === "ios" ? P.plugIos : P.plug)}</p>
      {#if !seen && platform !== "ios"}<p class="sub">{platform === "android" ? P.usb : P.either}</p>{/if}
      <button class="btn" aria-expanded={steps} onclick={() => (steps = !steps)}>{P.steps}</button>
      {#if steps}<div class="steps"><Rows rows={stepRows(stepLines)} /></div>{/if}
    </div>
  {/if}
</div>

<div class="float end">
  {#if result}<button class="btn" onclick={again}>{P.again}</button>{/if}
  <button class="btn" data-back aria-keyshortcuts="Escape" onclick={onback}>{result || macOnly ? t.done : t.back}</button>
</div>

<style>
  .scroll { height: 100%; overflow: hidden auto; padding: 26px 30px 0; display: grid; grid-auto-rows: max-content; gap: 16px; align-content: start; }
  .scroll::after { content: ""; height: var(--below-capsule); }
  h1 { font-size: 26px; font-weight: 600; line-height: 1.2; letter-spacing: -0.01em; }
  h1:focus { outline: none; }
  .float.end { background: none; border: 0; box-shadow: none; padding: 0; gap: 8px; }
  p { margin: 0; }
  .head { font-size: 19px; font-weight: 600; line-height: 1.3; }
  .sub { color: var(--w-sub); }
  .out { display: grid; gap: 14px; min-width: 0; }
  .wait { display: grid; justify-items: center; gap: 12px; padding: 24px 0; text-align: center; }
  .steps { justify-self: stretch; text-align: start; }
  .cable { width: 260px; max-width: 100%; height: auto; }
  .dev { fill: none; stroke: var(--w-fg); stroke-width: 3; stroke-linecap: round; }
  .wire { fill: none; stroke: var(--acc); stroke-width: 3; stroke-linecap: round; stroke-dasharray: 6 6; }
  @media (prefers-reduced-motion: no-preference) {
    .wire { animation: flow 1s linear infinite; }
  }
  @keyframes flow { to { stroke-dashoffset: -12; } }
</style>
