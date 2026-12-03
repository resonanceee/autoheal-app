// The permission guides' illustrations (Guide.svelte): our own simplified drawing of System Settings (macOS 13+) or
// System Preferences (10.15 to 12), never Apple's artwork. `scene` (Accessibility; fdascene.ts: Full Disk Access)
// returns a static SVG (labels in the user's language) plus the frames the guide plays: where the pointer goes, what
// that click shows, which step it belongs to. The guide shows a frame through data attributes on the SVG's wrapper
// (`attrs`), so the SVG itself never changes.

/** macOS's own words for what the drawing shows, as the user's language has them. */
export interface MacLabels { settings: string; privacySecurity: string; accessibility: string; fullDiskAccess: string; prefs: string; securityPrivacy: string; privacyTab: string }

/** `step`: the guide's step (0-based) this frame shows. `x`, `y`: the pointer (viewBox units) and the click there,
 *  which leads to `pane` (`access`: the permission's own list) and the rest. `drag`: the pointer carries a file there. */
export interface Frame {
  step: number;
  x: number;
  y: number;
  pane: "home" | "privacy" | "access";
  click?: boolean;
  drag?: boolean;
  finder?: boolean;
  arrow?: boolean;
  added?: boolean;
  row?: boolean;
  on?: boolean;
  auth?: boolean;
  unlocked?: boolean;
  done?: boolean;
}

export const W = 320;
export const H = 200;
const REST = { x: 250, y: 172 };

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** One or two lines (split at the space nearest the middle) when longer than `max` characters. */
export function wrap(s: string, max: number): string[] {
  if (s.length <= max || !s.includes(" ")) return [s];
  const mid = s.length / 2;
  let best = -1;
  for (let i = s.indexOf(" "); i >= 0; i = s.indexOf(" ", i + 1)) if (best < 0 || Math.abs(i - mid) < Math.abs(best - mid)) best = i;
  return [s.slice(0, best), s.slice(best + 1)];
}

/** Text at (x, y), two lines centred on y when wrapped; one word longer than `max` is squeezed to about that width
 *  ("Festplattenvollzugriff"). */
export function text(s: string, x: number, y: number, max: number, cls = "lbl", anchor = "start"): string {
  const lines = wrap(s, max);
  const a = anchor === "start" ? "" : ` text-anchor="${anchor}"`;
  const fit = s.length > max ? ` textLength="${max * 4.4}" lengthAdjust="spacingAndGlyphs"` : "";
  if (lines.length === 1) return `<text class="${cls}" x="${x}" y="${y}"${a}${fit}>${esc(s)}</text>`;
  return `<text class="${cls}" x="${x}" y="${y - 3.5}"${a}><tspan x="${x}">${esc(lines[0])}</tspan><tspan x="${x}" dy="8">${esc(lines[1])}</tspan></text>`;
}

export const bar = (x: number, y: number, w: number, h = 5) => `<rect class="bar" x="${x}" y="${y}" width="${w}" height="${h}" rx="${h / 2}"/>`;
export const lights = (x = 16, y = 15, r = 3.5, gap = 11) => [0, 1, 2].map((i) => `<circle class="tl ${"ryg"[i]}" cx="${x + i * gap}" cy="${y}" r="${r}"/>`).join("");
export const appIcon = (x: number, y: number, me = false) =>
  `<rect class="${me ? "app me" : "app"}" x="${x}" y="${y}" width="11" height="11" rx="3"/>` +
  (me ? `<path class="mark" d="M${x + 5.5} ${y + 3}v5M${x + 3} ${y + 5.5}h5"/>` : ""); // a plus, never a tick (the old list has real checkboxes)
export const toggle = (x: number, y: number, mine = false) =>
  `<g class="${mine ? "toggle mine" : "toggle"}"><rect class="track" x="${x}" y="${y}" width="18" height="10" rx="5"/><circle class="knob" cx="${x + 5}" cy="${y + 5}" r="3.8"/></g>`;
export const plusMinus = (x: number, y: number) =>
  `<rect class="pm" x="${x}" y="${y}" width="26" height="11" rx="2"/><path class="pmg" d="M${x + 4} ${y + 5.5}h5M${x + 6.5} ${y + 3}v5M${x + 17} ${y + 5.5}h5"/>`;
export const auth = (touch: boolean) =>
  `<g class="auth"><rect class="sheet" x="110" y="58" width="100" height="78" rx="8"/>` +
  (touch ? `<g class="fp"><circle cx="160" cy="84" r="11"/><path d="M155 88c0-6 10-6 10 0M157.5 91c0-4 5-4 5 0v2"/></g>` : `<circle class="app me" cx="160" cy="84" r="10"/>`) +
  `<rect class="field" x="125" y="104" width="70" height="12" rx="3"/>` +
  [0, 1, 2, 3, 4].map((i) => `<circle class="pw" cx="${133 + i * 8}" cy="110" r="1.8"/>`).join("") +
  `</g>`;
export const done = (x = 219, y = 150) => `<g class="done"><circle cx="${x}" cy="${y}" r="13"/><path d="M${x - 6.5} ${y + 0.5}l4.5 4.5 8-9"/></g>`;
/** System Settings' rounded list in the right-hand pane, rows 18 high from `y`. */
export const card = (y: number, rows: string[]) =>
  `<rect class="card" x="128" y="${y}" width="182" height="${rows.length * 18}" rx="6"/>` +
  rows.map((r, i) => (i ? `<path class="hair" d="M134 ${y + i * 18}h170"/>` : "") + r).join("");
const greyRow = (y: number, w: number) => `<circle class="dot" cx="140" cy="${y + 9}" r="4.5"/>` + bar(150, y + 6.5, w);
/** System Preferences' checkbox at row top `y` (ticked by data-on). */
export const checkRow = (y: number) => `<g class="check"><rect class="box" x="125" y="${y}" width="8" height="8" rx="2"/><path class="tick" d="M126.5 ${y + 4}l2 2 3-4"/></g>`;
export const pane = (name: Frame["pane"], body: string) => `<g class="pane pane-${name}">${body}</g>`;

/** System Settings (macOS 13+): sidebar > Privacy & Security, then the `target` row, then `access` (its pane's body,
 *  title included). `extra`: drawn on top, before the password sheet and `tick` (the done mark). */
export function settingsSvg(L: MacLabels, target: string, access: string, extra = "", tick = done()): string {
  const items = [0, 1, 2, 3, 4, 5, 6, 7].map((i) => {
    const y = 46 + 17 * i;
    if (i === 6) return `<rect class="sel" x="10" y="${y - 2}" width="102" height="16" rx="5"/><circle class="dot acc" cx="19" cy="${y + 6}" r="5"/>` + text(L.privacySecurity, 28, y + 8.5, 20);
    return `<circle class="dot" cx="19" cy="${y + 6}" r="5"/>` + bar(28, y + 3.5, 34 + ((i * 23) % 40));
  });
  return [
    `<rect class="win" x="2" y="2" width="316" height="196" rx="12"/>`,
    `<rect class="side" x="6" y="6" width="110" height="188" rx="9"/>`,
    lights(),
    `<rect class="search" x="12" y="26" width="98" height="12" rx="6"/>`,
    ...items,
    pane("home", text(L.settings, 136, 20, 40, "ttl") + card(32, [greyRow(32, 90), greyRow(50, 70), greyRow(68, 110)]) + card(92, [greyRow(92, 80), greyRow(110, 100)])),
    pane("privacy",
      text(L.privacySecurity, 136, 20, 40, "ttl") +
      card(32, [greyRow(32, 80), greyRow(50, 100), `<circle class="dot acc" cx="140" cy="77" r="4.5"/>` + text(target, 150, 79.5, 30) + `<path class="chev" d="M298 74l3 3-3 3"/>`, greyRow(86, 70)])),
    pane("access", `<path class="chev" d="M138 14l-3 3 3 3"/>` + text(target, 144, 20, 36, "ttl") + bar(134, 30, 140, 4) + access),
    extra,
    auth(true),
    tick,
  ].join("");
}

/** System Preferences (10.15 to 12): Security & Privacy > Privacy tab > the `target` row (`at`: 0 to 5 in the list),
 *  then `access` (its pane), the lock. `extra`: drawn on top, before the password sheet and `tick` (the done mark). */
export function prefsSvg(L: MacLabels, target: string, at: number, access: string, extra = "", tick = done()): string {
  const listRow = (i: number) => {
    const y = 56 + 18 * i;
    if (i === at) return `<rect class="sel acc-sel" x="16" y="${y}" width="92" height="17" rx="3"/><rect class="app acc" x="20" y="${y + 3.5}" width="10" height="10" rx="2.5"/>` + text(target, 34, y + 11, 15);
    return `<rect class="app" x="20" y="${y + 3.5}" width="10" height="10" rx="2.5"/>` + bar(34, y + 6, 30 + ((i * 17) % 34));
  };
  return [
    `<rect class="win" x="2" y="2" width="316" height="196" rx="10"/>`,
    `<path class="tbar" d="M2 26V12A10 10 0 0 1 12 2h296a10 10 0 0 1 10 10v14z"/>`,
    lights(),
    text(L.securityPrivacy, 160, 17.5, 40, "ttl", "middle"),
    `<rect class="seg" x="50" y="31" width="220" height="13" rx="4"/>`,
    `<rect class="segsel s-home" x="50" y="31" width="46" height="13" rx="4"/><rect class="segsel s-priv" x="188" y="31" width="82" height="13" rx="4"/>`,
    `<path class="hair" d="M96 33v9M142 33v9M188 33v9"/>`,
    bar(61, 35, 24, 4), bar(107, 35, 24, 4), bar(153, 35, 24, 4),
    text(L.privacyTab, 229, 40, 20, "lbl", "middle"),
    pane("home", `<circle class="dot" cx="40" cy="74" r="14"/>` + bar(66, 66, 150) + bar(66, 78, 110) + bar(30, 108, 240) + bar(30, 120, 200) + bar(30, 132, 220)),
    `<g class="list"><rect class="card" x="14" y="54" width="96" height="118" rx="3"/>${[0, 1, 2, 3, 4, 5].map(listRow).join("")}</g>`,
    pane("privacy", `<rect class="card" x="118" y="54" width="188" height="118" rx="3"/>` + bar(126, 70, 140) + bar(126, 80, 100)),
    pane("access", bar(118, 56, 150) + `<rect class="card" x="118" y="64" width="188" height="56" rx="3"/>` + access + plusMinus(118, 124)),
    `<g class="lock"><rect class="lk" x="15" y="181" width="12" height="9" rx="1.5"/><path class="lk-c" d="M17.5 181v-3a3.5 3.5 0 0 1 7 0v3"/><path class="lk-o" d="M17.5 181v-3a3.5 3.5 0 0 1 7 0"/></g>` + bar(34, 183, 90, 4),
    extra,
    auth(false),
    tick,
  ].join("");
}

const NEW: Frame[] = [
  { step: 0, ...REST, pane: "home" },
  { step: 0, x: 60, y: 154, pane: "privacy", click: true },
  { step: 0, x: 200, y: 77, pane: "access", click: true },
  { step: 1, x: 200, y: 70, pane: "access", row: true },
  { step: 2, x: 293, y: 67, pane: "access", row: true, on: true, click: true },
  { step: 3, x: 250, y: 120, pane: "access", row: true, on: true, auth: true },
  { step: 4, ...REST, pane: "access", on: true, done: true },
];
const OLD: Frame[] = [
  { step: 0, ...REST, pane: "home" },
  { step: 0, x: 229, y: 38, pane: "privacy", click: true },
  { step: 0, x: 60, y: 135, pane: "access", click: true },
  { step: 1, x: 21, y: 186, pane: "access", click: true, auth: true },
  { step: 1, x: 21, y: 186, pane: "access", unlocked: true },
  { step: 2, x: 190, y: 92, pane: "access", unlocked: true, row: true },
  { step: 3, x: 129, y: 92, pane: "access", unlocked: true, row: true, on: true, click: true },
  { step: 4, ...REST, pane: "access", unlocked: true, on: true, done: true },
];

/** The drawing (`old`: System Preferences) and its frames, each step 0 to 4 in order. */
export function scene(old: boolean, L: MacLabels): { svg: string; frames: Frame[] } {
  const body = old
    ? prefsSvg(L, L.accessibility, 4,
      `<rect class="hl" x="119" y="83" width="186" height="18" rx="2"/>` +
      `<rect class="box" x="125" y="69.5" width="8" height="8" rx="2"/>` + appIcon(138, 68) + bar(154, 71, 60) +
      checkRow(87.5) + appIcon(138, 86, true) + `<text class="lbl" x="154" y="94.5">Autoheal</text>`)
    : settingsSvg(L, L.accessibility,
      `<rect class="hl" x="129" y="59" width="180" height="20" rx="5"/>` +
      card(40, [appIcon(134, 43.5) + bar(152, 46.5, 60) + toggle(284, 44), appIcon(134, 61.5, true) + `<text class="lbl" x="151" y="70.5">Autoheal</text>` + toggle(284, 62, true)]) +
      plusMinus(128, 82));
  return { svg: svg(body), frames: old ? OLD : NEW };
}

export const svg = (body: string) => `<svg viewBox="0 0 ${W} ${H}" xmlns="http://www.w3.org/2000/svg" aria-hidden="true" focusable="false">${body}</svg>`;

/** What a frame looks like, as data attributes on the SVG's wrapper (the guide's CSS reads them). */
export const attrs = (f: Frame): Record<string, string | undefined> => ({
  "data-pane": f.pane,
  "data-row": f.row ? "" : undefined,
  "data-on": f.on ? "" : undefined,
  "data-auth": f.auth ? "" : undefined,
  "data-unlocked": f.unlocked ? "" : undefined,
  "data-done": f.done ? "" : undefined,
  "data-finder": f.finder ? "" : undefined,
  "data-arrow": f.arrow ? "" : undefined,
  "data-added": f.added ? "" : undefined,
});
