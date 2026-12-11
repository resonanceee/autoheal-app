// pnpm test. The helper set-up dialog must stack above the "Update required" screen: a helper older than the app makes
// the proxy refuse it, so that screen shows exactly when this dialog has to be seen and clicked (0.8.1 loop).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const z = (file, selector) => {
  const css = readFileSync(new URL(file, import.meta.url), "utf8");
  const m = css.match(new RegExp(`\\n\\s*${selector.replace(".", "\\.")} \\{[^}]*?z-index: (\\d+)`));
  assert.ok(m, `${selector} z-index in ${file}`);
  return Number(m[1]);
};

test("helper set-up dialog stacks above the Update required screen", () => {
  assert.ok(z("./HelperSetup.svelte", ".scrim") > z("../routes/+page.svelte", ".required"));
});
