// After `pnpm build:demo`: moves the page's inline <script>s and <style>s into files, so the website can serve the demo
// under script-src 'self'; style-src 'self' (no hashes to keep in step with every build).
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const out = process.env.AUTOHEAL_DEMO_OUT || "build-demo";
const page = `${out}/index.html`;
// Next to index.html: SvelteKit's bootstrap imports "./_app/...", which resolves against the script's own URL.
const name = (body, ext) => `inline.${createHash("sha256").update(body).digest("hex").slice(0, 10)}.${ext}`;
let html = readFileSync(page, "utf8");
html = html.replace(/<script>([\s\S]*?)<\/script>/g, (_, js) => {
  const file = name(js, "js");
  writeFileSync(`${out}/${file}`, js);
  return `<script src="./${file}"></script>`;
});
html = html.replace(/<style>([\s\S]*?)<\/style>/g, (_, css) => {
  // SvelteKit's live region carries its hiding in a style attribute, which the policy may block: hide it here too.
  css += "#svelte-announcer { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }\n";
  const file = name(css, "css");
  writeFileSync(`${out}/${file}`, css);
  return `<link rel="stylesheet" href="./${file}">`;
});
// app.html's wrapper: a style attribute would need style-src 'unsafe-inline'; it is only display: contents.
html = html.replace('<div style="display: contents">', "<div>");
if (/<script>|<style>|\sstyle="/.test(html)) throw new Error("demo-csp: inline script or style left in " + page);
writeFileSync(page, html);
console.log("demo-csp: no inline scripts or styles left in", page);
