// The first scan (service `first_scan`, once per machine, read-only): what it found, and what a "Fix them?" yes runs.
import type { Finding, Result } from "./api";

const of = (f: Finding) => (f.evidence ?? {}) as { category?: string; maybe_deliberate?: boolean };

/** What it found, possible problems (maybe the user's choice) included. */
export const scanFound = (r: Result) => r.findings.filter((f) => !f.ok);

/** What a yes fixes: real problems only. Possible problems (maybe the user's choice) are only shown, never fixed. */
export const scanFixable = (r: Result) => scanFound(r).filter((f) => !of(f).maybe_deliberate && !!of(f).category);

/** The categories a yes runs the usual fix of, in the scan's order, once each. */
export const scanFixes = (r: Result): string[] => [...new Set(scanFixable(r).map((f) => of(f).category!))];
