// The Full Disk Access guide's illustration (Recover.svelte's popup, through Guide.svelte): the same System Settings or
// System Preferences drawing as the Accessibility guide (a11yscene.ts), on its Full Disk Access list, with a Finder
// window showing the service's binary ("autoheal" in PrivilegedHelperTools) that the pointer drags into the list.

import { appIcon, bar, card, checkRow, done, lights, plusMinus, prefsSvg, settingsSvg, svg, text, toggle, type Frame, type MacLabels } from "./a11yscene";

/** A small Finder window at (x, y): the folder, "autoheal" selected (centre at x + 24, y + 32), two other files. */
function finder(x: number, y: number, w: number): string {
  const ix = x + 24;
  const iy = y + 32;
  const file = (cx: number) =>
    `<path class="doc" d="M${cx - 6} ${iy - 8}h8l4 4v12h-12z"/>` + bar(cx - 9, iy + 13, 18, 3);
  return (
    `<g class="finder"><rect class="win fw" x="${x}" y="${y}" width="${w}" height="${H_FINDER}" rx="8"/>` +
    lights(x + 9, y + 9, 2.6, 8) +
    text("PrivilegedHelperTools", x + 36, y + 11.5, 99, "lbl sm") +
    `<path class="hair" d="M${x} ${y + 17}h${w}"/>` +
    `<rect class="exec" x="${ix - 8}" y="${iy - 8}" width="16" height="16" rx="3"/><path class="exg" d="M${ix - 5} ${iy - 3}h6M${ix - 5} ${iy}h4"/>` +
    `<rect class="fsel" x="${ix - 17}" y="${iy + 10}" width="34" height="10" rx="3"/><text class="lbl sm on" x="${ix}" y="${iy + 17.5}" text-anchor="middle">autoheal</text>` +
    file(ix + 40) +
    (w > 110 ? file(ix + 78) : "") +
    `</g>`
  );
}
const H_FINDER = 66;

/** The dashed path the file takes from Finder into the list: out of Finder's left side, up to its head at (x2, y2)
 *  (`cx`: how far left it bends), the head along the curve's end. */
function arrow(x1: number, y1: number, cx: number, x2: number, y2: number): string {
  const [ex, ey] = [cx, y2 + 22]; // the last control point
  const l = Math.hypot(x2 - ex, y2 - ey);
  const [dx, dy] = [(x2 - ex) / l, (y2 - ey) / l];
  const at = (s: number) => `${(x2 - 5 * dx + s * 3.5 * dy).toFixed(1)} ${(y2 - 5 * dy - s * 3.5 * dx).toFixed(1)}`;
  return `<g class="arrow"><path d="M${x1} ${y1}C${cx} ${y1} ${ex} ${ey} ${x2} ${y2}"/><path d="M${at(1)}L${x2} ${y2}L${at(-1)}"/></g>`;
}

/** System Settings (macOS 13+): the list grows a row for autoheal (switch on) once it's added. */
function settingsFda(L: MacLabels): string {
  const other = (y: number, w: number) => appIcon(134, y + 3.5) + bar(152, y + 6.5, w) + toggle(284, y + 4);
  const access =
    `<rect class="hl" x="129" y="77" width="180" height="20" rx="5"/>` +
    `<g class="short">${card(40, ["", ""])}${plusMinus(128, 80)}</g>` +
    `<g class="added">${card(40, ["", "", appIcon(134, 79.5, true) + `<text class="lbl" x="151" y="88.5">autoheal</text>` + toggle(284, 80, true)])}${plusMinus(128, 98)}</g>` +
    other(40, 60) + other(58, 44); // over both cards: they stay put while the list grows
  return settingsSvg(L, L.fullDiskAccess, access, finder(178, 120, 134) + arrow(192, 150, 160, 196, 70), done(152, 152));
}

/** System Preferences (10.15 to 12): a fixed list where autoheal's row appears, ticked. */
function prefsFda(L: MacLabels): string {
  const other = (y: number, w: number) => `<rect class="box" x="125" y="${y + 5.5}" width="8" height="8" rx="2"/>` + appIcon(138, y + 4) + bar(154, y + 7, w);
  const access =
    `<rect class="hl" x="119" y="101" width="186" height="18" rx="2"/>` +
    other(64, 60) + other(82, 44) +
    `<g class="added">${checkRow(105.5)}${appIcon(138, 104, true)}<text class="lbl" x="154" y="112.5">autoheal</text></g>`;
  return prefsSvg(L, L.fullDiskAccess, 5, access, finder(196, 128, 116) + arrow(210, 158, 178, 196, 112), done(156, 160));
}

const NEW: Frame[] = [
  { step: 0, x: 152, y: 176, pane: "home" },
  { step: 0, x: 60, y: 154, pane: "privacy", click: true },
  { step: 0, x: 200, y: 77, pane: "access", click: true },
  { step: 0, x: 152, y: 176, pane: "access", finder: true },
  { step: 1, x: 202, y: 152, pane: "access", finder: true, arrow: true },
  { step: 1, x: 200, y: 66, pane: "access", finder: true, arrow: true, drag: true },
  { step: 2, x: 166, y: 92, pane: "access", finder: true, auth: true },
  { step: 3, x: 293, y: 85, pane: "access", finder: true, added: true, on: true, row: true },
  { step: 3, x: 152, y: 176, pane: "access", finder: true, added: true, on: true, row: true, done: true },
];
const OLD: Frame[] = [
  { step: 0, x: 156, y: 184, pane: "home" },
  { step: 0, x: 229, y: 38, pane: "privacy", click: true },
  { step: 0, x: 60, y: 154, pane: "access", click: true },
  { step: 0, x: 156, y: 184, pane: "access", finder: true },
  { step: 1, x: 21, y: 186, pane: "access", finder: true, click: true, auth: true },
  { step: 1, x: 21, y: 186, pane: "access", finder: true, unlocked: true },
  { step: 2, x: 220, y: 160, pane: "access", finder: true, unlocked: true, arrow: true },
  { step: 2, x: 200, y: 112, pane: "access", finder: true, unlocked: true, arrow: true, drag: true, added: true, on: true },
  { step: 3, x: 129, y: 110, pane: "access", finder: true, unlocked: true, added: true, on: true, row: true },
  { step: 3, x: 156, y: 184, pane: "access", finder: true, unlocked: true, added: true, on: true, row: true, done: true },
];

/** The drawing (`old`: System Preferences) and its frames, each step 0 to 3 in order. */
export function fdaScene(old: boolean, L: MacLabels): { svg: string; frames: Frame[] } {
  return { svg: svg(old ? prefsFda(L) : settingsFda(L)), frames: old ? OLD : NEW };
}
