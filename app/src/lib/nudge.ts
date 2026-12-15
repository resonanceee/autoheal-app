// The phones: when a result or an answer is about something Autoheal on a computer checks better over the cable
// (battery health, restarts, crashes per app), one line and a button with the steps. Rules, no model: the row, or the
// question's words in the four languages. Once per conversation (or row result), never on every answer; optional
// extra, the phone app stays useful alone (App Store 4.2.3).
import type { Result } from "./api";

const os = typeof document === "undefined" ? "" : (document.documentElement.dataset.os ?? "");
/** The phone check on a computer (desktop 0.9.0, iPhone and Android over USB): off until that release is public, so
 *  the phone apps never point to a feature users can't get yet. Turn on with the update that follows it. */
export const DESKTOP_PHONE_CHECK = true;
const ABOUT =
  /batter|drain|overheat|\bhot\b|restart|reboot|turns? (itself )?off|crash|freez|akku|batterie|hei(ß|ss)|neustart|abst(u|ü)rz|batteria|scald|riavvi|si spegne|si blocca|батар|аккумул|заряд|горяч|нагрева|перезагру|выключа|вылета|зависа/i;
const decided = new Map<string, boolean>();
const used = new Set<string>();

/** Whether this result shows the nudge (decided once per result, so it never flickers). */
export function nudge(r: Result, text: string | undefined, convo: string | undefined): boolean {
  if (!DESKTOP_PHONE_CHECK || (os !== "ios" && os !== "android")) return false;
  if (decided.has(r.run_id)) return decided.get(r.run_id)!;
  const key = convo || r.run_id;
  const about = (os === "ios" && r.category === "battery") || (os === "android" && r.category === "hogs") || (r.category === "freeform" && ABOUT.test(text ?? ""));
  const show = about && !used.has(key);
  if (show) used.add(key);
  decided.set(r.run_id, show);
  return show;
}
