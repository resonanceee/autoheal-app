// The reply buttons under an answer come from what the answer is (issues #44, #49), never a fixed set:
// a fix applied: "Works now" / "Still broken"; steps for the user: "Done" (checks again), plus "Can't find it" only when
// a step names a setting or a screen; a check that couldn't finish or a diagnosis: "Check again"; a question back or an
// explanation: none. Offers (needs_user questions) keep their own buttons and never come here. At most 3.
import type { Result } from "./api";

export type Reply = "works" | "still" | "thanks" | "done" | "cantFind" | "checkAgain" | "restart";

/** A step that names a setting, a menu, a screen or a box to tick (en/it/de/ru), a UI icon, or a path ("A > B"). */
const NAMES_PLACE =
  /setting|preference|control panel|menu|screen|\btab\b|option|toggle|\btick\b|\{ui:|[›→>]|impostazion|pannello|schermat|opzion|scheda|spunta|einstellung|systemsteuerung|menü|bildschirm|registerkarte|häkchen|настройк|панел|меню|экран|вкладк|параметр|галочк/i;
export const namesPlace = (step: string) => NAMES_PLACE.test(step);

/** `calm`: the user declined (nothing to reply); `undone`: its changes were put back. */
export function replies(r: Result, o: { calm?: boolean; undone?: boolean } = {}): Reply[] {
  if (o.calm) return [];
  if (r.status === "needs_reboot") return ["restart"];
  const applied = !o.undone && r.actions.some((a) => a.status === "applied");
  if (r.status === "fixed" && !o.undone) return r.order ? ["thanks"] : ["works", "still"];
  const steps = r.steps_for_user;
  // What an app is (and how to remove it): nothing was broken, so nothing to confirm or check again.
  if (r.category === "info") return steps.some(namesPlace) ? ["cantFind"] : [];
  if (steps.length) return steps.some(namesPlace) ? ["done", "cantFind"] : ["done"];
  if (r.status === "failed") return ["checkAgain"];
  if (applied) return ["works", "still"];
  // Only a question back ("what do you mean?"): nothing was checked, so nothing to check again.
  if (!r.findings.length && !r.actions.length && !r.tips?.length) return [];
  return ["checkAgain"];
}

/** A raw technical error as an answer's line ("USB Error: Access denied", "os error 13"): said in plain words instead,
 *  the raw text only under Details. */
export const looksRaw = (s: string) =>
  /\b\w*(Error|Exception)\b\s*[:(]|\berror:|\bos error \d+|\berrno\b|\b0x[0-9a-f]{4,}\b|\bpanicked\b|\bE(ACCES|BUSY|PERM|NOENT|TIMEDOUT)\b|\bLIBUSB_|\bHRESULT\b/i.test(s);

/** The line to show for an answer's summary: null when it is fine as is; else its plain words before the raw part
 *  ("Autoheal could not read the phone: USB Error: …" -> "Autoheal could not read the phone."), or "" when there are none. */
export function plainLine(s: string): string | null {
  if (!looksRaw(s)) return null;
  const head = s.split(/:\s/)[0].trim();
  return head !== s.trim() && !looksRaw(head) && head.split(/\s+/).length >= 3 ? head.replace(/[.\s]*$/, ".") : "";
}
