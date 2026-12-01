<script module lang="ts">
  // The website's demo (VITE_AUTOHEAL_DEMO=1 builds only): the real app on the mock engine with scripted fixes for the OS
  // in ?os= and the language in ?lang=: all six rows, a problem Autoheal noticed by itself, and on Windows Recover a deleted
  // file (made-up files). The visitor clicks the rows; left alone, a drawn pointer plays the fixes itself
  // (paused while pointed at, stopped by any click or key, back after 20 s idle). Never touches storage, Tauri or the
  // network. With reduced motion it opens on one finished fix and does not play.
  import { noticed, raise, scripted, settings } from "./mock";
  import { lang, languages, t, type Lang } from "./strings.svelte";
  import { demoContent, demoMore, type DemoFix } from "./demo-content";

  let fixes: DemoFix[] = [];
  /** Called by the page before its first render (only in the demo build, so none of this reaches the app). */
  export function setup() {
    const want = new URLSearchParams(location.search).get("lang");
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
  }
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import type { Category, Flag } from "./api";

  // `busy`: a run is going; `done`: back to the list from a result or Recover.
  let { flag, start, busy, done }: { flag: (f: Flag) => void; start: (c: Category) => unknown; busy: () => boolean; done: () => void } = $props();

  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  let hovering = false;
  /** The visitor drives from their first click, tap or key until 20 s without one; meanwhile the demo stays out. */
  let touched = -Infinity;
  const visitor = () => performance.now() - touched < 20_000;
  const paused = () => hovering || document.hidden;

  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
  /** `ms` of unpaused time; false as soon as the visitor takes over. */
  async function wait(ms: number) {
    while (ms > 0) {
      await sleep(100);
      if (visitor()) return false;
      if (!paused()) ms -= 100;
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

  /** Moves the pointer onto `sel` and clicks it; false when it isn't on screen or the visitor took over. */
  async function click(sel: string, dx = 0.35) {
    const el = document.querySelector(sel);
    if (!el) return false;
    const r = el.getBoundingClientRect();
    [x, y, shown] = [r.left + Math.min(r.width * dx, 160), r.top + r.height / 2, true];
    if (!(await wait(1000))) return false;
    press = true;
    const ok = await wait(450);
    press = false;
    return ok;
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
      if (visitor()) return;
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

  onMount(() => {
    settings.stepMs = 750;
    const on = (t: EventTarget, e: string, fn: () => void, capture = false) => t.addEventListener(e, fn, capture);
    const touch = () => {
      touched = performance.now();
      shown = press = false;
    };
    on(window, "pointerdown", touch, true);
    on(window, "keydown", touch, true);
    on(window, "focus", touch); // the frame itself (Tab from the page); the app's own focus moves don't reach here
    if (still) {
      // Reduced motion: one finished fix, no loop; the rows still work.
      settings.stepMs = 0;
      Promise.resolve(start(fixes[0].category)).then(() => (settings.stepMs = 750));
      return;
    }
    const root = document.documentElement;
    on(root, "pointerenter", () => (hovering = true));
    on(root, "pointerleave", () => (hovering = false));
    [x, y] = [innerWidth * 0.75, innerHeight + 40];
    let alive = true;
    (async () => {
      await wait(1500);
      for (let i = 0; alive; ) {
        if (visitor()) {
          await sleep(500);
          continue;
        }
        await home();
        await play(fixes[i++ % fixes.length]);
        await sleep(200); // never a tight loop when a row wasn't there to click
      }
    })();
    return () => (alive = false);
  });
</script>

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
</style>
