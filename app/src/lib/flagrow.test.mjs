// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { forGood, goesOn } from "./flagrow.ts";

test("a possible problem is kept for good, a true one and the internet flag only for now", () => {
  assert.equal(forGood({ root_cause: "bluetooth.off", maybe_deliberate: true }), true);
  assert.equal(forGood({ root_cause: "audio.app_denied", maybe_deliberate: true }), true);
  assert.equal(forGood({ root_cause: "slow.disk_full" }), false);
  assert.equal(forGood({ root_cause: "internet.down", maybe_deliberate: true }), false, "WiFi off: until it clears");
});

test("Fix goes on to Autoheal's offer only where the check says it can and Ask Autoheal runs", () => {
  const r = (o) => ({ run_id: "r", category: "audio", status: "needs_user", summary: "", findings: [], actions: [], needs_user: null, steps_for_user: ["x"], assist: true, ...o });
  assert.equal(goesOn(r(), true), true);
  assert.equal(goesOn(r(), false), false, "no invite code or offline: the result's steps");
  assert.equal(goesOn(r({ assist: undefined }), true), false);
  assert.equal(goesOn(r({ status: "fixed" }), true), false, "fixed by the check itself");
  assert.equal(goesOn(r({ needs_user: { kind: "confirm_action", prompt: "?" } }), true), false, "the check asks its own question");
  assert.equal(goesOn(undefined, true), false, "stopped or failed");
});
