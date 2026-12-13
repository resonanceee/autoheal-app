// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { BACK_MS, remember, stays, startPage } from "./startpage.ts";

const o = (x) => ({ first: false, last: null, flagged: false, offline: false, chat: true, ...x });

test("the first start opens Ask Autoheal, unless it can't work there", () => {
  assert.equal(startPage(o({ first: true })), "chat");
  assert.equal(startPage(o({ first: true, flagged: true, last: "past" })), "chat");
  assert.equal(startPage(o({ first: true, offline: true })), "fix", "offline: the assistant can't answer");
  assert.equal(startPage(o({ first: true, chat: false })), "fix", "no Ask Autoheal in the sidebar");
});

test("later: a problem or no internet opens Fix a problem", () => {
  assert.equal(startPage(o({ last: "chat", flagged: true })), "fix");
  assert.equal(startPage(o({ last: "settings", offline: true })), "fix");
});

test("later, all fine: the page the user was last on", () => {
  for (const p of ["fix", "chat", "past", "settings"]) assert.equal(startPage(o({ last: p })), p);
  assert.equal(startPage(o({})), "chat", "none stored yet (an update from 0.7.0)");
  assert.equal(startPage(o({ last: "bogus" })), "chat");
  assert.equal(startPage(o({ last: "chat", chat: false })), "fix", "Ask Autoheal gone from the sidebar");
  assert.equal(startPage(o({ last: "past", chat: false })), "past");
});

test("only a page the user picks is stored as the last one", () => {
  assert.equal(remember("past", "fix", false), "past", "a problem opened Fix a problem");
  assert.equal(remember("settings", "chat", false), "settings", "the first start opened Ask Autoheal");
  assert.equal(remember(null, "chat", false), null);
  assert.equal(remember("past", "chat", true), "chat", "the user went to Ask Autoheal");
  assert.equal(remember(null, "fix", true), "fix");
  // a landing by the rule, then a restart with nothing wrong: back on the page the user picked
  const stored = remember("past", startPage({ first: false, last: "past", flagged: true, offline: false, chat: true }), false);
  assert.equal(startPage({ first: false, last: stored, flagged: false, offline: false, chat: true }), "past");
});

test("back after a takeover, an Undo or with a conversation shown: the page stays", () => {
  const b = (x) => ({ running: false, page: "chat", chatting: false, sinceRun: 10 * BACK_MS, ...x });
  assert.equal(stays(b({ chatting: true })), true, "the answer or its Yes/No question stays in view");
  assert.equal(stays(b({ running: true, page: "fix" })), true);
  assert.equal(stays(b({ page: "past", sinceRun: 2000 })), true, "an Undo from History brought the window back");
  assert.equal(stays(b({ page: "chat", sinceRun: BACK_MS - 1 })), true);
  assert.equal(stays(b({})), false, "an empty chat: the start-page rule");
  assert.equal(stays(b({ page: "fix", chatting: true })), false, "the user left the chat themselves");
  assert.equal(stays(b({ page: "settings" })), false);
});
