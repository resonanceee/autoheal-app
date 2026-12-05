// A flagged row's two buttons (issue #22): "Fix" runs the row's usual check and goes on to Autoheal's own offer for it;
// the other keeps the row out of the way: "I did this on purpose" for a possible problem, "Not now" for a true one.
import type { Flag, Result } from "./api";

/** The service dismisses a possible problem for good (Settings lists it); a true one, and the watcher's internet flag
 *  (one key whatever the cause), only until it clears. */
export const forGood = (f: Pick<Flag, "root_cause" | "maybe_deliberate">) => !!f.maybe_deliberate && f.root_cause !== "internet.down";

/** After Fix's check: straight on to Ask Autoheal's one-line offer (`assist`: Bluetooth on, an app's microphone or
 *  camera) when the check ended on steps Autoheal can do itself and Ask Autoheal can run; else the result as usual. */
export const goesOn = (r: Result | null | undefined, canAsk: boolean) =>
  canAsk && !!r?.assist && r.status === "needs_user" && !r.needs_user;
