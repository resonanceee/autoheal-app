// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { WAIT_MS, closed, giveUp } from "./linkwait.ts";

test("no computer in time: the phone falls back; once a computer has it, it keeps following", () => {
  assert.equal(giveUp("pending", WAIT_MS - 1), null);
  assert.equal(giveUp("pending", WAIT_MS + 1), "fallback");
  assert.equal(giveUp("opened", WAIT_MS + 1), null);
  assert.equal(giveUp("checking", 5 * 60_000), null);
});

test("past the proxy's expiry the phone ends, whatever it last heard; a closed request stays as it is", () => {
  assert.equal(giveUp("opened", 600_001), "expired");
  assert.equal(giveUp("phone_seen", 120_001, 120), "expired");
  for (const s of ["done", "failed", "expired"]) {
    assert.ok(closed(s));
    assert.equal(giveUp(s, 3_600_000), null);
  }
});
