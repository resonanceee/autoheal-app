<script lang="ts" module>
  import type { Run } from "./run.svelte";
  import { sttAvailable, revealFile, sttModel, sttStart, sttStop, type Result } from "./api";
  /** `prior`: the earlier result a "Still not working" conversation starts from, shown as context. */
  export type Turn = { me: string } | { ai: string } | { run: Run } | { prior: Result };
</script>

<script lang="ts">
  // "Ask Autoheal": free-text problems go to the AI agent through the same `fix` call; each run is one assistant message.
  import { onDestroy, tick } from "svelte";
  import { catText, lang, osName, t } from "./strings.svelte";
  import { checkRows, pastOutcome, stepRows } from "./run.svelte";
  import Icon from "./Icon.svelte";
  import Rows from "./Rows.svelte";
  import Tips from "./Tips.svelte";
  import Changes from "./Changes.svelte";
  import Logo from "./Logo.svelte";
  import Preview from "./Preview.svelte";
  import { metaText } from "./found";

  let {
    turns, queued, online, why, note, busy, onredeem, onnew, onsend, onunqueue, onreply, onstop, onundo, onsave, onrestart, onretry, onworks, onstill, onlist, ondetails, onrecover,
  }: {
    turns: Turn[];
    /** Messages sent while a run was going; the page sends them one by one, in order, as runs end. */
    queued: { id: number; text: string }[];
    online: boolean;
    /** Why it can't run when `online` is false: "not_set_up" (no key), "offline", "unreachable", "limit_reached", or
     *  (beta) "invite_required" / "code_disabled": then the thread shows the invite code form. */
    why: string;
    /** The service's sentence for "limit_reached" (when the questions reset); shown in place of the offline text. */
    note: string;
    busy: boolean;
    /** Beta: redeems an invite code; resolves "" when it worked (the page then has the assistant ready), else the error. */
    onredeem: (code: string) => Promise<string>;
    /** "New chat": drops the conversation (no confirm; only context is lost). */
    onnew: () => void;
    /** Sends, or queues while `busy`. */
    onsend: (text: string) => void;
    onunqueue: (id: number) => void;
    onreply: (run: Run, kind: string, value: string) => void;
    onstop: () => void;
    onundo: (run: Run) => void;
    onsave: (run: Run) => void;
    onrestart: (run: Run) => void;
    onretry: (run: Run) => void;
    onworks: () => void;
    onstill: (run: Run) => void;
    /** Back to the problem list (while the assistant can't run). */
    onlist: () => void;
    /** That run's History entry (its long explanation and checks); missing: no link (website demo). */
    ondetails?: (run: Run) => void;
    /** The recovery screen searching `query`: every find, not only the few the chat shows. */
    onrecover?: (query: string) => void;
  } = $props();

  let text = $state("");
  let canListen = $state(false);
  sttAvailable().then((ok) => (canListen = ok));
  const invite = $derived(why === "invite_required" || why === "code_disabled");
  let code = $state("");
  let codeErr = $state("");
  let redeeming = $state(false);
  // A disabled code is said at once; the other errors after a try.
  const codeWhy = $derived(codeErr || (why === "code_disabled" ? "code_disabled" : ""));
  let codeInput = $state<HTMLInputElement>();
  // The field is the first thing to use: a disabled button alone read as "broken" to a tester.
  $effect(() => codeInput?.focus());
  async function redeemCode(e: SubmitEvent) {
    e.preventDefault();
    if (!code.trim()) {
      codeErr = "empty";
      codeInput?.focus();
      return;
    }
    redeeming = true;
    codeErr = await onredeem(code.trim());
    redeeming = false;
  }
  let thread: HTMLElement;
  let capsule = $state<HTMLElement>();
  // Messages scrolled under the capsule: it turns near-solid so their text doesn't show through it.
  let under = $state(false);
  const measure = () => (under = !!capsule && thread.lastElementChild!.getBoundingClientRect().bottom > capsule.getBoundingClientRect().top);
  const last = $derived(turns.at(-1));
  const lastRun = $derived(last && "run" in last ? last.run : null);
  // A pending free-text question (e.g. a WiFi password) is answered through the capsule; a yes/no or a choice by its chips.
  const pending = $derived(
    lastRun?.result?.status === "needs_user" && !lastRun.calm && !lastRun.result.needs_user?.kind.startsWith("confirm_") && !lastRun.result.needs_user?.options?.length
      ? lastRun.result.needs_user
      : null,
  );
  const secret = $derived(!!pending?.kind.includes("password"));

  $effect(() => {
    // Keep the newest message in view as steps stream in.
    void [turns.length, queued.length, lastRun?.steps.length, lastRun?.result, lastRun?.note];
    tick().then(() => {
      thread?.scrollTo({ top: thread.scrollHeight });
      if (thread) measure();
    });
  });

  // Speaking instead of typing: recorded and turned into text on this computer (stt.rs), then left in the box to edit;
  // never sent by itself. The first use fetches the speech model ("load", with its progress).
  let mic = $state<"" | "load" | "rec" | "busy">("");
  let micPct = $state(0);
  let micSecs = $state(0);
  let micErr = $state("");
  let timer: ReturnType<typeof setInterval> | undefined;
  async function listen() {
    if (mic === "rec") return heard();
    if (mic) return;
    micErr = "";
    try {
      mic = "load";
      await sttModel((p) => (micPct = p.total ? Math.floor((p.done / p.total) * 100) : 0));
      await sttStart();
      micSecs = 0;
      mic = "rec";
      timer = setInterval(() => ++micSecs >= 60 && heard(), 1000);
    } catch (e) {
      mic = "";
      micErr = String(e);
    }
  }
  async function heard() {
    if (mic !== "rec") return; // the minute ran out as the user clicked
    clearInterval(timer);
    mic = "busy";
    try {
      const said = (await sttStop(lang.current)).text;
      if (said) text = text.trim() ? `${text.trim()} ${said}` : said;
      else micErr = "nothing";
    } catch (e) {
      micErr = String(e);
    }
    mic = "";
    document.getElementById("reply")?.focus();
  }
  onDestroy(() => {
    clearInterval(timer);
    if (mic === "rec") sttStop("").catch(() => {});
  });
  const micLine = $derived(
    mic === "load" ? t.voiceSetup(micPct) : mic === "rec" ? t.voiceListening : mic === "busy" ? t.voiceBusy : micErr ? (t.voiceError[micErr as keyof typeof t.voiceError] ?? t.voiceError.failed) : "",
  );

  function submit(e: SubmitEvent) {
    e.preventDefault();
    const s = text.trim();
    if (!s) return;
    text = "";
    micErr = "";
    if (pending && lastRun && !busy) onreply(lastRun, pending.kind, s);
    else onsend(s);
  }
</script>

{#snippet details(run: Run)}
  {@const r = run.result!}
  {#if ondetails && (r.details || r.findings.length)}<button class="to-details" onclick={() => ondetails(run)}>{t.details}</button>{/if}
{/snippet}

<div class="scroll" bind:this={thread} onscroll={measure}>
  <div class="head">
    <h1 tabindex="-1">{t.chatTitle}</h1>
    {#if !invite}<small id="chat-why">{online ? t.chatNeedsNet : note || (why === "not_set_up" ? t.chatNotSetUp : t.chatOffline)}</small>{/if}
    {#if turns.length}<button class="new" onclick={onnew} disabled={busy}><Icon name="plus" />{t.chatNew}</button>{/if}
  </div>
  <div class="thread">
    {#if !turns.length && online}
      <div class="ai"><span class="logo" aria-hidden="true"><Logo size={24} /></span><div class="stack"><p>{t.chatEmpty}</p></div></div>
    {/if}
    {#each turns as turn}
      {#if "me" in turn}
        <div class="me"><span class="sr-only">You: </span>{turn.me}</div>
      {:else if "ai" in turn}
        <div class="ai"><span class="logo" aria-hidden="true"><Logo size={24} /></span><div class="stack"><p>{turn.ai}</p></div></div>
      {:else if "prior" in turn}
        {@const p = turn.prior}
        <section class="prior" aria-label={t.chatEarlier}>
          <h2 class="label">{t.chatEarlier} · {catText(p.category).label} · {t.outcome[pastOutcome(p)]}</h2>
          <p>{p.summary}</p>
          {#if p.findings.length}<Rows small rows={checkRows(p, 3)} label={t.stepsTitle} />{/if}
        </section>
      {:else}
        {@const run = turn.run}
        {@const r = run.result}
        {@const isLast = run === lastRun}
        <div class="ai">
          <span class="logo" aria-hidden="true"><Logo size={24} /></span>
          <div class="stack">
            <span class="sr-only">Autoheal: </span>
            {#if run.active}
              <!-- Said only while checks run: the assistant's first progress line is it thinking (a greeting stops there);
                   a second one is a check. The reply replaces it. -->
              {#if !run.params.answer && run.steps.length}<p role="status">{run.params.escalate ? t.chatLookFurther : t.chatStart}</p>{/if}
              {#if run.progressRows.length}<Rows small rows={run.progressRows.slice(-6)} label={t.stepsTitle} />{/if}
              {#if run.longRun}<p class="sub" role="status">{t.workingLong}</p>{/if}
              <div class="chips"><button class="chip" onclick={onstop}>{t.stop}</button></div>
            {:else if run.stopped}
              <p>{t.stopped}</p>
            {:else if run.error}
              <p>{t.errorTitle}. {t.errorHint}</p>
              {#if isLast}<div class="chips"><button class="chip" onclick={() => onretry(run)}>{t.tryAgain}</button></div>{/if}
            {:else if r}
              <!-- An escalated reply carries the checks it inherited: they already show above it. -->
              <!-- Ends with steps only the user can do (no question): what's wrong in one line, then the steps. -->
              <!-- A question back with no steps (which offices?) reads as a plain message, answered in the box. -->
              {@const userSteps = r.status === "needs_user" && !r.needs_user && !run.calm && r.steps_for_user.length > 0}
              <!-- A fix Autoheal offers is only its one-line question; a fix done only its one line. The why and the
                   checks are behind Details (History, the report). -->
              {@const offer = r.status === "needs_user" && !!r.needs_user?.kind.startsWith("confirm_") && !run.calm}
              {@const brief = offer || (r.status === "fixed" && !run.calm)}
              {#if r.findings.length && !run.params.escalate && !userSteps && !brief}<Rows small rows={checkRows(r, 3)} label={t.stepsTitle} />{/if}
              {#if userSteps}
                <p>{r.summary}</p>
                <Rows rows={stepRows(r.steps_for_user)} label={t.userStepsTitle(r.steps_for_user.length)} />
                {#if r.os_limit}<p class="sub limit"><Icon name="lock" />{t.osLimit(osName)}</p>{/if}
              {:else if run.calm}
                <p>{r.status === "failed" ? r.summary : t.declinedLead}</p>
              {:else if !offer}
                <p>{r.summary}</p>
                {#if (r.status === "healthy" || r.status === "fixed") && r.tips?.length}<Tips category={r.category} tips={r.tips} small />{/if}
              {/if}
              {#if r.steps_for_user.length && !run.calm && !userSteps && !offer}<Rows rows={stepRows(r.steps_for_user)} label={t.notYourFaultSteps} />{/if}
              <!-- What it changed, with Undo as a quiet link there (on the latest answer only). -->
              {#if run.applied.length && run.undo !== "done"}
                <Changes {run} small onundo={isLast && !run.calm && r.status !== "needs_reboot" ? () => onundo(run) : undefined} />
              {/if}
              {#if r.status === "needs_user" && r.needs_user && !run.calm}
                {@const need = r.needs_user}
                {#if need.finds?.length}
                  <!-- File recovery: each find with its preview (the latest answer only); several: Restore on the one wanted. -->
                  <ul class="finds">
                    {#each need.finds as f (f.id)}
                      <li>
                        <span class="tile" aria-hidden="true"><Icon name={f.kind === "folder" ? "folder" : "file"} /></span>
                        <span class="what">
                          <b id="find-{f.id}">{f.name}</b>
                          <small>{f.from}</small>
                          <small>{metaText(f)}</small>
                          {#if isLast}<Preview {f} />{/if}
                        </span>
                        {#if need.kind === "choose_found" && isLast}
                          <button class="chip" aria-describedby="find-{f.id}" onclick={() => onreply(run, need.kind, f.id)}>{t.recover.restore}</button>
                        {/if}
                      </li>
                    {/each}
                  </ul>
                  {#if (need.more ?? 0) > 0 && isLast && onrecover}
                    <div class="chips"><button class="chip" onclick={() => onrecover(need.query ?? "")}>{t.recover.showAll(need.finds.length + (need.more ?? 0))}</button></div>
                  {/if}
                {/if}
                <p class="question">{need.prompt}</p>
                {#if need.options?.length && isLast}
                  <div class="chips" role="group" aria-label={need.prompt}>
                    {#each need.options as o}<button class="chip big" onclick={() => onreply(run, need.kind, o)}>{o}</button>{/each}
                  </div>
                {:else if need.kind.startsWith("confirm_") && isLast}
                  <div class="chips" role="group" aria-label={need.prompt}>
                    <button class="chip big yes" onclick={() => onreply(run, need.kind, "yes")}>{t.yes}</button>
                    <button class="chip big" onclick={() => onreply(run, need.kind, "no")}>{t.no}</button>
                  </div>
                {/if}
                {#if brief}{@render details(run)}{/if}
              {:else if brief}
                {@render details(run)}
              {/if}
              {#if !(r.status === "needs_user" && r.needs_user && !run.calm) && isLast}
                <!-- Steps to follow: the replies a user gives after trying them, so the conversation never stops there. -->
                {@const replies = r.steps_for_user.length > 0 && !run.calm && r.status !== "needs_reboot" && run.undo !== "done"}
                {@const info = r.category === "info"}
                <!-- What an app is (and how to remove it): nothing was broken, so no "it works" replies. -->
                {#if replies}
                  <div class="chips" role="group" aria-label={t.userStepsTitle(r.steps_for_user.length)}>
                    {#if !info}
                      <button class="chip big yes" onclick={onworks}>{t.replyDone}</button>
                      <button class="chip big" onclick={() => onsend(t.replyNoHelp)}>{t.replyNoHelp}</button>
                    {/if}
                    <button class="chip big" onclick={() => onsend(t.replyCantFind)}>{t.replyCantFind}</button>
                  </div>
                {/if}
                <div class="chips">
                  {#if info && r.status !== "failed"}
                    <!-- only "Save report": a follow-up question goes in the box -->
                  {:else if (r.status === "fixed" || r.status === "healthy") && !replies}
                    <button class="chip big yes" onclick={onworks}>{t.chatWorks}</button>
                  {:else if r.status === "not_your_fault" || userSteps}
                    <button class={replies ? "chip" : "chip big yes"} onclick={() => onretry(run)}>{t.checkAgain}</button>
                    {#if userSteps && !replies}<button class="chip" onclick={onworks}>{t.chatWorks}</button>{/if}
                  {:else if r.status === "needs_reboot" && !run.calm}
                    <button class="chip" onclick={() => onrestart(run)}>{t.restartNow}</button>
                  {:else if r.status === "failed" && !run.calm}
                    <button class="chip" onclick={() => onretry(run)}>{t.tryAgain}</button>
                  {/if}
                  {#if r.status !== "needs_reboot" && !run.calm && run.undo !== "done" && !replies && !info}
                    <button class="chip big" onclick={() => onstill(run)}>{t.tellAutoheal}</button>
                  {/if}
                  <button class="chip" onclick={() => onsave(run)}>{t.saveReport}</button>
                </div>
              {/if}
              {#if run.note && run.undo !== "done"}<p class="sub" role="status">{run.note}{#if run.saved && run.note === t.saved} <button class="chip" onclick={() => revealFile(run.saved).catch(console.error)}>{t.showInFolder}</button>{/if}</p>{/if}
            {/if}
          </div>
        </div>
      {/if}
    {/each}
    <!-- The assistant can't run (no key yet, or offline): said where the answer would be, with the way back to the list. -->
    {#if !online && invite}
      <form class="invite" onsubmit={redeemCode}>
        <label for="invite-code">{t.inviteTitle}</label>
        <div class="row">
          <input id="invite-code" bind:this={codeInput} bind:value={code} placeholder="AH-XXXX-XXXX" autocomplete="off" autocapitalize="characters" spellcheck="false" aria-describedby="invite-error" />
          <button class="btn primary" disabled={redeeming}>{t.continue}</button>
        </div>
        <p id="invite-error" class="err" role="status">{codeWhy ? t.inviteError[codeWhy as keyof typeof t.inviteError] ?? t.inviteError.unreachable : ""}</p>
      </form>
    {:else if !online}
      <div class="ai" role="status">
        <span class="logo" aria-hidden="true"><Logo size={24} /></span>
        <div class="stack">
          <p>{note || (why === "not_set_up" ? t.chatCantNotSetUp : t.chatCantOffline)}</p>
          <div class="chips"><button class="chip big yes" onclick={onlist}>{t.chatToList}</button></div>
        </div>
      </div>
    {/if}
    {#each queued as q (q.id)}
      <div class="me queued">
        <span><small>{t.chatQueued}</small>{q.text}</span>
        <button class="unqueue" aria-label="{t.chatUnqueue}: {q.text}" onclick={() => { onunqueue(q.id); document.getElementById("reply")?.focus(); }}><Icon name="x" /></button>
      </div>
    {/each}
  </div>
</div>

<!-- No box while the assistant can't run: a disabled one only invites typing (the thread says why, and the way on). -->
{#if online}
  <form class="float glass" class:under bind:this={capsule} onsubmit={submit}>
    <label class="sr-only" for="reply">{pending ? pending.prompt : t.chatPlaceholder}</label>
    <input
      id="reply"
      type={secret ? "password" : "text"}
      bind:value={text}
      placeholder={pending ? t.chatAnswerPlaceholder : t.chatPlaceholder}
      autocomplete="off"
      aria-describedby="chat-why"
    />
    <p class="voice-line glass" class:rec={mic === "rec"} role="status" hidden={!micLine}>
      {micLine}{#if mic === "rec"}<span aria-hidden="true"> {Math.floor(micSecs / 60)}:{String(micSecs % 60).padStart(2, "0")}</span>{/if}
    </p>
    {#if canListen && !secret}
      <button type="button" class="mic" class:rec={mic === "rec"} aria-label={mic === "rec" ? t.voiceStop : t.voice} title={mic === "rec" ? t.voiceStop : t.voice}
        aria-disabled={mic === "load" || mic === "busy"} onclick={listen}><Icon name={mic === "rec" ? "stop" : "audio"} /></button>
    {/if}
    <button class="go" aria-label={t.chatSend} disabled={!text.trim()}><Icon name="arrow" /></button>
  </form>
{/if}

<style>
  .scroll { height: 100%; overflow: hidden auto; padding: 26px 30px 0; display: grid; grid-auto-rows: max-content; gap: 18px; align-content: start; }
  /* Room under the last message for the capsule (see app.html --below-capsule). */
  .scroll::after { content: ""; height: var(--below-capsule); }
  .head { display: flex; align-items: baseline; gap: 12px; flex-wrap: wrap; }
  .head small { color: var(--w-sub); }
  /* Quiet: a text button at the end of the heading row. */
  .new {
    margin-left: auto; align-self: center; display: inline-flex; align-items: center; gap: 6px; padding: 6px 10px;
    border: 0; border-radius: var(--r); background: none; color: var(--w-sub); font-size: 14px; font-weight: 600;
  }
  .new :global(.ic) { width: 16px; height: 16px; }
  .new:hover:not(:disabled) { background: var(--row-hover); color: var(--w-fg); }
  .new:disabled { opacity: 0.55; cursor: not-allowed; }
  h1 { font-size: 26px; font-weight: 600; letter-spacing: -0.01em; }
  h1:focus { outline: none; }
  .thread { display: grid; gap: 14px; align-content: start; max-width: 680px; }
  .me {
    justify-self: end; max-width: 78%; padding: 10px 15px; border-radius: 18px 18px 4px 18px;
    background: var(--me); border: 1px solid var(--edge); box-shadow: inset 0 1px 0 var(--spec);
  }
  /* Waiting its turn: no fill, dashed edge, quieter text; the remove button sits in the bubble. */
  .queued {
    display: flex; align-items: start; gap: 6px; padding-right: 6px; color: var(--w-sub);
    background: none; border-style: dashed; border-color: var(--w-sub); box-shadow: none;
  }
  .queued small { display: block; font-size: 12px; font-weight: 600; letter-spacing: 0.02em; }
  .unqueue {
    flex: none; width: 28px; height: 28px; display: grid; place-items: center; border: 0; border-radius: 50%;
    background: none; color: var(--w-sub);
  }
  .unqueue:hover { background: var(--row-hover); color: var(--w-fg); }
  .unqueue :global(.ic) { width: 16px; height: 16px; }
  .ai { display: grid; grid-template-columns: 24px 1fr; gap: 12px; align-items: start; }
  /* 3px down: the mark's strokes end on the first line's baseline (16px text, 24px lines), like a word. */
  .logo { display: grid; width: 24px; height: 24px; margin-top: 3px; }
  .stack { display: grid; gap: 10px; min-width: 0; }
  .stack p { margin: 0; }
  .sub { color: var(--w-sub); }
  .invite { display: grid; gap: 8px; max-width: 420px; }
  .invite label { font-weight: 600; }
  .invite .row { display: flex; gap: 8px; }
  /* Like the page's .field (the answer box). */
  .invite input { flex: 1; min-width: 0; padding: 11px 14px; border-radius: var(--r); border: 1.5px solid color-mix(in srgb, var(--w-fg) 40%, transparent); background: var(--pane); letter-spacing: 0.04em; }
  .invite .err { margin: 0; min-height: 1.4em; color: var(--warn); }
  .limit { display: flex; gap: 8px; }
  .limit :global(.ic) { width: 16px; height: 16px; margin-top: 3px; }
  .question { font-weight: 600; }
  .finds { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; }
  .finds li { display: flex; align-items: flex-start; gap: 10px; padding: 10px 12px; border-radius: var(--r); border: 1px solid var(--hair); background: var(--cardm); }
  .finds .tile { width: 32px; height: 32px; border-radius: 8px; flex: none; display: grid; place-items: center; background: var(--acc-soft); color: var(--acc); }
  .finds .what { flex: 1; display: grid; min-width: 0; }
  .finds b { font-weight: 600; overflow-wrap: anywhere; }
  .finds small { color: var(--w-sub); font-size: 13.5px; overflow-wrap: anywhere; }
  /* Quiet: the way to the long explanation, never a main action. */
  .to-details { justify-self: start; background: none; border: 0; padding: 2px 0; color: var(--w-sub); font-size: 14px; font-weight: 600; text-decoration: underline; }
  .to-details:hover { color: var(--w-fg); }
  .prior { display: grid; gap: 8px; padding: 12px 14px; border-radius: var(--r); border: 1px solid var(--hair); color: var(--w-sub); }
  .prior p { margin: 0; }
  .chips { display: flex; gap: 8px; flex-wrap: wrap; }
  .chip.big { min-height: 44px; padding: 0 22px; font-weight: 600; font-size: 15px; }
  .chip:disabled { opacity: 0.55; cursor: not-allowed; }
  form { transition: background-color 0.25s ease; }
  /* Quiet, beside the send button: speaking instead of typing, not a second main action. */
  .mic {
    width: 44px; height: 44px; border-radius: 50%; border: 0; background: none; color: var(--w-sub);
    display: grid; place-items: center; flex: none;
  }
  /* aria-disabled, not disabled: keeps keyboard focus while the model downloads or the text is written. */
  .mic:hover:not([aria-disabled="true"]) { background: var(--row-hover); color: var(--w-fg); }
  .mic[aria-disabled="true"] { opacity: 0.55; cursor: progress; }
  .mic :global(.ic) { width: 20px; height: 20px; }
  .mic.rec, .mic.rec:hover { background: var(--bad-soft); color: var(--bad); }
  .voice-line.rec::before { content: ""; display: inline-block; width: 8px; height: 8px; margin-right: 8px; border-radius: 50%; background: var(--bad); }
  .voice-line span { font-variant-numeric: tabular-nums; }
  .voice-line {
    position: absolute; left: 16px; bottom: calc(100% + 8px); margin: 0; padding: 8px 14px; border-radius: var(--r);
    background: var(--glass-strong); box-shadow: var(--float-shadow); font-size: 14px;
  }
  form.under { background: var(--glass-strong); }
  @media (prefers-reduced-motion: reduce) { form { transition: none; } }
</style>
