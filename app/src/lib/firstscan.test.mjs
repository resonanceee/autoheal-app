// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { choiceOf, scanAsk, scanFixable, scanFixes, scanFound, scanPolicy, scanReal } from "./firstscan.ts";

const bad = (id, category, maybe_deliberate = false, policy = undefined) => ({ id, layer: "local", ok: false, summary: id, evidence: { category, maybe_deliberate, ...(policy !== undefined && { policy }) } });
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

test("company PC: asked, policy-set and real problems are separate groups, none counted twice", () => {
  const r = scan([
    bad("audio.mic_volume_low", "audio", true),
    bad("camera.privacy_policy", "camera", true, true),
    bad("audio.browser_mic_policy", "audio", false, true),
    bad("bluetooth.service_stopped", "bluetooth", true),
    bad("slow.disk_full", "slow"),
    { id: "x.unknown", layer: "local", ok: false, summary: "", evidence: { maybe_deliberate: true } },
    { id: "audio.ok", layer: "local", ok: true, summary: "", evidence: { category: "audio" } },
  ]);
  assert.deepEqual(scanAsk(r).map((f) => f.id), ["audio.mic_volume_low", "bluetooth.service_stopped"], "no category: not asked");
  assert.deepEqual(scanPolicy(r).map((f) => f.id), ["camera.privacy_policy", "audio.browser_mic_policy"]);
  assert.deepEqual(scanReal(r).map((f) => f.id), ["slow.disk_full"]);
  assert.deepEqual(scanFixes(r), ["slow"], "policy items are never fixed");
  assert.deepEqual(choiceOf(scanAsk(r)[1]), { category: "bluetooth", root_cause: "bluetooth.service_stopped" });
});
