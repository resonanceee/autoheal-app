// Light or dark (Settings > Appearance). app.html sets `data-theme` before the first paint from the same storage key;
// this keeps it in step afterwards and sets the native window's theme too, so Mica / vibrancy behind the page match.
import { setWindowTheme } from "./api";

export const looks = ["system", "light", "dark"] as const;
export type Look = (typeof looks)[number];
const KEY = "autoheal.theme";
const system = typeof matchMedia === "undefined" ? null : matchMedia("(prefers-color-scheme: dark)");

function saved(): Look {
  try {
    const l = localStorage.getItem(KEY);
    return l === "light" || l === "dark" ? l : "system";
  } catch {
    return "system"; // private mode: the system's each time
  }
}

/** `dark`: what the page shows now (the choice, or the system's for "system"). */
export const look = $state({ current: saved(), dark: false });

function apply() {
  look.dark = look.current === "system" ? !!system?.matches : look.current === "dark";
  document.documentElement.dataset.theme = look.dark ? "dark" : "light";
}

export function setLook(l: Look) {
  look.current = l;
  try {
    if (l === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, l);
  } catch {} // private mode: back to the system's next time
  setWindowTheme(l === "system" ? null : l);
  apply();
}

if (typeof document !== "undefined") {
  apply();
  if (look.current !== "system") setWindowTheme(look.current);
  // With the window's theme back on "system", the media query follows the OS again.
  system?.addEventListener("change", apply);
}
