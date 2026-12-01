// Reads `pnpm licenses list --json` on stdin; prints each package's license text, and exits 1 when a package's license
// isn't in deny.toml's allow list (the same list the Rust check uses). Called by tools/licenses.sh.
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const [denyToml] = process.argv.slice(2);
const allowed = new Set([...readFileSync(denyToml, "utf8").match(/allow = \[([\s\S]*?)\]/)[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));
// SPDX expression: allowed when one OR-alternative has every AND-part allowed (no nested parentheses in practice).
const ok = (expr) =>
  expr.replace(/[()]/g, "").split(/ OR /).some((alt) => alt.split(/ AND /).every((l) => allowed.has(l.trim())));

const byLicense = JSON.parse(readFileSync(0, "utf8"));
const pkgs = Object.values(byLicense).flat().sort((a, b) => a.name.localeCompare(b.name));
let bad = 0;
for (const p of pkgs) {
  if (!ok(p.license)) {
    console.error(`frontend: ${p.name} ${p.versions.join(", ")}: license "${p.license}" is not in deny.toml's allow list`);
    bad++;
  }
  const dir = p.paths[0];
  const files = readdirSync(dir).filter((f) => /^(licen[cs]e|copying|notice)/i.test(f)).sort();
  console.log("-".repeat(80));
  console.log(`${p.name} ${p.versions.join(", ")}: ${p.license}${p.homepage ? ` (${p.homepage})` : ""}`);
  for (const f of files) console.log(`\n${readFileSync(join(dir, f), "utf8").trim()}\n`);
  if (!files.length) console.log(`\n(No license file in the package. Author: ${p.author || "not stated"}.)\n`);
}
process.exit(bad ? 1 : 0);
