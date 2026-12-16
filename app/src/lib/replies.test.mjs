// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { namesPlace, plainLine, replies } from "./replies.ts";

const r = (x) => ({ run_id: "", category: "freeform", status: "needs_user", summary: "", findings: [], actions: [], needs_user: null, steps_for_user: [], ...x });
const bad = { id: "x", layer: "local", ok: false, summary: "x" };
const applied = { fix: "f", status: "applied", summary: "Did it", journal_id: "f-1" };

test("reply buttons follow the answer's state (issue #49)", () => {
  assert.deepEqual(replies(r({ status: "fixed", findings: [bad], actions: [applied] })), ["works", "still"]);
  assert.deepEqual(replies(r({ status: "fixed", order: true, actions: [applied] })), ["thanks"]);
  // The owner's phone: one plain step, no setting named: only "Done" (checks again).
  const phone = r({ category: "phone", findings: [bad], steps_for_user: ["Unplug the phone, plug it in again and unlock it, then try again."] });
  assert.deepEqual(replies(phone), ["done"]);
  // A step naming a setting or a screen: "Can't find it" too, in every language.
  for (const s of ["Open System Settings, then Sound.", "Apri Impostazioni, poi Suono.", "Öffnen Sie die Einstellungen.", "Откройте Настройки.", "Click {ui:bluetooth} Bluetooth.", "Go to Developer options and switch on USB debugging."])
    assert.deepEqual(replies(r({ findings: [bad], steps_for_user: [s] })), ["done", "cantFind"], s);
  // Another program holds the phone, or the check failed: only "Check again".
  assert.deepEqual(replies(r({ category: "phone", findings: [bad] })), ["checkAgain"]);
  assert.deepEqual(replies(r({ status: "failed", findings: [bad] })), ["checkAgain"]);
  // A diagnosis with nothing to do: "Check again"; a question back or an explanation: nothing.
  assert.deepEqual(replies(r({ status: "healthy", findings: [{ ...bad, ok: true }] })), ["checkAgain"]);
  assert.deepEqual(replies(r({ status: "healthy" })), []);
  assert.deepEqual(replies(r({ category: "info", status: "healthy", steps_for_user: ["Drag it to the Trash."] })), []);
  assert.deepEqual(replies(r({ category: "info", status: "healthy", steps_for_user: ["Open Settings, then Apps."] })), ["cantFind"]);
  assert.deepEqual(replies(r({ status: "needs_reboot", actions: [applied] })), ["restart"]);
  // Declined, or its changes undone: never "Works now".
  assert.deepEqual(replies(r({ status: "failed", findings: [bad] }), { calm: true }), []);
  assert.ok(!replies(r({ status: "fixed", findings: [bad], actions: [applied] }), { undone: true }).includes("works"));
});

test("'Works now' only after something was changed (issue #44)", () => {
  // Steps turn after steps turn, nothing changed: never "Works now".
  for (const st of ["needs_user", "not_your_fault", "healthy", "failed"])
    assert.ok(!replies(r({ status: st, findings: [bad], steps_for_user: ["Restart the router."] })).includes("works"), st);
  // A change made but the run still needs something: steps come first; none: "Works now" / "Still broken".
  assert.deepEqual(replies(r({ status: "not_your_fault", findings: [bad], actions: [applied] })), ["works", "still"]);
  assert.deepEqual(replies(r({ status: "failed", findings: [bad], actions: [applied], steps_for_user: ["Unplug the router."] })), ["done"]);
  for (const x of [r({ status: "fixed", actions: [applied] }), r({ findings: [bad], steps_for_user: ["Open Settings."] })]) assert.ok(replies(x).length <= 3);
});

test("a step names a place to find only when it does", () => {
  assert.equal(namesPlace("Wait 30 seconds."), false);
  assert.equal(namesPlace("Put paper in the printer's tray."), false);
  assert.equal(namesPlace("Click Apple menu > System Settings"), true);
});

test("raw errors are said in plain words (issue #49)", () => {
  assert.equal(plainLine("Autoheal could not read the phone: USB Error: Access denied (insufficient permissions)"), "Autoheal could not read the phone.");
  assert.equal(plainLine("USB Error: Access denied (insufficient permissions)"), "");
  assert.equal(plainLine("Permission denied (os error 13)"), "");
  assert.equal(plainLine("The printer is out of paper."), null);
  assert.equal(plainLine("Bluetooth is on and working"), null);
  assert.equal(plainLine("Your WiFi works: the router answers."), null);
});
