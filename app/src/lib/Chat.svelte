<script lang="ts" module>
  import type { Run } from "./run.svelte";
  import { sttAvailable, revealFile, sttModel, sttStart, sttStop, type Result } from "./api";
  import * as api from "./api";
  /** `prior`: the earlier result a "Still not working" conversation starts from, shown as context. */
  /** `images`: the photos sent with that message (in this window's memory only, gone with the chat). */
  export type Turn = { me: string; images?: string[] } | { ai: string } | { run: Run } | { prior: Result };
</script>

<script lang="ts">
  // "Ask Autoheal": free-text problems go to the AI agent through the same `fix` call; each run is one assistant message.
  import { onDestroy, tick } from "svelte";
  import { answerStrings, catText, lang, languages, osName, t, type Lang } from "./strings.svelte";
  import { answerLang } from "./answerlang";
  import { checkRows, pastOutcome, stepRows } from "./run.svelte";
  import { looksRaw, plainLine, replies, type Reply } from "./replies";
  import Icon from "./Icon.svelte";
  import Rows from "./Rows.svelte";
  import Tips from "./Tips.svelte";
  import Changes from "./Changes.svelte";
  import Logo from "./Logo.svelte";
  import Preview from "./Preview.svelte";
  import TrashOffer from "./TrashOffer.svelte";
  import SignIn from "./SignIn.svelte";
  import { agree, consent } from "./consent.svelte";
  import { nudge } from "./nudge";
  const phone = "phone" in document.documentElement.dataset;
  import { metaText } from "./found";
  import { imagesOf, MAX_PHOTOS, shrink } from "./photos";

  let {
    turns, queued, online, why, note, busy, signedIn, onsignedin, onnew, onsend, onunqueue, onreply, onstop, onundo, onsave, onrestart, onretry, onworks, onstill, onlist, ondetails, onrecover, onreport, onnudge, examples,
  }: {
    turns: Turn[];
    /** Messages sent while a run was going; the page sends them one by one, in order, as runs end. */
    queued: { id: number; text: string; images?: string[] }[];
    online: boolean;
    /** Why it can't run when `online` is false: "not_set_up" (no key), "offline", "unreachable", "limit_reached", or
     *  "sign_in_required" (older services: "invite_required" / "code_disabled"): then the thread shows sign-in. */
    why: string;
    /** The service's sentence for "limit_reached" (when the questions reset), "paused" (when it is back) and "unreachable";
     *  shown in place of the offline text. */
    note: string;
    busy: boolean;
    /** An account is signed in (with "code_disabled": its invite code no longer works, so another account is offered). */
    signedIn: boolean;
    /** Signed in: the page refreshes its status (the assistant is then ready). */
    onsignedin: () => Promise<void>;
    /** "New chat": drops the conversation (no confirm; only context is lost). */
    onnew: () => void;
    /** Sends, or queues while `busy`; `images`: photos with it (photos.ts). */
    onsend: (text: string, images?: string[]) => void;
    onunqueue: (id: number) => void;
    onreply: (run: Run, kind: string, value: string) => void;
    onstop: () => void;
    onundo: (run: Run) => void;
    /** Missing: no Save report (website demo). */
    onsave?: (run: Run) => void;
    onrestart: (run: Run) => void;
    /** Checks again; `said`: the user's reply shown first ("Done"). */
    onretry: (run: Run, said?: string) => void;
    onworks: (run: Run) => void;
    /** Missing: no "Tell Autoheal" (website demo). */
    onstill?: (run: Run) => void;
    /** Back to the problem list (while the assistant can't run). */
    onlist: () => void;
    /** That run's History entry (its long explanation and checks); missing: no link (website demo). */
    ondetails?: (run: Run) => void;
    /** The recovery screen searching `query`: every find, not only the few the chat shows. */
    onrecover?: (query: string) => void;
    /** "Report a problem" about this conversation; missing: no button (website demo). */
    onreport?: () => void;
    /** The phones: the steps for a deeper check from a computer (nudge.ts says when). */
    onnudge?: () => void;
    /** Website demo: example questions under the empty box; a click sends one. */
    examples?: string[];
  } = $props();

  let text = $state("");
  let triesH = $state(0);
  let canListen = $state(false);
  sttAvailable().then((ok) => (canListen = ok));
  const signIn = $derived(why === "sign_in_required" || why === "invite_required" || why === "code_disabled");
  let thread: HTMLElement;
  let capsule = $state<HTMLElement>();
  // Messages scrolled under the capsule: it turns near-solid so their text doesn't show through it.
  let under = $state(false);
  const measure = () => (under = !!capsule && thread.lastElementChild!.getBoundingClientRect().bottom > capsule.getBoundingClientRect().top);
  const last = $derived(turns.at(-1));
  const lastRun = $derived(last && "run" in last ? last.run : null);
  // Sign-in said in the thread after an answer is in that answer's language (issue #29); with none, the app's.
  const lastResult = $derived((turns.findLast((x) => "run" in x) as { run: Run } | undefined)?.run.result);
  const signInLang = $derived(answerLang(lastResult?.language, lang.current, Object.keys(languages) as Lang[]));
  // A pending free-text question (e.g. a WiFi password) is answered through the capsule; a yes/no or a choice by its chips.
  const pending = $derived(
    lastRun?.result?.status === "needs_user" && !lastRun.calm && !lastRun.result.needs_user?.kind.startsWith("confirm_") && !lastRun.result.needs_user?.options?.length
      ? lastRun.result.needs_user
      : null,
  );
  const secret = $derived(!!pending?.kind.includes("password"));

  $effect(() => {
    // Keep the newest message in view as steps stream in. The phones: a finished answer opens at its first line, not
    // at its last step (issue #47).
    void [turns.length, queued.length, lastRun?.steps.length, lastRun?.result, lastRun?.note];
    tick().then(() => {
      if (!thread) return;
      const answer = phone && lastRun?.result && !queued.length ? thread.querySelector(".newest") : null;
      thread.scrollTo({ top: answer ? thread.scrollTop + answer.getBoundingClientRect().top - thread.getBoundingClientRect().top - 8 : thread.scrollHeight });
      measure();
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

  type S = ReturnType<typeof answerStrings>;
  const replyLabel = (k: Reply, s: S) =>
    ({ works: s.replyWorks, still: s.replyStill, thanks: s.orderWorks, done: s.replyDone, cantFind: s.replyCantFind, checkAgain: s.checkAgain, restart: s.restartNow })[k];
  function reply(run: Run, k: Reply, s: S) {
    if (k === "works" || k === "thanks") onworks(run);
    else if (k === "done") onretry(run, s.replyDone);
    else if (k === "checkAgain") onretry(run);
    else if (k === "restart") onrestart(run);
    else onsend(replyLabel(k, s));
  }
  // Photos (issue #46): picked, pasted or dropped, shrunk here without their metadata (photos.ts), shown as thumbnails
  // until sent with the next message. Never with a password answer.
  let photos = $state<string[]>([]);
  let photoErr = $state("");
  let picker = $state<HTMLInputElement>();
  async function addPhotos(files: File[]) {
    photoErr = "";
    for (const f of imagesOf(files)) {
      if (photos.length >= MAX_PHOTOS) {
        photoErr = t.photo.max;
        break;
      }
      try {
        const url = await shrink(f);
        if (photos.length < MAX_PHOTOS) photos.push(url);
      } catch {
        photoErr = t.photo.failed;
      }
    }
    document.getElementById("reply")?.focus();
  }
  const pasted = (e: ClipboardEvent) => {
    const files = [...(e.clipboardData?.items ?? [])].filter((i) => i.kind === "file").map((i) => i.getAsFile()).filter((f): f is File => !!f);
    if (imagesOf(files).length && !secret) {
      e.preventDefault();
      addPhotos(files);
    }
  };
  const dropped = (e: DragEvent) => {
    e.preventDefault();
    if (online && consent.agreed && !secret) addPhotos([...(e.dataTransfer?.files ?? [])]);
  };

  function submit(e: SubmitEvent) {
    e.preventDefault();
    const s = text.trim() || (photos.length ? t.photo.only : "");
    if (!s) return;
    const images = photos.length && !secret ? photos : undefined;
    text = "";
    micErr = "";
    photos = [];
    photoErr = "";
    // An answer to a question with photos is a new message: the photos must reach the assistant.
    if (pending && lastRun && !busy && !images) onreply(lastRun, pending.kind, s);
    else onsend(s, images);
  }
</script>

<!-- An answer's line: a raw technical error is said in plain words, the raw text only under Details (issue #49). -->
{#snippet line(r: Result)}
  {@const plain = plainLine(r.summary)}
  {#if plain === null}<p>{r.summary}</p>
  {:else}
    <p>{plain || answerStrings(r).rawError}</p>
    <details class="raw"><summary>{answerStrings(r).details}</summary><p>{r.summary}</p></details>
  {/if}
{/snippet}

{#snippet details(run: Run)}
  {@const r = run.result!}
  {#if onnudge && nudge(r, run.params.text, run.params.conversation_id)}
    <p class="sub nudge">{document.documentElement.dataset.os === "ios" ? t.mobile.nudgeIos : t.mobile.nudgeAndroid} <button class="link" onclick={onnudge}>{document.documentElement.dataset.os === "ios" ? t.mobile.link.buttonIos : t.mobile.link.button}</button></p>
  {/if}
  {#if ondetails && (r.details || r.findings.length)}<button class="to-details" onclick={() => ondetails(run)}>{answerStrings(r).details}</button>{/if}
{/snippet}

<!-- A photo dropped anywhere on the chat joins the message being written. -->
<svelte:window ondrop={dropped} />

<!-- The heading row stays put above the conversation, which scrolls under it (issue #31). -->
<div class="chat">
  <div class="head">
    <h1 tabindex="-1">{t.chatTitle}</h1>
    <!-- The service's own sentence (questions used up, paused, unreachable) is said once, in the thread below. -->
    {#if !signIn && (online || !note) && !phone}<small id="chat-why">{online ? t.chatNeedsNet : why === "not_set_up" ? t.chatNotSetUp : t.chatOffline}</small>{/if}
    {#if turns.length && onreport}<button class="new report" onclick={onreport}>{t.report.action}</button>{/if}
    {#if turns.length}<button class="new" onclick={onnew} disabled={busy} aria-label={phone ? t.chatNew : undefined}><Icon name="plus" />{#if !phone}{t.chatNew}{/if}</button>{/if}
  </div>
  <div class="scroll" bind:this={thread} onscroll={measure}>
    <div class="thread">
      {#if !turns.length && online}
        <div class="ai"><span class="logo" aria-hidden="true"><Logo size={24} /></span><div class="stack"><p>{t.chatEmpty}</p></div></div>
      {/if}
      {#each turns as turn}
        {#if "me" in turn}
          <div class="me"><span class="sr-only">{t.chatYou} </span>{#if turn.images?.length}<span class="shots">{#each turn.images as src}<img {src} alt="" />{/each}</span>{/if}{turn.me}</div>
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
          <div class="ai" class:newest={isLast}>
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
                <!-- One language per answer (issue #29): its lines and buttons in the language it is written in. -->
                {@const s = answerStrings(r)}
                <!-- An escalated reply carries the checks it inherited: they already show above it. -->
                <!-- Ends with steps only the user can do (no question): what's wrong in one line, then the steps. -->
                <!-- A question back with no steps (which offices?) reads as a plain message, answered in the box. -->
                {@const userSteps = r.status === "needs_user" && !r.needs_user && !run.calm && r.steps_for_user.length > 0}
                <!-- A fix Autoheal offers is only its one-line question; a fix done only its one line. The why and the
                     checks are behind Details (History, the report). -->
                {@const offer = r.status === "needs_user" && (!!r.needs_user?.kind.startsWith("confirm_") || r.needs_user?.kind === "choose_trash") && !run.calm}
                {@const brief = offer || (r.status === "fixed" && !run.calm)}
                <!-- A raw error, or the answer's own line again, is no row: the raw text is under Details (issue #49). -->
                {@const rows = checkRows(r, 3, s).filter((x) => x.text !== r.summary && !looksRaw(x.text))}
                {#if rows.length && !run.params.escalate && !userSteps && !brief}<Rows small {rows} label={s.stepsTitle} />{/if}
                {#if userSteps}
                  {@render line(r)}
                  <Rows rows={stepRows(r.steps_for_user)} label={s.userStepsTitle(r.steps_for_user.length)} />
                  {#if r.os_limit}<p class="sub limit"><Icon name="lock" />{s.osLimit(osName)}</p>{/if}
                {:else if run.calm}
                  {#if r.status === "failed"}{@render line(r)}{:else}<p>{s.declinedLead}</p>{/if}
                {:else if !offer}
                  {@render line(r)}
                  {#if (r.status === "healthy" || r.status === "fixed") && r.tips?.length}<Tips category={r.category} tips={r.tips} small {s} />{/if}
                {/if}
                {#if r.steps_for_user.length && !run.calm && !userSteps && !offer}<Rows rows={stepRows(r.steps_for_user)} label={s.notYourFaultSteps} />{/if}
                <!-- The phones: a deeper check from a computer under a plain answer too (steps, healthy); a brief one has it under Details. -->
                {#if onnudge && !run.calm && !brief && nudge(r, run.params.text, run.params.conversation_id)}
                  <p class="sub nudge">{document.documentElement.dataset.os === "ios" ? t.mobile.nudgeIos : t.mobile.nudgeAndroid} <button class="link" onclick={onnudge}>{document.documentElement.dataset.os === "ios" ? t.mobile.link.buttonIos : t.mobile.link.button}</button></p>
                {/if}
                <!-- What it changed, with Undo as a quiet link there (on the latest answer only). -->
                {#if run.changes.length && run.undo !== "done"}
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
                            <button class="chip" aria-describedby="find-{f.id}" onclick={() => onreply(run, need.kind, f.id)}>{s.recover.restore}</button>
                          {/if}
                        </li>
                      {/each}
                    </ul>
                    {#if (need.more ?? 0) > 0 && isLast && onrecover}
                      <div class="chips"><button class="chip" onclick={() => onrecover(need.query ?? "")}>{s.recover.showAll(need.finds.length + (need.more ?? 0))}</button></div>
                    {/if}
                  {/if}
                  <p class="question">{need.prompt}</p>
                  {#if need.kind === "choose_trash" && need.files?.length}<TrashOffer {need} {s} active={isLast} onreply={(v) => onreply(run, need.kind, v)} />{/if}
                  {#if need.options?.length && isLast}
                    <div class="chips" role="group" aria-label={need.prompt}>
                      {#each need.options as o}<button class="chip big" onclick={() => onreply(run, need.kind, o)}>{o}</button>{/each}
                    </div>
                  {:else if need.kind.startsWith("confirm_") && isLast}
                    <!-- "Can they see you now?" is a check, not an approval (issue #43): its own yes and no. -->
                    {@const check = need.kind === "confirm_works"}
                    <div class="chips" role="group" aria-label={need.prompt}>
                      <button class="chip big yes" onclick={() => onreply(run, need.kind, "yes")}>{check ? s.replyWorks : s.yes}</button>
                      <button class="chip big" onclick={() => onreply(run, need.kind, "no")}>{check ? s.replyStill : s.no}</button>
                    </div>
                  {/if}
                  {#if brief}{@render details(run)}{/if}
                {:else if brief}
                  {@render details(run)}
                {/if}
                {#if r.photo && isLast && !r.findings.length && !r.actions.length && !r.steps_for_user.length && !r.tips?.length}
                  <!-- Only the question asking for a photo: its one chip (the other replies go in the box). -->
                  <div class="chips"><button class="chip big yes" onclick={() => picker?.click()}><Icon name="photo" />{s.photo.add}</button></div>
                {/if}
                {#if !(r.status === "needs_user" && r.needs_user && !run.calm) && isLast}
                  <!-- The replies come from what the answer is (lib/replies.ts); typing hides them: the user's own words
                       answer instead (issue #44). -->
                  {@const rs = replies(r, { calm: run.calm, undone: run.undo === "done" })}
                  {#if rs.length && !text.trim()}
                    <div class="chips">
                      {#each rs as k, i}
                        <button class={i ? "chip big" : "chip big yes"} onclick={() => reply(run, k, s)}>{replyLabel(k, s)}</button>
                      {/each}
                    </div>
                  {/if}
                  {#if r.photo}<div class="chips"><button class="chip big yes" onclick={() => picker?.click()}><Icon name="photo" />{s.photo.add}</button></div>{/if}
                  <!-- Only a question back ("what do you mean?"): nothing was checked or done, so nothing to save.
                       The phones save no files. A quiet link, never one of the replies (issue #49). -->
                  {@const asked = !r.findings.length && !r.actions.length && !r.steps_for_user.length && !r.tips?.length}
                  {#if !asked && !phone && onsave}<button class="to-details" onclick={() => onsave(run)}>{s.saveReport}</button>{/if}
                {/if}
                {#if run.note && run.undo !== "done"}<p class="sub" role="status">{run.note}{#if run.saved} <button class="chip" onclick={() => revealFile(run.saved).catch(console.error)}>{t.showIn(osName)}</button>{/if}</p>{/if}
              {/if}
            </div>
          </div>
        {/if}
      {/each}
      <!-- The assistant can't run (no key yet, or offline): said where the answer would be, with the way back to the list. -->
      {#if !online && signIn}
        <section class="signin" aria-labelledby="signin-label">
          <h2 id="signin-label">{languages[signInLang].strings.account.title}</h2>
          <SignIn language={signInLang} other={signedIn && why === "code_disabled"} ondone={async () => { await onsignedin(); await tick(); document.getElementById("reply")?.focus(); }} />
        </section>
      {:else if online && !consent.agreed}
        <section class="signin" aria-labelledby="consent-label">
          <h2 id="consent-label">{t.mobile.consentTitle}</h2>
          <p>{t.mobile.consent}</p>
          <div class="chips">
            <button class="btn primary" onclick={async () => { agree(); await tick(); document.getElementById("reply")?.focus(); }}>{t.mobile.consentYes}</button>
            <button class="btn" onclick={() => api.openDownload(api.PRIVACY).catch(console.error)}>{t.mobile.privacy}</button>
          </div>
        </section>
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
          <span><small>{t.chatQueued}</small>{#if q.images?.length}<span class="shots">{#each q.images as src}<img {src} alt="" />{/each}</span>{/if}{q.text}</span>
          <button class="unqueue" aria-label="{t.chatUnqueue}: {q.text}" onclick={() => { onunqueue(q.id); document.getElementById("reply")?.focus(); }}><Icon name="x" /></button>
        </div>
      {/each}
    </div>
  </div>
</div>

<!-- No box while the assistant can't run: a disabled one only invites typing (the thread says why, and the way on). -->
{#if online && consent.agreed}
  {@const tries = !turns.length && !queued.length ? (examples ?? []) : []}
  {#if tries.length}
    <div class="tries" bind:clientHeight={triesH}>
      {#each tries as e}<button class="chip" onclick={() => onsend(e)}>{e}</button>{/each}
    </div>
  {/if}
  <form class="float glass" class:under bind:this={capsule} onsubmit={submit} style:bottom={tries.length && triesH ? `${triesH + 28}px` : null}>
    {#if photos.length || photoErr}
      <div class="tray glass">
        {#if photos.length}
          <ul class="thumbs">
            <!-- Unkeyed: the same picture twice is two photos. -->
            {#each photos as src, i}
              <li><img {src} alt="" /><button type="button" class="rm" aria-label="{t.photo.remove} {i + 1}" onclick={() => { photos.splice(i, 1); photoErr = ""; document.getElementById("reply")?.focus(); }}><Icon name="x" /></button></li>
            {/each}
          </ul>
          <p class="sub">{t.photo.note}</p>
        {/if}
        {#if photoErr}<p class="sub" role="status">{photoErr}</p>{/if}
      </div>
    {/if}
    <input bind:this={picker} type="file" accept="image/*" multiple hidden onchange={(e) => { addPhotos([...(e.currentTarget.files ?? [])]); e.currentTarget.value = ""; }} />
    <label class="sr-only" for="reply">{pending ? pending.prompt : t.chatPlaceholder}</label>
    <input
      id="reply"
      type={secret ? "password" : "text"}
      bind:value={text}
      placeholder={pending ? t.chatAnswerPlaceholder : lastRun?.result && (lastRun.result.findings.length || (phone && lastRun.result.steps_for_user.length)) && !busy ? t.chatNotSolved : t.chatPlaceholder}
      autocomplete="off"
      aria-describedby="chat-why"
      onpaste={pasted}
    />
    <p class="voice-line glass" class:rec={mic === "rec"} role="status" hidden={!micLine}>
      {micLine}{#if mic === "rec"}<span aria-hidden="true"> {Math.floor(micSecs / 60)}:{String(micSecs % 60).padStart(2, "0")}</span>{/if}
    </p>
    {#if canListen && !secret}
      <button type="button" class="mic" class:rec={mic === "rec"} aria-label={mic === "rec" ? t.voiceStop : t.voice} title={mic === "rec" ? t.voiceStop : t.voice}
        aria-disabled={mic === "load" || mic === "busy"} onclick={listen}><Icon name={mic === "rec" ? "stop" : "audio"} /></button>
    {/if}
    {#if !secret}
      <button type="button" class="mic" aria-label={t.photo.add} title={t.photo.add} aria-disabled={photos.length >= MAX_PHOTOS}
        onclick={() => (photos.length >= MAX_PHOTOS ? (photoErr = t.photo.max) : picker?.click())}><Icon name="photo" /></button>
    {/if}
    <button class="go" aria-label={t.chatSend} disabled={!text.trim() && !photos.length}><Icon name="arrow" /></button>
  </form>
{/if}

<style>
  .chat { height: 100%; display: grid; grid-template-rows: auto minmax(0, 1fr); }
  .scroll { overflow: hidden auto; padding: 18px 30px 0; display: grid; grid-auto-rows: max-content; gap: 18px; align-content: start; }
  /* Room under the last message for the capsule (see app.html --below-capsule). */
  .scroll::after { content: ""; height: var(--below-capsule); }
  .head { padding: 26px 30px 0; display: flex; align-items: baseline; gap: 12px; flex-wrap: wrap; }
  .head small { color: var(--w-sub); }
  /* Quiet: a text button at the end of the heading row. */
  .new {
    margin-left: auto; align-self: center; display: inline-flex; align-items: center; gap: 6px; padding: 6px 10px;
    border: 0; border-radius: var(--r); background: none; color: var(--w-sub); font-size: 14px; font-weight: 600;
  }
  .new :global(.ic) { width: 16px; height: 16px; }
  /* Both quiet buttons sit together at the row's end. */
  .report + .new { margin-left: 0; }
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
  .nudge .link { background: none; border: 0; padding: 0; font: inherit; color: var(--acc); text-decoration: underline; cursor: pointer; }
  .sub { color: var(--w-sub); }
  .signin { display: grid; gap: 10px; }
  .signin h2 { font-size: 16px; font-weight: 600; }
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
  .raw summary { color: var(--w-sub); font-size: 14px; font-weight: 600; cursor: pointer; }
  .raw p { margin-top: 6px; color: var(--w-sub); font-size: 14px; overflow-wrap: anywhere; }
  .prior { display: grid; gap: 8px; padding: 12px 14px; border-radius: var(--r); border: 1px solid var(--hair); color: var(--w-sub); }
  .prior p { margin: 0; }
  .chips { display: flex; gap: 8px; flex-wrap: wrap; }
  .chip.big { min-height: 44px; padding: 0 22px; font-weight: 600; font-size: 15px; }
  .chip:disabled { opacity: 0.55; cursor: not-allowed; }
  form { transition: background-color 0.25s ease; }
  .tries { position: absolute; left: 24px; right: 24px; bottom: 18px; display: flex; flex-wrap: wrap; justify-content: center; gap: 8px; }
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
  /* The phones (issue #47): a slim one-line bar (title, New chat as an icon), a narrower gutter, one-line chips. */
  :global([data-phone]) .head { padding: 6px 6px 2px 16px; flex-wrap: nowrap; align-items: center; }
  :global([data-phone]) h1 { font-size: 18px; line-height: 1.3; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  :global([data-phone]) .new { flex: none; width: 44px; height: 44px; padding: 0; justify-content: center; }
  :global([data-phone]) .new :global(.ic) { width: 22px; height: 22px; }
  :global([data-phone]) .scroll { padding: 8px 14px 0; }
  :global([data-phone]) .ai { gap: 10px; }
  :global([data-phone]) .chip.big { min-height: 40px; padding: 0 16px; font-size: 14px; }
  /* Photos waiting to be sent: a strip above the capsule, like the voice line. */
  .tray {
    position: absolute; left: 0; right: 0; bottom: calc(100% + 8px); display: grid; gap: 6px; padding: 10px 14px;
    border-radius: var(--r); background: var(--glass-strong); box-shadow: var(--float-shadow); font-size: 14px;
  }
  .tray p { margin: 0; }
  .thumbs { list-style: none; margin: 0; padding: 0; display: flex; gap: 8px; }
  .thumbs li { position: relative; }
  .thumbs img, .shots img { display: block; width: 64px; height: 64px; object-fit: cover; border-radius: 10px; border: 1px solid var(--hair); }
  .rm {
    position: absolute; top: -8px; right: -8px; width: 26px; height: 26px; display: grid; place-items: center; border: 0;
    border-radius: 50%; background: var(--w-fg); color: var(--w-bg, #fff);
  }
  .rm :global(.ic) { width: 14px; height: 14px; }
  .shots { display: flex; gap: 6px; margin-bottom: 6px; }
  .chip :global(.ic) { width: 18px; height: 18px; margin-right: 6px; vertical-align: -3px; }
  @media (prefers-reduced-motion: reduce) { form { transition: none; } }
</style>
