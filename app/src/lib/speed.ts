// The Wi-Fi speed check's result (core speed.rs and router.rs): what the internet check run with the `speed` answer
// measured and saw, read from its findings' evidence.
import type { Result } from "./api";
import type { Row } from "./Rows.svelte";
import type { Strings } from "./i18n/en";

/** The answer that asks the internet check to measure the speed too (core `speed::ASK`). */
export const SPEED = "speed";

export interface Speed { down_mbps: number; latency_ms: number; bytes: number }
/** `faster`: the router's own 5 GHz reaches here while this computer is on 2.4 GHz. */
export interface WifiFacts { signal: number; band?: string; channel?: number; crowd?: number; crowded?: boolean; faster: boolean }

const evidence = (r: Result, id: string) => r.findings.find((f) => f.id === id)?.evidence as Record<string, any> | undefined;

/** The measurement; null when this run didn't measure or couldn't. */
export function speedOf(r: Result): Speed | null {
  const e = evidence(r, "speed.result");
  return typeof e?.down_mbps === "number" ? (e as Speed) : null;
}

/** The run measured, or tried to. */
export const measured = (r: Result) => r.findings.some((f) => f.id === "speed.result");

/** Signal, band, channel and how many loud networks share it, as the router check saw them; null when not on Wi-Fi
 *  (or the OS showed nothing: Windows without Location). */
export function wifiOf(r: Result): WifiFacts | null {
  const e = evidence(r, "router.info");
  const w = e?.wifi;
  if (!w || typeof w.signal !== "number") return null;
  return { signal: w.signal, band: w.band ?? undefined, channel: w.channel ?? undefined, crowd: e?.seen?.crowd, crowded: e?.seen?.crowded, faster: !!e?.seen?.faster };
}

/** The one step the Wi-Fi rules give: an advisory's first step comes right after its problem at the head of `tips`
 *  (engine `notes`), and the router check reports the Wi-Fi advisory before double NAT. */
export function adviceOf(r: Result): string | undefined {
  return r.findings.some((f) => !f.ok && f.id.startsWith("wlan.")) ? r.tips?.[1] : undefined;
}

/** The speed card's rows: the rules' one step first, then the numbers (`before`: the last measurement in this session,
 *  for a before/after), then the Wi-Fi as the router check saw it. Labels and values only. */
export function speedRows(r: Result, before: number | null, s: Strings): Row[] {
  const locale = s.locale;
  const num = (v: number, digits = 0) => new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(v);
  const mbps = (v: number) => s.speed.mbps(num(v, v < 10 ? 1 : 0));
  const sp = speedOf(r), w = wifiOf(r), advice = adviceOf(r);
  const out: Row[] = [];
  if (advice) out.push({ state: "step", text: advice });
  if (sp) {
    const now = mbps(sp.down_mbps);
    out.push({ state: "info", text: s.speed.down, end: before == null ? now : `${now} · ${s.speed.before(mbps(before))}` });
    out.push({ state: "info", text: s.speed.latency, end: s.speed.ms(num(sp.latency_ms)) });
  } else if (measured(r)) out.push({ state: "warn", text: s.speed.failed });
  if (w) {
    out.push({ state: w.signal < 40 ? "warn" : "ok", text: s.speed.signal, end: new Intl.NumberFormat(locale, { style: "percent" }).format(w.signal / 100) });
    if (w.band && w.channel != null) out.push({ state: w.faster ? "warn" : "ok", text: s.speed.band, end: s.speed.ghz(num(Number(w.band), 1), w.channel) });
    if (w.crowd != null) out.push({ state: w.crowded ? "warn" : "ok", text: s.speed.crowd, end: num(w.crowd) });
  }
  return out;
}
