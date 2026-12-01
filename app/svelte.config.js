// Tauri doesn't have a Node.js server to do proper SSR
// so we use adapter-static with a fallback to index.html to put the site in SPA mode
// See: https://svelte.dev/docs/kit/single-page-apps
// See: https://v2.tauri.app/start/frontend/sveltekit/ for more info
import adapter from "@sveltejs/adapter-static";
import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

// VITE_AUTOHEAL_DEMO=1: the self-playing demo for the website (lib/Demo.svelte, `pnpm build:demo`), written to AUTOHEAL_DEMO_OUT (default
// build-demo). Its one page is prerendered, so asset paths are relative (an SPA fallback page's are always absolute).
const demo = process.env.VITE_AUTOHEAL_DEMO === "1";
const out = process.env.AUTOHEAL_DEMO_OUT || "build-demo";

/** @type {import('@sveltejs/kit').Config} */
const config = {
  preprocess: vitePreprocess(),
  kit: {
    adapter: adapter(demo ? { pages: out, assets: out } : { fallback: "index.html" }),
  },
};

export default config;
