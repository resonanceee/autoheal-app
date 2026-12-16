// The first scan (service `first_scan`, once per machine, read-only): what it found, and what a "Fix them?" yes runs.
// Issue #53: possibly deliberate states are asked once ("On purpose?" Keep / Fix); policy-set ones are only shown.
import type { Finding, Result } from "./api";

const of = (f: Finding) => (f.evidence ?? {}) as { category?: string; maybe_deliberate?: boolean; policy?: boolean };

/** Everything it found: real problems, possibly deliberate states and policy-set ones. */
export const scanFound = (r: Result) => r.findings.filter((f) => !f.ok);

/** Real problems: neither maybe the user's choice nor set by the organisation. The banner counts these. */
export const scanReal = (r: Result) => scanFound(r).filter((f) => !of(f).maybe_deliberate && !of(f).policy);

/** What a yes fixes: real problems with a category to run. */
export const scanFixable = (r: Result) => scanReal(r).filter((f) => !!of(f).category);

/** The categories a yes runs the usual fix of, in the scan's order, once each. */
export const scanFixes = (r: Result): string[] => [...new Set(scanFixable(r).map((f) => of(f).category!))];

/** Possibly deliberate states to ask about (Keep / Fix); one without a category can't be recorded, so it isn't asked. */
export const scanAsk = (r: Result) => scanFound(r).filter((f) => of(f).maybe_deliberate && !of(f).policy && !!of(f).category);

/** Set by the organisation (policy, MDM, GPO): shown read-only, never asked, never fixed. */
export const scanPolicy = (r: Result) => scanFound(r).filter((f) => !!of(f).policy);

/** The baseline key the service records an answer under: the finding's id is its root cause. */
export const choiceOf = (f: Finding) => ({ category: of(f).category ?? "", root_cause: f.id });
