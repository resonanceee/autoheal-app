// Tauri doesn't have a Node.js server to do proper SSR
// so we use adapter-static with a fallback to index.html to put the site in SPA mode
// See: https://svelte.dev/docs/kit/single-page-apps
// See: https://v2.tauri.app/start/frontend/sveltekit/ for more info
export const ssr = false;
// The website demo is one static page with relative asset paths (svelte.config.js).
export const prerender = import.meta.env.VITE_AUTOHEAL_DEMO === "1";
