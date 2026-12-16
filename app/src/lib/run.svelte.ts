// One engine run (a `fix` call) as the UI sees it. Used by the fix pane and by the chat.
import type { Category, Result, RunParams } from "./api";
import type { Row } from "./Rows.svelte";
import { t } from "./strings.svelte";
import type { Strings } from "./i18n/en";

const toneOf = { fixed: "ok", healthy: "ok", not_your_fault: "warn", needs_user: "ask", needs_reboot: "info", failed: "bad" } as const;

export class Run {
  params: RunParams;
  /** The confirm_* question this run answered "no" to; its outcome is shown calmly, never as an error. */
  declined: string | null;
  steps = $state<string[]>([]);
  step = $state("");
  pct = $state<number | undefined>(undefined);
  result = $state<Result | null>(null);
  error = $state(false);
  stopped = $state(false);
  longRun = $state(false);
  note = $state("");
  /** Where its report was saved, for "Show in Finder" (only its file name is shown). */
  saved = $state("");
  undo = $state<"idle" | "busy" | "done">("idle");
  /** A Wi-Fi speed run: the speed measured before it in this session (before/after), null when none. */
  speedBefore = $state<number | null>(null);

  constructor(params: RunParams) {
    this.params = params;
    this.declined = Object.entries(params.answer ?? {}).find(([k, v]) => k.startsWith("confirm_") && v !== "yes")?.[0] ?? null;
  }

  get category(): Category {
    return this.params.category;
  }
  get active() {
    return !this.result && !this.error && !this.stopped;
  }
  get calm() {
    const r = this.result;
    return !!this.declined && !!r && (r.status === "failed" || (r.status === "needs_user" && r.needs_user?.kind === this.declined));
  }
  get applied() {
    return this.result?.actions.filter((a) => a.status === "applied") ?? [];
  }
  /** What "What Autoheal changed" lists: the changes made, and those macOS saves once the user approves them. */
  get changes() {
    return this.result?.actions.filter((a) => a.status === "applied" || a.status === "pending") ?? [];
  }
  get canUndo() {
    // The phones: only a change Autoheal made itself and can switch back (Android's background restriction).
    if (typeof document !== "undefined" && "phone" in document.documentElement.dataset) return this.applied.some((a) => !!a.journal_id) && this.undo !== "done";
    // A change made in Settings through the ui tool can be undone only when it was journaled (a reversible control).
    return this.applied.some((a) => a.fix !== "ui" || !!a.journal_id) && this.undo !== "done";
  }
  get tone() {
    const r = this.result;
    if (!r) return this.error ? "bad" : "working";
    if (this.calm || this.undo === "done") return "calm";
    // Nothing wrong, but nothing this phone allows either ("YouTube can't be limited on this phone."): neutral.
    if (r.status === "healthy" && r.steps_reason === "os_forbids") return "calm";
    // A free-text request the AI couldn't solve is not an alarm: amber, not red.
    if (r.status === "failed" && r.category === "freeform") return "warn";
    return toneOf[r.status];
  }
  get good() {
    return this.tone === "ok" || this.tone === "calm";
  }
  /** Finished steps plus the current one, for the live progress list. */
  get progressRows(): Row[] {
    return [...this.steps.map((s) => ({ state: "ok" as const, text: s })), ...(this.step ? [{ state: "wait" as const, text: this.step }] : [])];
  }
}

/** The state after the run: problems still there first, then what this run resolved ("Bluetooth was switched off ·
 *  switched back on", never folded away), then the fine checks; all but `maxOk` fine ones fold into one line. */
export function checkRows(r: Result, maxOk = Infinity, s: Strings = t): Row[] {
  const row = (state: Row["state"]) => (f: Result["findings"][number]): Row => ({ state, text: f.summary });
  // Under a healthy result a failing check is a note (a weak WiFi, the pointer speed at the fastest setting; issue #53),
  // never a red cross.
  const bad = r.findings.filter((f) => !f.ok).map(row(r.status === "healthy" ? "info" : "bad"));
  const resolved = r.findings.filter((f) => f.ok && f.before_ok === false).map(row("ok"));
  const ok = r.findings.filter((f) => f.ok && f.before_ok !== false).map(row("ok"));
  const rest = ok.length - maxOk;
  return [...bad, ...resolved, ...ok.slice(0, maxOk), ...(rest > 0 ? [{ state: "ok" as const, text: s.moreOk(rest) }] : [])];
}
/** One line for a past run: what is still wrong, else what it resolved, else its summary. */
export const pastLine = (r: Result) => (r.findings.find((f) => !f.ok) ?? r.findings.find((f) => f.before_ok === false))?.summary ?? r.summary;
/** How a past run ended, for history: stopped by the user, or every change undone later, beat the run's status. */
export function pastOutcome(r: Result): Result["status"] | "stopped" | "undone" {
  if (r.stopped) return "stopped";
  const undone = r.actions.some((a) => a.status === "rolled_back") && !r.actions.some((a) => a.status === "applied");
  // A failed run whose own changes were rolled back (an assistant limit) stays "Not fixed".
  return undone && r.status !== "failed" ? "undone" : r.status;
}
/** History never uses the flagged (amber) or alarm colours: green for fixed, neutral for everything else. */
export const pastState = (r: Result): Row["state"] => (["fixed", "healthy"].includes(pastOutcome(r)) ? "ok" : "past");
/** A change macOS still waits to save (the user's Touch ID or password) shows as waiting, never as done. */
export const actionRows = (r: Result): Row[] =>
  r.actions.filter((a) => a.status === "applied" || a.status === "pending").map((a) => ({ state: a.status === "pending" ? "wait" : "ok", text: a.summary }));
/** Windows printer check, default printer fine: the real printers it could switch to ("Use a different printer"). */
export const printerChoices = (r: Result): string[] =>
  (r.findings.find((f) => f.id === "printer.default")?.evidence as { choices?: string[] } | undefined)?.choices ?? [];
export const stepRows =(steps: string[]): Row[] => steps.map((s) => ({ state: "step", text: s }));
/** A summary short enough for a heading: the rules' healthy line is; an assistant's answer of a few sentences isn't. */
export const shortLine = (s: string) => s.length <= 60 && !/[.!?]\s/.test(s.trim());
