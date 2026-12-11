import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { adviceOf, measured, speedOf, speedRows, wifiOf } from "./speed.ts";

// The i18n files import each other without the .ts extension (Vite resolves it); node needs it spelled out.
registerHooks({
  resolve: (spec, ctx, next) => (spec.startsWith(".") && !/\.\w+$/.test(spec) && ctx.parentURL?.endsWith(".ts") ? next(spec + ".ts", ctx) : next(spec, ctx)),
});
const { en } = await import("./i18n/en.ts");
const { de: deStrings } = await import("./i18n/de.ts");

// Shaped like the service's internet result with the speed answer (core router.rs `quality`, speed.rs `finding`).
const result = (findings, tips) => ({ run_id: "r1", category: "internet", status: "healthy", summary: "", findings, actions: [], needs_user: null, steps_for_user: [], tips });
const info = { id: "router.info", ok: true, summary: "", evidence: { wifi: { signal: 72, channel: 6, band: "2.4", nearby: [] }, seen: { crowd: 7, crowded: true, faster: { band: "5", channel: 36, signal: 62, same_name: false, name: "Casa-5G" } } } };
const speed = { id: "speed.result", ok: true, summary: "", evidence: { down_mbps: 85.3, latency_ms: 18, bytes: 21100000, server: "speed.cloudflare.com" } };
const use5 = { id: "wlan.use_5ghz", ok: false, summary: "", evidence: {} };

test("the measurement and the Wi-Fi facts come from the findings", () => {
  const r = result([info, use5, speed], ["problem", "Connect to \"Casa-5G\"", "second step", "Restart the router."]);
  assert.deepEqual(speedOf(r), speed.evidence);
  assert.deepEqual(wifiOf(r), { signal: 72, band: "2.4", channel: 6, crowd: 7, crowded: true, faster: true });
  assert.equal(adviceOf(r), "Connect to \"Casa-5G\"");
  assert.equal(measured(r), true);
});

test("the card: the one step first, the numbers in the language's format, before and after", () => {
  const r = result([info, use5, speed], ["problem", "Connect to \"Casa-5G\"", "second step"]);
  const rows = speedRows(r, 40.4, en);
  assert.deepEqual(rows.map((x) => [x.state, x.text, x.end]), [
    ["step", "Connect to \"Casa-5G\"", undefined],
    ["info", "Download", "85 Mbps · before 40 Mbps"],
    ["info", "Latency", "18 ms"],
    ["ok", "Signal", "72%"],
    ["warn", "Band", "2.4 GHz · channel 6"],
    ["warn", "Networks on this channel", "7"],
  ]);
  const de = speedRows(r, null, deStrings);
  assert.equal(de[1].end, "85 Mbit/s");
  assert.equal(de[4].end, "2,4 GHz · Kanal 6");
  const failed = result([{ id: "speed.result", ok: true, summary: "", evidence: { error: "x" } }], []);
  assert.deepEqual(speedRows(failed, null, en).map((x) => x.text), ["The speed could not be measured"]);
});

test("nothing measured, nothing seen, nothing to advise", () => {
  const failed = { id: "speed.result", ok: true, summary: "", evidence: { error: "timed out" } };
  const r = result([{ id: "router.info", ok: true, summary: "", evidence: { wifi: null } }, failed], ["Restart the router."]);
  assert.equal(speedOf(r), null);
  assert.equal(measured(r), true, "tried");
  assert.equal(wifiOf(r), null);
  assert.equal(adviceOf(r), undefined, "the healthy tips are no Wi-Fi advice");
  assert.equal(measured(result([], [])), false);
});
