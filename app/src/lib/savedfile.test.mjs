// pnpm test (node --test, which strips the types from savedfile.ts itself).
import { test } from "node:test";
import assert from "node:assert/strict";
import { fileName } from "./savedfile.ts";

test("fileName", () => {
  assert.equal(fileName("/Users/a/Downloads/autoheal-report-20261205-1400-ab12.pdf"), "autoheal-report-20261205-1400-ab12.pdf");
  assert.equal(fileName("C:\\Users\\a\\Downloads\\autoheal-report-x (1).pdf"), "autoheal-report-x (1).pdf"); // write_new's suffix kept
  assert.equal(fileName("autoheal-report-x.pdf"), "autoheal-report-x.pdf");
});
