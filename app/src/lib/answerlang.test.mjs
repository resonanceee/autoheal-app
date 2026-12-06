// pnpm test (node --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { answerLang } from "./answerlang.ts";

const known = ["en", "it", "de", "ru"];

test("an answer's lines and buttons follow the answer's language, not the app's (issue #29)", () => {
  assert.equal(answerLang("en", "de", known), "en", "the owner's case: an English answer in a German app");
  assert.equal(answerLang("de", "en", known), "de");
  assert.equal(answerLang("ru", "de", known), "ru");
  assert.equal(answerLang("it", "en", known), "it");
  // A language the app has no texts for, or none said (a check's own result): the app's.
  assert.equal(answerLang("other", "it", known), "it");
  assert.equal(answerLang(undefined, "de", known), "de");
});
