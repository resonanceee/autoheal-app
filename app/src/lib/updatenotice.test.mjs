// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { updateNotice } from "./updatenotice.ts";

test("a required update is notified once per version", () => {
  assert.equal(updateNotice(true, "0.9.2", null), "0.9.2");
  assert.equal(updateNotice(true, "0.9.2", "0.9.2"), null); // already notified (or seen in the window)
  assert.equal(updateNotice(true, "0.9.3", "0.9.2"), "0.9.3"); // a newer required version: once more
});

test("an optional update or an unknown version is never notified", () => {
  assert.equal(updateNotice(false, "0.9.2", null), null);
  assert.equal(updateNotice(true, "", null), null);
});
