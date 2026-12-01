// Semver order for the update check (no imports, so `node --test` runs version.test.mjs on it directly).
const parse = (v: string) => /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+.*)?$/.exec(v.trim());

/** True when `latest` is a newer version than `running`; false when either isn't a version. */
export function newer(latest: string, running: string): boolean {
  const a = parse(latest), b = parse(running);
  if (!a || !b) return false;
  for (let i = 1; i <= 3; i++) if (+a[i] !== +b[i]) return +a[i] > +b[i];
  // Same X.Y.Z: a release is newer than its pre-release (0.4.0 > 0.4.0-beta).
  if (!a[4] || !b[4]) return !a[4] && !!b[4];
  // shortcut: pre-releases compare as plain strings (beta.10 < beta.9); use numeric parts if releases ever go past .9
  return a[4] > b[4];
}
