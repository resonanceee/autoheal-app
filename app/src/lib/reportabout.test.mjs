// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { chatReport } from "./reportabout.ts";

test("a chat's report carries its runs in order (a run still going has none yet) and only the user's words", () => {
  const turns = [{ prior: { run_id: "r0" } }, { me: "WiFi is gone" }, { run: { result: { run_id: "r1" } } }, { ai: "Undone." }, { me: "(hidden)" }, { run: { result: null } }];
  assert.deepEqual(chatReport(turns, "c-1"), { runIds: ["r0", "r1"], conversationId: "c-1", messages: ["WiFi is gone", "(hidden)"] });
  assert.deepEqual(chatReport([], "c-2"), { runIds: [], conversationId: "c-2", messages: [] });
});
