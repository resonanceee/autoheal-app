// The Accessibility permission guide (A11yGuide.svelte) as a pure state machine: a `confirm_ui` yes needs macOS's
// Accessibility permission first. The popup polls `a11y_status` every second; trusted at any point = granted (the yes
// goes out); "Not now" = cancelled (a no goes out, the service falls back to steps). After "I did it" it waits a few
// polls, then offers a restart: some macOS versions only apply the permission to a running app after a restart.

/** `needed`: this OS needs a permission (macOS); `trusted`: Autoheal has it; `macos_major`: null off macOS. */
export interface A11yStatus { needed: boolean; trusted: boolean; macos_major: number | null }

export type GuideState = "checking" | "guide" | "waiting_after_done" | "restart_offer" | "granted" | "cancelled";
export type GuideEvent = { type: "status"; status: A11yStatus } | { type: "did_it" } | { type: "not_now" };
export interface Guide { state: GuideState; /** Polls still untrusted since "I did it". */ waits: number }

/** Polls after "I did it" (one a second) before the restart offer. */
export const WAITS = 3;
export const POLL_MS = 1000;
export const initial: Guide = { state: "checking", waits: 0 };
export const final = (g: Guide) => g.state === "granted" || g.state === "cancelled";

export function step(g: Guide, e: GuideEvent): Guide {
  if (final(g)) return g;
  if (e.type === "not_now") return { ...g, state: "cancelled" };
  if (e.type === "did_it") return g.state === "guide" ? { state: "waiting_after_done", waits: 0 } : g;
  if (!e.status.needed || e.status.trusted) return { ...g, state: "granted" };
  if (g.state === "checking") return { state: "guide", waits: 0 };
  if (g.state !== "waiting_after_done") return g;
  const waits = g.waits + 1;
  return { state: waits >= WAITS ? "restart_offer" : "waiting_after_done", waits };
}

/** The first status decides: no popup when the OS needs nothing or Autoheal already has it. */
export const needsGuide = (s: A11yStatus) => step(initial, { type: "status", status: s }).state === "guide";

/** macOS 10.15 to 12: the old System Preferences (Security & Privacy, a lock, checkboxes). */
export const oldPrefs = (macosMajor: number | null) => macosMajor !== null && macosMajor < 13;
