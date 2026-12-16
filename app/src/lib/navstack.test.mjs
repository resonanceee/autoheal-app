// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { MAX, back, canBack, canForward, empty, forward, push } from "./navstack.ts";

const same = (a, b) => a.page === b.page;
const at = (s) => s.entries[s.i]?.page;
const visit = (...pages) => pages.reduce((s, page) => push(s, page === null ? null : { page }, same), empty());

test("push, back and forward walk the screens like a browser", () => {
  let s = visit("fix", "chat", "past");
  assert.equal(at(s), "past");
  assert.ok(canBack(s) && !canForward(s));
  s = back(s);
  assert.equal(at(s), "chat");
  s = back(s);
  assert.equal(at(s), "fix");
  assert.equal(back(s), null, "nothing before the first screen");
  s = forward(forward(s));
  assert.equal(at(s), "past");
  assert.equal(forward(s), null, "nothing after the last screen");
});

test("a new screen after going back drops what was ahead", () => {
  let s = back(back(visit("fix", "chat", "past")));
  s = push(s, { page: "settings" }, same);
  assert.deepEqual(s.entries.map((e) => e.page), ["fix", "settings"]);
  assert.ok(!canForward(s));
});

test("the same screen again only refreshes the current entry", () => {
  let s = visit("fix", "chat");
  s = push(s, { page: "chat", note: "new" }, same);
  assert.equal(s.entries.length, 2);
  assert.equal(s.entries[1].note, "new");
  // Arriving where back/forward went is no new entry either: forward stays.
  s = back(s);
  s = push(s, { page: "fix" }, same);
  assert.ok(canForward(s));
});

test("transient states (a running fix) are never entries", () => {
  const s = visit("fix", null, "chat", null);
  assert.deepEqual(s.entries.map((e) => e.page), ["fix", "chat"]);
  assert.equal(push(s, null, same), s);
});

test("the oldest screens go past the cap", () => {
  const s = visit(...Array.from({ length: MAX + 5 }, (_, i) => `p${i}`));
  assert.equal(s.entries.length, MAX);
  assert.equal(s.entries[0].page, "p5");
  assert.equal(s.i, MAX - 1);
});
