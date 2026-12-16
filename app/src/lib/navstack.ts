// The window's Back / Forward (issue #56): the screens visited, as a browser keeps pages. A new screen drops what was
// ahead; a transient state (a fix running) is never an entry. Pure, so the page keeps it in one `$state.raw`.

export interface Stack<T> {
  entries: T[];
  /** The entry on screen; -1: none yet. */
  i: number;
}

export const MAX = 50;
export const empty = <T>(): Stack<T> => ({ entries: [], i: -1 });

/** `e` on screen now. `same`: it is the current entry still (only refreshed in place); null: transient, no entry. */
export function push<T>(s: Stack<T>, e: T | null, same: (a: T, b: T) => boolean): Stack<T> {
  if (e === null) return s;
  if (s.i >= 0 && same(s.entries[s.i], e)) return { entries: s.entries.map((o, j) => (j === s.i ? e : o)), i: s.i };
  const entries = [...s.entries.slice(0, s.i + 1), e].slice(-MAX);
  return { entries, i: entries.length - 1 };
}

export const canBack = <T>(s: Stack<T>) => s.i > 0;
export const canForward = <T>(s: Stack<T>) => s.i < s.entries.length - 1;
/** One step; null when there is nothing that way. */
export const back = <T>(s: Stack<T>): Stack<T> | null => (canBack(s) ? { ...s, i: s.i - 1 } : null);
export const forward = <T>(s: Stack<T>): Stack<T> | null => (canForward(s) ? { ...s, i: s.i + 1 } : null);
