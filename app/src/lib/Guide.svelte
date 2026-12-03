<script lang="ts">
  // A permission guide's popup (A11yGuide.svelte: Accessibility; Recover.svelte: Full Disk Access): the steps on the
  // left, a drawing that plays them on the right (a11yscene.ts, fdascene.ts), the matching step highlighted. While open
  // it owns the keyboard (capture phase, so the page's keys get nothing): Esc is `onescape`, Tab stays inside.
  import { tick, type Snippet } from "svelte";
  import { attrs, H, W, type Frame } from "./a11yscene";
  import { stepRows } from "./run.svelte";
  import { t } from "./strings.svelte";
  import Rows from "./Rows.svelte";

  /** `focus`: the primary button takes focus on open and again whenever this changes. */
  let { id, title, why, steps, pic, status = "", focus, onescape, actions }: {
    id: string;
    title: string;
    why: string;
    steps: string[];
    pic: { svg: string; frames: Frame[] };
    status?: string;
    focus?: unknown;
    onescape: () => void;
    actions: Snippet;
  } = $props();
  let dialog = $state<HTMLElement>();

  const back = document.activeElement as HTMLElement | null;
  $effect(() => () => back?.focus());
  $effect(() => {
    void focus;
    tick().then(() => dialog?.querySelector<HTMLElement>(".primary")?.focus());
  });

  // The drawing: the pointer heads to frame k, and once there the drawing shows it (its click). A `drag` frame's move
  // carries the file along. Reduced motion: no pointer, one still per step (its last frame), changed with the highlight.
  const reduce = typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const frames = $derived(reduce ? pic.frames.filter((f, i, a) => a[i + 1]?.step !== f.step) : pic.frames);
  let k = $state(0);
  let shown = $state(0);
  let clicks = $state(0);
  $effect(() => {
    const fs = frames;
    let i = 0;
    let move: ReturnType<typeof setTimeout>;
    let land: ReturnType<typeof setTimeout>;
    const go = () => {
      const at = i;
      k = at;
      land = setTimeout(() => {
        shown = at;
        if (fs[at].click) clicks++;
      }, reduce ? 0 : 800);
      i = (i + 1) % fs.length;
      move = setTimeout(go, reduce ? 4000 : i === 0 ? 3200 : 1700);
    };
    go();
    return () => (clearTimeout(move), clearTimeout(land));
  });
  const at = $derived(frames[k] ?? frames[0]);
  const now = $derived(frames[shown] ?? frames[0]);

  function onkeydown(e: KeyboardEvent) {
    if (!dialog) return;
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onescape();
    } else if (e.key === "Tab" || !dialog.contains(document.activeElement)) {
      const f = [...dialog.querySelectorAll<HTMLElement>("button:not(:disabled)")];
      const i = f.indexOf(document.activeElement as HTMLElement);
      if (e.key !== "Tab" && i >= 0) return;
      e.preventDefault();
      f[i < 0 ? 0 : (i + (e.shiftKey ? -1 : 1) + f.length) % f.length]?.focus();
    }
  }
</script>

<svelte:window onkeydowncapture={onkeydown} />

<div class="scrim">
  <div class="box" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="{id}-title" aria-describedby="{id}-why">
    <div class="text">
      <h2 id="{id}-title">{title}</h2>
      <p id="{id}-why">{why}</p>
      <Rows rows={stepRows(steps)} label={t.userStepsTitle(steps.length)} current={at.step} />
      <p class="status" role="status">{status}</p>
    </div>
    <div class="pic" aria-hidden="true">
      <div class="stage">
        <div class="scene" {...attrs(now)}>{@html pic.svg}</div>
        {#if !reduce}
          {#key clicks}{#if clicks}<span class="ripple" style:left="{(now.x / W) * 100}%" style:top="{(now.y / H) * 100}%"></span>{/if}{/key}
          <span class="hand" style:left="{(at.x / W) * 100}%" style:top="{(at.y / H) * 100}%">
            {#if at.drag && shown !== k}<span class="ghost"></span>{/if}
            <svg class="ptr" viewBox="0 0 24 24"><path d="M5 3l14 8-6 1.5L10 19z" /></svg>
          </span>
        {/if}
      </div>
    </div>
    <div class="actions">{@render actions()}</div>
  </div>
</div>

<style>
  .scrim {
    position: fixed; inset: 0; z-index: 11; display: grid; place-items: center; padding: 24px;
    background: rgba(0, 0, 0, 0.42);
  }
  .box {
    width: min(880px, 100%); max-height: 100%; overflow: auto; padding: 22px 24px 20px;
    display: grid; grid-template-columns: minmax(0, 1fr) minmax(260px, 400px); gap: 14px 20px; align-items: start;
    background: var(--surface); color: var(--w-fg); border: 1px solid var(--card-stroke);
    border-radius: calc(var(--r) + 4px); box-shadow: 0 24px 64px rgba(0, 0, 0, 0.35);
  }
  .text { display: grid; gap: 12px; }
  h2 { font-size: 21px; font-weight: 600; line-height: 1.25; }
  p { margin: 0; }
  .status { min-height: 1.5em; color: var(--w-sub); }
  .status:empty { display: none; }
  .pic { padding: 12px; border-radius: var(--r); background: var(--acc-soft); margin-top: 38px; }
  .stage { position: relative; }
  .scene :global(svg) { display: block; width: 100%; height: auto; }
  .actions { grid-column: 1 / -1; display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .actions :global(.grow) { flex: 1; }
  .actions :global(.quiet) { background: none; border-color: transparent; box-shadow: none; color: var(--w-sub); }
  @media (max-width: 620px) {
    .box { grid-template-columns: 1fr; }
    .pic { margin-top: 0; }
  }

  /* The drawing: our own shapes, coloured from the app's tokens; a frame shows through the wrapper's data-*. */
  .scene :global(.win) { fill: var(--surface); stroke: var(--hair); }
  .scene :global(:is(.side, .tbar, .card, .seg, .field)) { fill: var(--key-bg); }
  .scene :global(:is(.card, .seg, .field, .segsel, .pm, .sheet)) { stroke: var(--hair); stroke-width: 0.8; }
  .scene :global(.search) { fill: var(--hair); }
  .scene :global(:is(.bar, .dot, .app, .track)) { fill: var(--w-sub); opacity: 0.3; }
  .scene :global(:is(.dot.acc, .app.acc, .app.me)) { fill: var(--acc); opacity: 1; }
  .scene :global(.lbl) { fill: var(--w-fg); font: 500 7.5px var(--f-text); }
  .scene :global(.lbl.sm) { font-size: 6.5px; }
  .scene :global(.lbl.on) { fill: #fff; }
  .scene :global(.ttl) { fill: var(--w-fg); font: 700 8.5px var(--f-display); }
  .scene :global(:is(.chev, .pmg, .lk-c, .lk-o)) { fill: none; stroke: var(--w-sub); stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; }
  .scene :global(.lk) { fill: var(--w-sub); }
  .scene :global(.hair) { stroke: var(--hair); }
  .scene :global(:is(.mark, .tick)) { fill: none; stroke: #fff; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .scene :global(.tl.r) { fill: #ff5f57; }
  .scene :global(.tl.y) { fill: #febc2e; }
  .scene :global(.tl.g) { fill: #28c840; }
  .scene :global(:is(.segsel, .pm, .sheet)) { fill: var(--surface); }
  .scene :global(:is(.sheet, .fw)) { filter: drop-shadow(0 4px 8px rgba(0, 0, 0, 0.25)); }
  .scene :global(:is(.sel, .hl)) { fill: var(--acc-soft); }
  .scene :global(.knob) { fill: #fff; }
  .scene :global(.box) { fill: var(--surface); stroke: var(--w-sub); stroke-width: 0.8; }
  .scene :global(.fp) { fill: none; stroke: var(--acc); stroke-width: 1.6; stroke-linecap: round; }
  .scene :global(.pw) { fill: var(--w-fg); }
  .scene :global(.done circle) { fill: var(--ok); }
  .scene :global(.done path) { fill: none; stroke: #fff; stroke-width: 2.6; stroke-linecap: round; stroke-linejoin: round; }
  /* Finder: a document icon for other files, Terminal's black "exec" square for autoheal, selected. */
  .scene :global(.doc) { fill: var(--surface); stroke: var(--w-sub); stroke-width: 0.8; stroke-linejoin: round; }
  .scene :global(.exec) { fill: #1d1f24; stroke: #4a4d55; stroke-width: 0.6; }
  .scene :global(.exg) { stroke: #3ddc84; stroke-width: 1.4; stroke-linecap: round; }
  .scene :global(.fsel) { fill: var(--acc); }
  .scene :global(.arrow path) { fill: none; stroke: var(--acc); stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; }
  .scene :global(.arrow path:first-child) { stroke-dasharray: 3 3; }

  .scene :global(:is(.pane, .list, .sel, .hl, .segsel, .auth, .done, .tick, .lk-o, .finder, .arrow, .added)) { opacity: 0; }
  .scene[data-pane="home"] :global(:is(.pane-home, .s-home)),
  .scene[data-pane="privacy"] :global(:is(.pane-privacy, .list, .s-priv, .sel:not(.acc-sel))),
  .scene[data-pane="access"] :global(:is(.pane-access, .list, .s-priv, .sel)),
  .scene[data-row] :global(.hl),
  .scene[data-auth] :global(.auth),
  .scene[data-done] :global(.done),
  .scene[data-on] :global(.tick),
  .scene[data-unlocked] :global(.lk-o),
  .scene[data-finder] :global(.finder),
  .scene[data-arrow] :global(.arrow),
  .scene[data-added] :global(.added) { opacity: 1; }
  .scene[data-unlocked] :global(.lk-c),
  .scene[data-added] :global(.short) { opacity: 0; }
  .scene[data-on] :global(.mine .track) { fill: var(--acc); opacity: 1; }
  .scene[data-on] :global(.mine .knob) { transform: translateX(8px); }
  .scene[data-on] :global(.check .box) { fill: var(--acc); stroke: var(--acc); }

  .hand {
    position: absolute; width: 0; height: 0; pointer-events: none;
    transition: left 0.8s ease-in-out, top 0.8s ease-in-out;
  }
  .ptr {
    position: absolute; width: 22px; height: 22px; margin: -3px 0 0 -5px;
    fill: #fff; stroke: #15171c; stroke-width: 1.6; stroke-linejoin: round; filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.35));
  }
  /* The file being dragged: autoheal's icon, see-through, under the pointer. */
  .ghost {
    position: absolute; width: 17px; height: 17px; margin: -9px 0 0 -9px; border-radius: 3px; opacity: 0.75;
    background: linear-gradient(#3ddc84, #3ddc84) 4px 6px / 6px 1.5px no-repeat, linear-gradient(#3ddc84, #3ddc84) 4px 9px / 4px 1.5px no-repeat, #1d1f24;
    box-shadow: 0 2px 6px rgba(0, 0, 0, 0.35);
  }
  .ripple {
    position: absolute; width: 26px; height: 26px; margin: -13px 0 0 -13px; border-radius: 50%;
    border: 2px solid var(--acc); opacity: 0; animation: ripple 0.6s ease-out;
  }
  @keyframes ripple { from { opacity: 0.9; transform: scale(0.3); } to { opacity: 0; transform: scale(1.2); } }
  @media (prefers-reduced-motion: no-preference) {
    .scrim { animation: fade 0.18s ease-out; }
    .scene :global(:is(.pane, .list, .sel, .hl, .segsel, .auth, .done, .tick, .lk-o, .lk-c, .track, .finder, .arrow, .added, .short)) { transition: opacity 0.25s, fill 0.25s; }
    .scene :global(.knob) { transition: transform 0.25s; }
  }
  @keyframes fade { from { opacity: 0; } }
  @media (forced-colors: active) { .box { border: 2px solid CanvasText; } }
</style>
