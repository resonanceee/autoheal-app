// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { copyNotes, initial, needsGuide, oldPrefs, step, WAITS } from "./a11yguide.ts";
import { scene, wrap } from "./a11yscene.ts";

// The i18n files import each other without the .ts extension (Vite resolves it); node needs it spelled out.
registerHooks({
  resolve: (spec, ctx, next) => (spec.startsWith(".") && !/\.\w+$/.test(spec) && ctx.parentURL?.endsWith(".ts") ? next(spec + ".ts", ctx) : next(spec, ctx)),
});
const { fdaScene } = await import("./fdascene.ts"); // imports a11yscene without the extension, like the i18n files
const locales = Object.fromEntries(await Promise.all(["en", "it", "de", "ru"].map(async (l) => [l, (await import(`./i18n/${l}.ts`))[l]])));

const mac = (trusted, macos_major = 15) => ({ type: "status", status: { needed: true, trusted, macos_major } });
/** Runs the events from `initial`; the answer the page sends: "yes" when granted, "no" when cancelled. */
const play = (...events) => {
  const g = events.reduce(step, initial);
  return { g, answer: g.state === "granted" ? "yes" : g.state === "cancelled" ? "no" : null };
};

test("missing, then granted while the guide is open: the yes goes out", () => {
  const { g, answer } = play(mac(false), mac(false), mac(false), mac(true));
  assert.equal(g.state, "granted");
  assert.equal(answer, "yes");
});

test("missing, then Not now: a no goes out (the service falls back to steps)", () => {
  assert.equal(play(mac(false), { type: "not_now" }).answer, "no");
  assert.equal(play(mac(false), { type: "did_it" }, mac(false), { type: "not_now" }).answer, "no");
  // Late polls change nothing once it ended.
  assert.equal(play(mac(false), { type: "not_now" }, mac(true)).answer, "no");
});

test("granted but not detected after I did it: the restart offer, which still takes a late grant", () => {
  const polls = Array.from({ length: WAITS }, () => mac(false));
  assert.equal(play(mac(false), { type: "did_it" }, ...polls.slice(1)).g.state, "waiting_after_done");
  const { g } = play(mac(false), { type: "did_it" }, ...polls);
  assert.equal(g.state, "restart_offer");
  assert.equal(step(g, mac(true)).state, "granted");
  // Before "I did it" polls just keep the guide.
  assert.equal(play(mac(false), ...polls, ...polls).g.state, "guide");
});

test("already trusted, or not macOS: no popup", () => {
  assert.equal(needsGuide({ needed: true, trusted: true, macos_major: 15 }), false);
  assert.equal(needsGuide({ needed: false, trusted: false, macos_major: null }), false);
  assert.equal(needsGuide({ needed: true, trusted: false, macos_major: 15 }), true);
});

test("System Preferences up to macOS 12, System Settings from 13", () => {
  assert.deepEqual([10, 11, 12, 13, 15, null].map(oldPrefs), [true, true, true, false, false, false]);
});

test("long labels wrap at the space nearest the middle", () => {
  assert.deepEqual(wrap("Конфиденциальность и безопасность", 20), ["Конфиденциальность", "и безопасность"]);
  assert.deepEqual(wrap("Privacy", 5), ["Privacy"]);
});

const shown = (svg) => svg.replace(/<[^>]+>/g, "").replace(/&amp;/g, "&").replace(/\s+/g, "");
for (const [l, s] of Object.entries(locales)) {
  test(`illustration in ${l}: both variants show macOS's labels, frames cover each step in order`, () => {
    const m = s.a11y.mac;
    for (const [old, labels] of [[false, [m.privacySecurity, m.accessibility, m.settings]], [true, [m.securityPrivacy, m.privacyTab, m.accessibility]]]) {
      const { svg, frames } = scene(old, m);
      assert.match(svg, /^<svg [^>]*viewBox="0 0 320 200"[^>]*>.*<\/svg>$/s);
      for (const label of [...labels, "Autoheal"]) assert.ok(shown(svg).includes(label.replace(/\s+/g, "")), `${l} ${old ? "old" : "new"}: ${label}`);
      assert.deepEqual([...new Set(frames.map((f) => f.step))], [0, 1, 2, 3, 4]);
      assert.ok(frames.every((f) => f.x >= 0 && f.x <= 320 && f.y >= 0 && f.y <= 200));
      assert.equal((old ? s.a11y.oldSteps : s.a11y.steps).length, 5);
    }
    assert.doesNotMatch(JSON.stringify(s.a11y), /[–—]/, "no en or em dash");
  });
}

for (const [l, s] of Object.entries(locales)) {
  test(`Full Disk Access drawing in ${l}: macOS's labels, Finder's autoheal dragged into the list, 4 steps in order`, () => {
    const m = s.a11y.mac;
    for (const [old, labels] of [[false, [m.privacySecurity, m.fullDiskAccess]], [true, [m.securityPrivacy, m.privacyTab, m.fullDiskAccess]]]) {
      const { svg, frames } = fdaScene(old, m);
      assert.match(svg, /^<svg [^>]*viewBox="0 0 320 200"[^>]*>.*<\/svg>$/s);
      for (const label of [...labels, "PrivilegedHelperTools", "autoheal"]) assert.ok(shown(svg).includes(label.replace(/\s+/g, "")), `${l} ${old ? "old" : "new"}: ${label}`);
      assert.deepEqual([...new Set(frames.map((f) => f.step))], [0, 1, 2, 3]);
      assert.ok(frames.every((f) => f.x >= 0 && f.x <= 320 && f.y >= 0 && f.y <= 200));
      // The drag starts where the previous frame left the pointer (on autoheal in Finder) and ends added or before it.
      const d = frames.findIndex((f) => f.drag);
      assert.ok(d > 0 && frames[d - 1].finder && frames[d - 1].arrow && frames.at(-1).added && frames.at(-1).done);
      assert.equal((old ? s.recover.fdaOldSteps : s.recover.fdaSteps).length, 4);
    }
    const copy = [s.recover.fdaTitle, s.recover.fdaWhy, s.recover.fdaOpen, ...s.recover.fdaSteps, ...s.recover.fdaOldSteps];
    assert.doesNotMatch(JSON.stringify(copy), /[–—]/, "no en or em dash");
  });
}

const mac15 = { needed: true, trusted: false, macos_major: 15 };
for (const [l, s] of Object.entries(locales)) {
  test(`other Autoheal copies in ${l}: one line each, only when there are some`, () => {
    const w = s.a11y;
    assert.deepEqual(copyNotes({ ...mac15, path: "/Applications/Autoheal.app", outside: false, volumes: [], copies: [] }, w), []);
    assert.deepEqual(copyNotes(mac15, w), [], "an older status without the fields, or not macOS");
    const notes = copyNotes({ ...mac15, path: "/Users/a/Downloads/Autoheal.app", outside: true, volumes: ["Autoheal", "Autoheal 1"], copies: ["/Users/a/Applications/Autoheal.app"] }, w);
    assert.equal(notes.length, 3);
    assert.ok(notes[0].includes("/Users/a/Downloads/Autoheal.app") && notes[1].includes("Autoheal, Autoheal 1") && notes[2].includes("/Users/a/Applications/Autoheal.app"));
    for (const n of notes) assert.doesNotMatch(n, /[–—]/, "no en or em dash");
    // A switch already on that doesn't count (a row from an older signature, issue #37): remove and add again.
    assert.ok(w.readd.includes("−") && w.readd.includes("+") && !/[–—]/.test(w.readd));
  });
}
