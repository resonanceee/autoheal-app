// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { scanFixable, scanFixes, scanFound } from "./firstscan.ts";

const bad = (id, category, maybe_deliberate = false) => ({ id, layer: "local", ok: false, summary: id, evidence: { category, maybe_deliberate } });
const scan = (findings) => ({ run_id: "r", category: "first_scan", status: "failed", summary: "", findings, actions: [], needs_user: null, steps_for_user: [] });

test("a yes fixes each category with a real problem once, never a possible one", () => {
  const r = scan([bad("slow.disk_full", "slow"), bad("bluetooth.off", "bluetooth", true), bad("slow.startup", "slow"), bad("audio.mic_muted", "audio")]);
  assert.equal(scanFound(r).length, 4);
  assert.equal(scanFixable(r).length, 3);
  assert.deepEqual(scanFixes(r), ["slow", "audio"]);
});

test("only possible problems, or nothing found: nothing to fix", () => {
  assert.deepEqual(scanFixes(scan([bad("internet.down", "internet", true)])), []);
  assert.deepEqual(scanFixes(scan([])), []);
  assert.deepEqual(scanFixes(scan([{ id: "x", layer: "local", ok: false, summary: "" }])), [], "no category: not fixed");
});
