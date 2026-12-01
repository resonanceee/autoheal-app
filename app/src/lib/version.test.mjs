// pnpm test (node --test, which strips the types from version.ts itself).
import { test } from "node:test";
import assert from "node:assert/strict";
import { newer } from "./version.ts";

test("newer", () => {
  assert.ok(newer("0.4.1", "0.4.0"));
  assert.ok(newer("0.10.0", "0.9.9")); // numeric, not string order
  assert.ok(newer("1.0.0", "0.99.99"));
  assert.ok(newer("0.4.0", "0.4.0-beta"));
  assert.ok(!newer("0.4.0", "0.4.0"));
  assert.ok(!newer("0.3.5", "0.4.0"));
  assert.ok(!newer("0.4.0-beta", "0.4.0"));
  assert.ok(!newer("garbage", "0.4.0"));
  assert.ok(!newer("0.5.0", "")); // outside Tauri the running version is unknown: never show
});
