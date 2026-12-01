import { saveReport, type ReportDoc, type Result } from "./api";
import { catText, lang, t } from "./strings.svelte";
import { pastOutcome, stepRows } from "./run.svelte";
import { plain } from "./UiText.svelte";

/** run_id starts with an ISO timestamp, e.g. 2026-11-27T15:04:05Z-ab12. */
export const when = (r: Result) =>
  new Date(r.run_id.slice(0, 20)).toLocaleString(t.locale, { dateStyle: "full", timeStyle: "short" });

/** Compact form for list rows: "Today 18:04", "Yesterday 09:12", "Mon 24 Nov". */
export function shortWhen(r: Result, now = new Date()) {
  const d = new Date(r.run_id.slice(0, 20));
  const time = d.toLocaleTimeString(t.locale, { hour: "2-digit", minute: "2-digit" });
  const days = Math.round((new Date(now.toDateString()).getTime() - new Date(d.toDateString()).getTime()) / 864e5);
  if (days === 0) return `${t.today} ${time}`;
  if (days === 1) return `${t.yesterday} ${time}`;
  return d.toLocaleDateString(t.locale, { weekday: "short", day: "numeric", month: "short" });
}

/** What the PDF shows: the long explanation (`details`); still wrong; what Autoheal did (resolved checks in their after-state, "was off · switched back
 *  on", plus changes that didn't simply apply, or every change when no check says it); steps; the fine checks. */
export function doc(r: Result): ReportDoc {
  const o = pastOutcome(r);
  const resolved = r.findings.filter((f) => f.ok && f.before_ok === false).map((f) => ({ state: "ok", text: f.summary }));
  const actions = r.actions
    .filter((a) => a.status !== "applied" || !resolved.length)
    .map((a) => ({ state: a.status === "applied" ? "ok" : a.status === "failed" ? "bad" : "past", text: a.summary + t.actionStatus[a.status] }));
  return {
    lang: lang.current,
    title: t.reportHeader,
    date: when(r),
    tone: ["fixed", "healthy"].includes(o) ? "ok" : ["stopped", "undone"].includes(o) ? "past" : "look",
    outcome: t.outcome[o],
    summary: r.summary,
    facts: [[t.reportProblem, catText(r.category).label]],
    device: [t.reportComputer, t.reportSystem],
    id: r.run_id,
    sections: [
      { title: t.details, rows: r.details ? [{ state: "past", text: r.details }] : [] },
      { title: t.reportWrong, rows: r.findings.filter((f) => !f.ok).map((f) => ({ state: "bad", text: f.summary })) },
      { title: t.reportDid, rows: [...resolved, ...actions] },
      { title: t.historySteps, rows: stepRows(r.steps_for_user.map(plain)) },
      { title: catText(r.category).stuck, rows: stepRows((r.tips ?? []).map(plain)) },
      { title: t.reportChecked, rows: r.findings.filter((f) => f.ok && f.before_ok !== false).map((f) => ({ state: "ok", text: f.summary })) },
    ],
  };
}

/** Saves the PDF plus the raw .json next to it (for support); returns where the PDF went. */
export async function save(r: Result) {
  return saveReport("autoheal-report-" + r.run_id.replace(/[^\w-]/g, "-"), doc(r), JSON.stringify({ ...r, steps_for_user: r.steps_for_user.map(plain), tips: r.tips?.map(plain) }, null, 2));
}
