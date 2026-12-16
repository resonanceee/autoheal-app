// The phone's side of the link (LinkCheck.svelte, issue #42): when the phone stops following a request.

/** No computer opened it within this: the phone shows how to get Autoheal there and closes the request. */
export const WAIT_MS = 30_000;
export const closed = (s: string) => ["done", "failed", "expired"].includes(s);

/** `ms` after asking: "fallback" (no computer picked it up in time), "expired" (past the proxy's expiry, `expiresIn` s:
 *  the computer went quiet or this phone lost the proxy), else null: keep following. */
export function giveUp(phase: string, ms: number, expiresIn = 600): "fallback" | "expired" | null {
  if (closed(phase)) return null;
  if (phase === "pending" && ms > WAIT_MS) return "fallback";
  return ms > expiresIn * 1000 ? "expired" : null;
}
