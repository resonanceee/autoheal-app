<script module lang="ts">
  // The website's demo (VITE_AUTOHEAL_DEMO=1 builds only): the real app on the mock engine with scripted fixes for the OS
  // in ?os= and the language in ?lang=: all six rows, a problem Autoheal noticed by itself, and on Windows Recover a deleted
  // file (made-up files). The visitor clicks the rows; left alone, a drawn pointer plays the fixes itself
  // (paused while pointed at, stopped by any click or key, back after 20 s idle). Never touches storage, Tauri or the
  // network. With reduced motion it opens on one finished fix and does not play.
  // Ask Autoheal answers a few scripted examples (lib/demo-chat.ts, chips under the empty box, matched by keywords in
  // what the visitor types, else it says it only answers those); one lap of the tour types the internet one.
  // ?variant=a|b (issue #32 prototypes) adds Ask Autoheal playing itself (lib/demo-chat.ts): the pointer types a question
  // and the conversation runs sped up, with Skip, Stop and Play. b draws a small desktop around the window, opens on Ask
  // Autoheal and shows Autoheal operating a Settings window after the yes.
  import { chatScripts, noticed, raise, scripted, settings } from "./mock";
  import { lang, languages, t, type Lang } from "./strings.svelte";
  import { demoContent, demoMore, demoRecover, type DemoFix } from "./demo-content";
  import { chatStories, demoUi, type DemoLang } from "./demo-chat";

  let fixes: DemoFix[] = [];
  let which: "" | "a" | "b" = "";
  /** The prototype shown (?variant=a|b), "" for today's demo. */
  export const variant = () => which;
  /** The plain demo's example questions under Ask Autoheal's empty box (the variants play theirs themselves). */
  export const examples = () => (which ? [] : chatScripts.map((s) => s.ask));
  /** Called by the page before its first render (only in the demo build, so none of this reaches the app). */
  export function setup() {
    const q = new URLSearchParams(location.search);
    const want = q.get("lang");
    if (want && want in languages) {
      // Like setLang, without remembering it: the demo shares its origin with the website.
      lang.current = want as Lang;
      Object.assign(t, languages[want as Lang].strings);
      document.documentElement.lang = want;
    }
    // SvelteKit focuses <body> after its first navigation, which would pull the page's focus into this frame.
    const focusBody = document.body.focus.bind(document.body);
    document.body.focus = (o?: FocusOptions) => document.hasFocus() && focusBody(o);
    const os = document.documentElement.dataset.os as keyof typeof demoContent;
    const [net, audio, third] = (demoContent[os] ?? demoContent.windows)[lang.current];
    const [slow, fourth, fifth, extra] = (demoMore[os] ?? demoMore.windows)[lang.current];
    // The tour's order (it loops): the internet, what Autoheal noticed by itself (already up when the page opens), then
    // the other rows, so each lap shows different fixes.
    fixes = [net, extra, slow, audio, fourth, third, fifth];
    noticed.push({ category: extra.category, ...extra.flag! });
    for (const f of fixes)
      scripted.set(f.category, {
        steps: f.steps,
        result: {
          category: f.category, status: f.status ?? "fixed", summary: f.summary, root_cause: f.root_cause, findings: f.findings,
          actions: f.actions.map((a) => ({ ...a, status: "applied" as const, journal_id: a.fix + "-1" })),
          needs_user: null, steps_for_user: f.steps_for_user ?? [], ...(f.os_limit && { os_limit: true }),
        },
      });
    const v = q.get("variant");
    which = v === "a" || v === "b" ? v : "";
    if (which) document.documentElement.dataset.variant = which;
    chatScripts.push(...chatStories(os in demoContent ? os : "windows", lang.current as DemoLang, which, demoRecover[lang.current].copied));
  }
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import type { Category, Flag } from "./api";
  import Logo from "./Logo.svelte";

  // `busy`: a run is going; `done`: back to the list from a result or Recover; `go`, `nav`: the page's sections.
  let { flag, start, busy, done, go, nav }: {
    flag: (f: Flag) => void; start: (c: Category) => unknown; busy: () => boolean; done: () => void;
    go: (n: "fix" | "chat") => void; nav: () => string;
  } = $props();

  const mode = variant();
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const dos = document.documentElement.dataset.os;
  const os = dos === "macos" || dos === "linux" ? dos : "windows";
  const ui = demoUi[(lang.current in demoUi ? lang.current : "en") as DemoLang];
  // B's drawn Settings window, in the visitor's system's words; and today's date in the bar (the clock stays 9:41).
  const sys = ui[os];
  const win = ui.windows;
  const today = new Date();
  const date = today.toLocaleDateString(ui.locale);
  const longDate = today.toLocaleDateString(ui.locale, os === "macos" ? { weekday: "short", day: "numeric", month: "short" } : { day: "numeric", month: "short" });
  let hovering = false;
  /** The visitor drives from their first click, tap or key until 20 s without one; meanwhile the demo stays out. */
  let touched = -Infinity;
  const visitor = () => performance.now() - touched < 20_000;
  const paused = () => hovering || document.hidden;
  /** Variants: the conversation stopped (Stop, or the visitor used the chat); Play or Ask Autoheal starts it again. */
  let halted = $state(false);
  /** Skip: the rest of this conversation at once. */
  let fast = $state(false);
  /** A conversation is playing: the bar offers Skip and Stop, else Play. */
  let chatting = $state(false);
  /** Bumped by Stop and Play: whatever the demo was doing gives up. `mine`/`on`: the epoch and section it plays in. */
  let epoch = 0;
  let mine = 0;
  let on = "";
  const gone = () => visitor() || epoch !== mine || nav() !== on;

  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
  /** `ms` of unpaused time (`hover`: pointing at the frame pauses it); false as soon as the visitor takes over. */
  async function wait(ms: number, hover = true) {
    if (fast) return !gone();
    while (ms > 0) {
      await sleep(Math.min(ms, 100));
      if (gone()) return false;
      if (!(hover && paused())) ms -= 100;
    }
    return true;
  }
  async function until(ok: () => unknown) {
    while (!ok()) {
      if (gone()) return false;
      await sleep(100);
    }
    return true;
  }
  // A run started by the demo holds while the tab is hidden (a visitor's own run never waits).
  settings.gate = async () => {
    while (document.hidden && !visitor()) await sleep(100);
  };

  let x = $state(0);
  let y = $state(0);
  let shown = $state(false);
  let press = $state(false);

  /** Moves the pointer onto `sel` and clicks it (`act`: really, for the chat); false when it isn't on screen or the
   *  visitor took over. */
  async function click(sel: string, dx = 0.35, act = false, hover = true) {
    const el = document.querySelector<HTMLElement>(sel);
    if (!el) return false;
    if (!fast && !still) {
      const r = el.getBoundingClientRect();
      [x, y, shown] = [r.left + Math.min(r.width * dx, 160), r.top + r.height / 2, true];
      if (!(await wait(1000, hover))) return false;
      press = true;
      const ok = await wait(450, hover);
      press = false;
      if (!ok) return false;
    } else if (gone()) return false;
    if (act) el.click();
    return true;
  }

  const result = () => document.querySelector(".float.end .btn.primary");

  async function play(f: DemoFix) {
    if (f.flag) {
      const up = { category: f.category, ...f.flag };
      raise(up);
      flag(up);
      if (!(await wait(2400))) return;
    }
    // A main row, or the "Autoheal noticed" row above them (the demo raises only one).
    if (!(await click(document.getElementById(`cat-${f.category}`) ? `#cat-${f.category}` : "[data-spawn]"))) return;
    start(f.category);
    await wait(400);
    shown = false;
    // The run itself takes steps x stepMs.
    while (!result()) {
      if (gone()) return;
      await sleep(100);
    }
    if (!(await wait(4500))) return;
    if (await click(".float.end .btn.primary", 0.5)) done();
    await wait(1200);
  }

  /** Back to the list from wherever the visitor left it: let a run finish, close its result or Recover. */
  async function home() {
    while (busy()) await sleep(200);
    done();
  }

  // --- Ask Autoheal playing itself (variants; in the plain demo one stop of the tour, the internet question)
  let story = 0;
  async function tourChat() {
    await home();
    if (gone()) return;
    go("chat");
    on = "chat";
    if (!(await wait(800))) return;
    story = 0;
    await playChat();
    if (gone()) return;
    // Back to the rows with an empty chat, so the visitor finds the examples there.
    document.querySelector<HTMLButtonElement>(".head .new")?.click();
    go("fix");
    on = "fix";
  }
  /** One conversation: a fresh chat, the question typed and sent, the offer read, yes, the fix and its result. */
  async function converse() {
    const s = chatScripts[story % chatScripts.length];
    if (!(await until(() => !busy()))) return;
    // The real "New chat" (hidden in the variants: the bar's Play does it), without the pointer.
    const fresh = document.querySelector<HTMLButtonElement>(".head .new");
    if (fresh) {
      fresh.click();
      if (!(await wait(400, false))) return;
    }
    if (!(await until(() => document.querySelector("#reply")))) return;
    const box = document.querySelector<HTMLInputElement>("#reply")!;
    box.value = ""; // what an interrupted run left typed
    if (!(await click("#reply", 0.12, false, false))) return;
    for (const ch of s.ask) {
      box.value += ch;
      box.dispatchEvent(new Event("input", { bubbles: true }));
      if (!(await wait(fast || still ? 0 : 45, false))) return;
    }
    if (!(await wait(400, false)) || !(await click("form.float .go", 0.5, true, false))) return;
    story++; // the next one only once this one was asked
    shown = false;
    // The offer, read for a moment, then yes.
    const yes = ".question + .chips .chip.yes";
    if (!(await until(() => !busy() && document.querySelector(yes))) || !(await wait(2600, false))) return;
    if (!(await click(yes, 0.5, true, false))) return;
    shown = false;
    await sleep(300);
    if (!(await until(() => !busy()))) return;
    await wait(5000, false);
  }
  async function playChat() {
    chatting = true;
    settings.stepMs = still ? 0 : 700;
    fast ||= still;
    try {
      await converse();
    } finally {
      chatting = shown = press = false;
      // After a skipped or still conversation, the result stays until Play.
      if (fast) halted = true;
      fast = false;
      settings.stepMs = 750;
    }
  }

  function skip() {
    fast = true;
    settings.stepMs = 0;
    shown = false;
  }
  function stop() {
    epoch++;
    halted = true;
    shown = press = fast = false;
  }
  function again() {
    epoch++;
    halted = false;
    touched = -Infinity;
    if (nav() !== "chat") go("chat");
  }

  // --- Variant B: Autoheal operating Settings after the yes (mock.ts waits for it)
  let operating = $state<"bluetooth" | "mic" | null>(null);
  let flipped = $state(false);
  settings.ui = async (u) => {
    if (fast || still) return;
    const e = epoch;
    const hold = async (ms: number) => {
      for (; ms > 0; ms -= 100) {
        await sleep(100);
        if (fast || epoch !== e) return false;
      }
      return true;
    };
    [operating, flipped] = [u, false];
    try {
      if (!(await hold(900))) return;
      const sw = document.querySelector(".sw-target")?.getBoundingClientRect();
      if (sw) [x, y, shown] = [sw.left + sw.width * 0.3, sw.top + sw.height / 2, true];
      if (!(await hold(1000))) return;
      press = true;
      if (!(await hold(300))) return;
      flipped = true;
      press = false;
      await hold(1200);
    } finally {
      operating = null;
      shown = press = false;
    }
  };

  onMount(() => {
    settings.stepMs = 750;
    const on_ = (t: EventTarget, e: string, fn: (ev: Event) => void, capture = false) => t.addEventListener(e, fn, capture);
    // The demo's own controls and the sections (sidebar, phone tabs) are not the visitor taking over.
    const ours = (ev: Event) => ev.target instanceof Element && !!ev.target.closest(".demo-bar, .demo-tabs, .side nav");
    const touch = (ev: Event) => {
      if (mode && (ours(ev) || (ev instanceof KeyboardEvent && (ev.key === "Tab" || ev.key === "Shift")))) return;
      touched = performance.now();
      shown = press = false;
      if (mode && nav() === "chat") halted = true;
    };
    on_(window, "pointerdown", touch, true);
    on_(window, "keydown", touch, true);
    if (!mode) on_(window, "focus", touch); // the frame itself (Tab from the page); the app's own focus moves don't reach here
    if (still && nav() === "fix") {
      // Reduced motion: one finished fix, no loop; the rows still work.
      settings.stepMs = 0;
      Promise.resolve(start(fixes[0].category)).then(() => (settings.stepMs = 750));
      if (!mode) return;
    }
    const root = document.documentElement;
    on_(root, "pointerenter", () => (hovering = true));
    on_(root, "pointerleave", () => (hovering = false));
    [x, y] = [innerWidth * 0.75, innerHeight + 40];
    let alive = true;
    (async () => {
      await sleep(1500);
      let seen = nav();
      for (let i = 0; alive; ) {
        await sleep(200); // never a tight loop when a row wasn't there to click
        const n = nav();
        // A section picked in the sidebar or the tabs: the demo plays there again.
        if (n !== seen) [seen, halted, touched] = [n, false, -Infinity];
        if (visitor()) continue;
        [mine, on] = [epoch, n];
        if (n === "chat" && mode) {
          if (!halted) await playChat();
        } else if (n === "fix" && !still) {
          // The plain demo's lap: the first fix, then Ask Autoheal, then the other rows.
          const k = i++ % (fixes.length + (mode ? 0 : 1));
          if (!mode && k === 1) await tourChat();
          else {
            await home();
            await play(fixes[k > 1 && !mode ? k - 1 : k]);
          }
        }
      }
    })();
    return () => (alive = false);
  });
</script>

<!-- The sections at phone width, where the sidebar is gone. -->
<nav class="demo-tabs" aria-label={t.nav.label}>
  <button class:on={nav() === "fix"} aria-current={nav() === "fix" ? "page" : undefined} onclick={() => go("fix")}>{t.nav.fix}</button>
  <button class:on={nav() === "chat"} aria-current={nav() === "chat" ? "page" : undefined} onclick={() => go("chat")}>{t.nav.chat}</button>
</nav>
{#if mode}
  {#if nav() === "chat"}
    <div class="demo-bar" role="group" aria-label={ui.label}>
      {#if chatting && !fast}
        <button class="chip" onclick={skip}>{ui.skip}</button>
        <button class="chip" onclick={stop}>{ui.stop}</button>
      {:else}
        <button class="chip" onclick={again}>{ui.play}</button>
      {/if}
    </div>
  {/if}
{/if}

{#snippet icon(name: string)}
  <!-- Our own simple line icons for the drawn desktop (no system artwork). -->
  <svg class="ico" viewBox="0 0 24 24" aria-hidden="true">
    {#if name === "start"}<rect x="3" y="3" width="8" height="8" rx="2" /><rect x="13" y="3" width="8" height="8" rx="2" /><rect x="3" y="13" width="8" height="8" rx="2" /><rect x="13" y="13" width="8" height="8" rx="2" />
    {:else if name === "search"}<circle cx="10.5" cy="10.5" r="6" /><path d="M15 15l5 5" />
    {:else if name === "tasks"}<rect x="3" y="6" width="12" height="12" rx="2" /><path d="M18 8v8M21 10v4" />
    {:else if name === "folder"}<path class="fill" d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
    {:else if name === "globe"}<circle cx="12" cy="12" r="8.5" /><path d="M3.5 12h17M12 3.5c3 3 3 14 0 17M12 3.5c-3 3-3 14 0 17" />
    {:else if name === "wifi"}<path d="M4 9.5a12 12 0 0 1 16 0M7 13a7.5 7.5 0 0 1 10 0M10 16.5a3 3 0 0 1 4 0" /><circle class="fill" cx="12" cy="19" r="1.2" />
    {:else if name === "sound"}<path class="fill" d="M4 9.5h3.5L12 6v12l-4.5-3.5H4z" /><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11" />
    {:else if name === "battery"}<rect x="3" y="8" width="16" height="8" rx="2" /><rect class="fill" x="5" y="10" width="10" height="4" rx="1" /><path d="M21 11v2" />
    {:else if name === "up"}<path d="M7 14l5-5 5 5" />
    {:else if name === "min"}<path d="M7 12h10" />
    {:else if name === "max"}<rect x="7" y="7" width="10" height="10" rx="1.5" />
    {:else if name === "close"}<path d="M7 7l10 10M17 7L7 17" />
    {/if}
  </svg>
{/snippet}

{#if mode === "b"}
  <!-- The desktop around the window, in the visitor's system's layout (none at phone width: the window fills the frame). -->
  {#if os === "windows"}
    <div class="taskbar" aria-hidden="true">
      <div class="tb-apps">
        <span class="tb-start">{@render icon("start")}</span>{@render icon("search")}{@render icon("tasks")}
        <span class="tb-folder">{@render icon("folder")}</span><span class="tb-web">{@render icon("globe")}</span>
        <span class="tb-on"><Logo size={18} /></span>
      </div>
      <div class="tb-tray">
        {@render icon("up")}<span class="tray" class:fixing={!!operating}></span>{@render icon("wifi")}{@render icon("sound")}{@render icon("battery")}
        <span class="tb-clock"><span>9:41</span><span>{date}</span></span>
      </div>
    </div>
    <div class="wctl" aria-hidden="true">{@render icon("min")}{@render icon("max")}{@render icon("close")}</div>
  {:else if os === "macos"}
    <div class="menubar" aria-hidden="true">
      <b>Autoheal</b><span class="mb-right"><span class="tray" class:fixing={!!operating}></span>{@render icon("wifi")}{@render icon("battery")}<span>{longDate} 9:41</span></span>
    </div>
  {:else}
    <div class="gnome" aria-hidden="true">
      <span class="ws"><i></i><i></i></span><span>{longDate} 9:41</span>
      <span class="g-right"><span class="tray" class:fixing={!!operating}></span>{@render icon("wifi")}{@render icon("sound")}{@render icon("battery")}</span>
    </div>
    <div class="gclose" aria-hidden="true">{@render icon("close")}</div>
  {/if}
  {#if operating}
    <!-- A simplified drawing of the system's Settings window, never the system's own artwork. Only an illustration on
         Windows and Linux, where the real app changes the setting directly (the chat's lines say so). -->
    {@const sel = operating === "bluetooth" ? sys.bt : sys.privacy}
    <div class="sw {os}" aria-hidden="true">
      <div class="sw-title">
        {#if os === "macos"}<span class="lights"></span>{/if}<span>{sys.title}</span>
        {#if os === "windows"}<span class="sw-ctl">{@render icon("min")}{@render icon("max")}{@render icon("close")}</span>{:else if os === "linux"}<span class="sw-ctl round">{@render icon("close")}</span>{/if}
      </div>
      <div class="sw-body">
        <div class="sw-side">
          {#if os === "windows"}<div class="sw-user"><i></i><span><b></b><b></b></span></div>{/if}
          <div class="sw-find">{@render icon("search")}<span>{sys.find}</span></div>
          {#each sys.nav as item, i}<div class="sw-nav" class:sel={i === sel}>{item}</div>{/each}
        </div>
        <div class="sw-main">
          {#if operating === "bluetooth"}
            <h3>{sys.nav[sys.bt]}</h3>
            <div class="sw-row"><span><b>Bluetooth</b></span>{#if os === "windows"}<em>{flipped ? win.on : win.off}</em>{/if}<span class="sw-switch sw-target" class:on={flipped}></span></div>
            <div class="sw-row"><i></i></div>
            <div class="sw-row"><i></i></div>
          {:else}
            <h3>{#if os === "windows"}<small>{sys.nav[sys.privacy]} ›</small>{" "}{/if}{sys.mic}</h3>
            <div class="sw-row"><span>{sys.micAccess}</span>{#if os === "windows"}<em>{win.on}</em>{/if}<span class="sw-switch on"></span></div>
            {#if os === "windows"}
              <div class="sw-row"><span>{win.desktop}<small>Signal</small></span><em>{flipped ? win.on : win.off}</em><span class="sw-switch sw-target" class:on={flipped}></span></div>
            {:else}
              <div class="sw-row"><span>Signal</span><span class="sw-switch sw-target" class:on={flipped}></span></div>
              <div class="sw-row"><i></i><span class="sw-switch on"></span></div>
            {/if}
          {/if}
        </div>
      </div>
    </div>
    <div class="takeover" role="status">
      <Logo size={20} /><span><b>{ui.banner}</b><small>{os === "macos" ? ui.hintMac : ui.hint}</small></span>
    </div>
  {/if}
{/if}

<div class="cursor" class:shown class:press style:translate="{x}px {y}px" aria-hidden="true">
  <svg viewBox="0 0 24 24"><path d="M5 3l14 8.5-6.2 1.3L9.6 19z" /></svg>
</div>

<style>
  .cursor {
    position: fixed; left: -4px; top: -2px; width: 26px; height: 26px; pointer-events: none; z-index: 10;
    opacity: 0; transition: translate 0.9s cubic-bezier(0.4, 0, 0.2, 1), opacity 0.3s;
  }
  .cursor.shown { opacity: 1; }
  .cursor svg { width: 100%; height: 100%; fill: #fff; stroke: #111; stroke-width: 1.4; stroke-linejoin: round; filter: drop-shadow(0 2px 3px rgba(0, 0, 0, 0.35)); }
  /* The click: a ring that grows and fades from the tip. */
  .cursor::before {
    content: ""; position: absolute; left: -10px; top: -10px; width: 28px; height: 28px; border-radius: 50%;
    background: var(--acc); opacity: 0; transform: scale(0.3);
  }
  .cursor.press::before { animation: ring 0.45s ease-out; }
  .cursor.press svg { transform: scale(0.88); transform-origin: 20% 10%; }
  @keyframes ring {
    from { opacity: 0.45; transform: scale(0.3); }
    to { opacity: 0; transform: scale(1.3); }
  }

  /* --- Variants: playback bar (where "New chat" was) and the phone tabs */
  :global(html[data-variant] .head .new) { display: none; }
  .demo-bar { position: fixed; z-index: 5; top: 22px; right: 22px; display: flex; gap: 8px; }
  .demo-bar .chip { min-height: 36px; padding: 0 14px; }
  /* Inside B's window: its inset plus its title bar. */
  :global(html[data-variant="b"]) .demo-bar { top: 94px; right: 54px; }
  :global(html[data-variant="b"][data-os="windows"]) .demo-bar { top: 72px; }
  :global(html[data-variant="b"][data-os="linux"]) .demo-bar { top: 100px; }
  .demo-tabs { display: none; }
  @media (max-width: 600px) {
    /* Room for the tabs on top and the playback bar over the reply box. */
    :global(html[data-os] .app.demo) { --top: 52px; }
    :global(html[data-variant] .app.demo) { --below-capsule: calc(2 * 44px + 10px + 18px + 46px); }
    .demo-tabs {
      position: fixed; z-index: 5; top: 8px; left: 12px; right: 12px; height: 38px; display: flex; padding: 3px; gap: 3px;
      border-radius: 999px; background: var(--glass); border: 1px solid var(--hair); box-shadow: var(--lift);
    }
    .demo-tabs button {
      flex: 1; min-width: 0; border: 0; border-radius: 999px; background: none; color: var(--w-sub); font-size: 14px; font-weight: 600;
      white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
    }
    .demo-tabs button.on { background: var(--surface); color: var(--w-fg); box-shadow: var(--lift); }
    /* Under the heading, out of its way. */
    .demo-bar, :global(html[data-variant="b"]) .demo-bar, :global(html[data-variant="b"][data-os]) .demo-bar { top: auto; bottom: calc(18px + 58px + 10px); right: 16px; }
  }

  /* --- Variant B: the desktop (wider than a phone; there the window fills the frame) */
  .taskbar, .wctl, .menubar, .gnome, .gclose { display: none; }
  .ico { width: 18px; height: 18px; flex: none; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .ico :global(.fill) { fill: currentColor; stroke: none; }
  /* The tray dot (the site's: blue, a pulsing ring while fixing). */
  .tray { position: relative; width: 10px; height: 10px; border-radius: 50%; background: #4f8cff; flex: none; }
  .tray.fixing::after { content: ""; position: absolute; inset: -4px; border-radius: 50%; border: 2px solid #4f8cff; animation: pulse 1.2s ease-out infinite; }
  @keyframes pulse { from { opacity: 1; transform: scale(0.6); } to { opacity: 0; transform: scale(1.4); } }
  @media (min-width: 601px) {
    :global(html[data-variant="b"] body) { background: radial-gradient(120% 100% at 15% 0%, #d7e6ff 0%, #9db9ef 48%, #6c84c8 100%); }
    :global(html[data-variant="b"][data-theme="dark"] body) { background: radial-gradient(120% 100% at 15% 0%, #33497a 0%, #1c2748 50%, #0d1226 100%); }
    :global(html[data-variant="b"][data-os="windows"] body) { background: radial-gradient(70% 90% at 55% 75%, #cfe3ff 0%, #6fa3ee 40%, #2b5fb8 75%, #173a7a 100%); }
    :global(html[data-variant="b"][data-os="windows"][data-theme="dark"] body) { background: radial-gradient(70% 90% at 55% 75%, #3a5a92 0%, #1d3561 45%, #0c1a36 100%); }
    :global(html[data-variant="b"][data-os="linux"] body) { background: linear-gradient(160deg, #5b4a78 0%, #3a3050 50%, #241f31 100%); }
    :global(html[data-variant="b"] .app) {
      position: fixed; inset: 44px 32px 24px; height: auto; min-width: 0; --top: 34px; overflow: hidden;
      background: var(--w-solid); border-radius: 12px; box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.14), 0 24px 60px rgba(0, 0, 0, 0.35);
    }
    :global(html[data-variant="b"] .chrome) { display: flex; padding-left: 14px; }
    /* macOS: traffic lights. */
    :global(html[data-variant="b"][data-os="macos"] .chrome) { padding-left: 78px; }
    :global(html[data-variant="b"][data-os="macos"] .app::before), .lights {
      content: ""; position: absolute; left: 16px; top: 11px; width: 12px; height: 12px; border-radius: 50%;
      background: #ff5f57; box-shadow: 20px 0 #febc2e, 40px 0 #28c840;
    }
    /* Windows 11: square-ish corners, a 32px title bar, its buttons on the right (.wctl), a taskbar under it. */
    :global(html[data-variant="b"][data-os="windows"] .app) { inset: 24px 32px 64px; border-radius: 8px; --top: 32px; }
    :global(html[data-variant="b"][data-os="windows"] .chrome) { font-size: 12px; padding-left: 12px; }
    .wctl { position: fixed; z-index: 4; top: 25px; right: 33px; display: flex; color: var(--w-fg); }
    .wctl .ico, .sw-ctl .ico { width: 46px; height: 31px; padding: 9px 15px; stroke-width: 1.1; }
    /* GNOME: a taller header bar, the title in the middle, a round close button. */
    :global(html[data-variant="b"][data-os="linux"] .app) { --top: 42px; border-radius: 12px 12px 8px 8px; }
    :global(html[data-variant="b"][data-os="linux"] .chrome) { justify-content: center; padding: 0; font-weight: 700; }
    .gclose { position: fixed; z-index: 4; top: 53px; right: 42px; width: 24px; height: 24px; border-radius: 50%; background: var(--hair); color: var(--w-fg); place-items: center; }
    .gclose .ico { width: 14px; height: 14px; stroke-width: 2; }
    .taskbar, .wctl, .menubar, .gnome { display: flex; }
    .gclose { display: grid; }
    .taskbar {
      position: fixed; left: 0; right: 0; bottom: 0; height: 48px; align-items: center; justify-content: center; color: #1b1e24;
      background: rgba(238, 242, 248, 0.86); border-top: 1px solid rgba(0, 0, 0, 0.08); -webkit-backdrop-filter: blur(24px); backdrop-filter: blur(24px);
    }
    :global([data-theme="dark"]) .taskbar { background: rgba(30, 32, 38, 0.88); color: #f3f4f6; border-top-color: rgba(255, 255, 255, 0.08); }
    .tb-apps { display: flex; align-items: center; gap: 6px; }
    .tb-apps > :global(svg), .tb-apps > span { width: 40px; height: 40px; padding: 10px; border-radius: 6px; display: grid; place-items: center; }
    .tb-apps > span > :global(svg) { width: 20px; height: 20px; }
    .tb-start { color: #2f7de1; }
    .tb-start .ico { stroke: none; fill: currentColor; }
    .tb-start .ico :global(rect) { fill: currentColor; }
    .tb-folder { color: #e8b13a; }
    .tb-web { color: #2f9ad6; }
    .tb-on { position: relative; background: rgba(127, 127, 127, 0.14); }
    .tb-on::after { content: ""; position: absolute; bottom: 2px; left: 15px; width: 10px; height: 3px; border-radius: 2px; background: #2f7de1; }
    .tb-tray { position: absolute; right: 10px; top: 0; bottom: 0; display: flex; align-items: center; gap: 10px; font-size: 12px; }
    .tb-tray .ico { width: 16px; height: 16px; }
    .tb-clock { display: grid; justify-items: end; line-height: 1.35; margin-left: 4px; }
    .menubar {
      position: fixed; left: 0; right: 0; top: 0; height: 28px; align-items: center; gap: 12px; padding: 0 16px; font-size: 13px;
      color: #10131a; background: rgba(255, 255, 255, 0.42); -webkit-backdrop-filter: blur(20px); backdrop-filter: blur(20px);
    }
    :global([data-theme="dark"]) .menubar { color: #fff; background: rgba(20, 24, 40, 0.42); }
    .mb-right, .g-right { margin-left: auto; display: flex; align-items: center; gap: 14px; }
    .mb-right .ico, .g-right .ico { width: 16px; height: 16px; }
    .gnome {
      position: fixed; left: 0; right: 0; top: 0; height: 28px; align-items: center; justify-content: center; padding: 0 12px;
      font-size: 13px; font-weight: 700; color: #fff; background: #000;
    }
    .ws { position: absolute; left: 12px; display: flex; gap: 5px; padding: 6px 8px; border-radius: 999px; background: rgba(255, 255, 255, 0.14); }
    .ws i { width: 6px; height: 6px; border-radius: 3px; background: rgba(255, 255, 255, 0.55); }
    .ws i:first-child { width: 20px; background: #fff; }
    .g-right { position: absolute; right: 12px; }
  }

  /* The drawn Settings window. */
  .sw {
    position: fixed; z-index: 6; left: 30%; top: 16%; width: 60%; height: 62%; display: grid; grid-template-rows: 36px 1fr;
    border-radius: 10px; overflow: hidden; background: var(--surface); color: var(--w-fg); font-size: 13.5px;
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.16), 0 30px 70px rgba(0, 0, 0, 0.4); animation: open 0.25s ease-out;
  }
  :global([data-theme="dark"]) .sw { background: #2b2d33; }
  @keyframes open { from { opacity: 0; transform: translateY(12px) scale(0.98); } }
  .sw-title { position: relative; display: flex; align-items: center; padding: 0 14px; font-size: 12.5px; font-weight: 600; }
  .sw.macos .sw-title { justify-content: center; }
  .sw .lights { top: 12px; left: 14px; }
  .sw-ctl { margin-left: auto; margin-right: -14px; display: flex; }
  .sw-ctl.round .ico { width: 22px; height: 22px; padding: 5px; margin-right: 22px; border-radius: 50%; background: var(--hair); stroke-width: 2; }
  .sw.linux .sw-title { justify-content: center; font-weight: 700; }
  .sw.linux .sw-ctl { position: absolute; right: 14px; }
  .sw-body { display: grid; grid-template-columns: 36% 1fr; min-height: 0; }
  .sw-side { display: grid; align-content: start; gap: 2px; padding: 6px 10px 12px; min-width: 0; }
  .sw.macos .sw-side { background: rgba(127, 127, 127, 0.08); border-right: 1px solid var(--hair); }
  .sw-user { display: flex; gap: 10px; align-items: center; padding: 6px 4px 10px; }
  .sw-user i { width: 36px; height: 36px; border-radius: 50%; background: var(--acc-soft); }
  .sw-user span { display: grid; gap: 6px; flex: 1; }
  .sw-user b { height: 8px; width: 70%; border-radius: 4px; background: var(--hair); }
  .sw-user b + b { width: 50%; }
  .sw-find { display: flex; align-items: center; gap: 8px; height: 30px; padding: 0 10px; margin-bottom: 6px; border-radius: 6px; color: var(--w-sub); background: var(--cardm); border: 1px solid var(--hair); font-size: 12.5px; overflow: hidden; white-space: nowrap; }
  .sw-find .ico { width: 14px; height: 14px; }
  .sw.windows .sw-find { border-bottom: 1px solid var(--w-sub); }
  .sw-nav { position: relative; padding: 6px 10px; border-radius: 6px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sw-nav.sel { background: rgba(127, 127, 127, 0.14); font-weight: 600; }
  .sw.windows .sw-nav.sel::before { content: ""; position: absolute; left: 0; top: 30%; bottom: 30%; width: 3px; border-radius: 2px; background: var(--acc); }
  .sw.macos .sw-nav.sel { background: var(--acc-fill); color: var(--on-acc); }
  .sw-main { display: grid; align-content: start; gap: 6px; padding: 10px 18px 16px; min-width: 0; }
  .sw-main h3 { font-size: 22px; font-weight: 600; margin: 4px 0 10px; }
  .sw.macos .sw-main h3, .sw.linux .sw-main h3 { font-size: 17px; }
  .sw-main h3 small { font-size: 22px; color: var(--w-sub); font-weight: 600; }
  .sw-row { display: flex; align-items: center; gap: 12px; min-height: 52px; padding: 10px 14px; border-radius: 6px; background: var(--cardm); border: 1px solid var(--hair); }
  .sw.macos .sw-row, .sw.linux .sw-row { min-height: 44px; border-radius: 10px; }
  .sw-row > span:not(.sw-switch) { flex: 1; display: grid; min-width: 0; }
  .sw-row small { color: var(--w-sub); font-size: 12.5px; }
  .sw-row em { font-style: normal; color: var(--w-sub); }
  .sw-row i { display: block; height: 10px; width: 45%; margin-right: auto; border-radius: 5px; background: var(--hair); }
  /* Switches: Windows 11's outlined pill, the Mac's and GNOME's filled one. */
  .sw-switch { flex: none; position: relative; width: 40px; height: 20px; border-radius: 10px; border: 1px solid var(--w-sub); transition: background-color 0.2s; }
  .sw-switch::after { content: ""; position: absolute; top: 4px; left: 4px; width: 10px; height: 10px; border-radius: 50%; background: var(--w-sub); transition: transform 0.2s, width 0.2s; }
  .sw-switch.on { background: var(--acc-fill); border-color: transparent; }
  .sw-switch.on::after { transform: translateX(20px); background: var(--on-acc); }
  .sw.macos .sw-switch, .sw.linux .sw-switch { width: 38px; height: 22px; border: 0; background: rgba(127, 127, 127, 0.3); }
  .sw.macos .sw-switch::after, .sw.linux .sw-switch::after { top: 2px; left: 2px; width: 18px; height: 18px; background: #fff; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.3); }
  .sw.macos .sw-switch.on, .sw.linux .sw-switch.on { background: var(--acc-fill); }
  .sw.macos .sw-switch.on::after, .sw.linux .sw-switch.on::after { transform: translateX(16px); }
  .takeover {
    position: fixed; z-index: 7; left: 50%; top: 36px; translate: -50% 0; display: flex; align-items: center; gap: 10px;
    width: max-content; max-width: calc(100vw - 24px); padding: 8px 16px 8px 10px; border-radius: 14px; color: #fff; background: rgba(18, 22, 32, 0.92);
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.35); animation: open 0.25s ease-out;
  }
  :global(html[data-os="windows"]) .takeover { top: 12px; }
  .takeover span { display: grid; }
  .takeover b { font-size: 14px; font-weight: 600; }
  .takeover small { font-size: 12.5px; opacity: 0.8; }
  /* Phones: no desktop, the window fills the frame (like A); Settings comes up as a bottom sheet under the chat's answer. */
  @media (max-width: 600px) {
    .sw { left: 0; right: 0; bottom: 0; top: auto; width: auto; height: auto; max-height: 50%; grid-template-rows: auto auto; border-radius: 16px 16px 0 0; animation: rise 0.3s ease-out; }
    .sw-title { padding-top: 14px; padding-bottom: 6px; justify-content: center; }
    .sw-title::before { content: ""; position: absolute; top: 5px; left: calc(50% - 18px); width: 36px; height: 4px; border-radius: 2px; background: var(--hair); }
    .sw-ctl, .sw .lights { display: none; }
    .sw-body { grid-template-columns: 1fr; }
    .sw-side { display: none; }
    .sw-main h3, .sw-main h3 small { font-size: 17px; }
    .takeover { top: 8px; }
  }
  @keyframes rise { from { transform: translateY(100%); } }
  @media (prefers-reduced-motion: reduce) {
    .sw, .takeover { animation: none; }
    .tray.fixing::after { animation: none; }
  }
</style>
