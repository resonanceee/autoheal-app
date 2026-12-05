// How a find of file recovery reads (Recover.svelte's list and Ask Autoheal's finds): where and when, and its size.
import type { Found } from "./api";
import { t } from "./strings.svelte";

/** "28 Nov, 14:00" (the year only when not this one); Dropbox's cache time is only a day. */
export function whenText(f: { when: string; source: string }) {
  const d = new Date(f.when);
  return d.toLocaleString(t.locale, {
    day: "numeric",
    month: "short",
    ...(d.getFullYear() !== new Date().getFullYear() && { year: "numeric" }),
    ...(f.source !== "dropbox_cache" && { hour: "2-digit", minute: "2-digit" }),
  });
}

/** Like Explorer: KB at least, then MB and GB (1024-based). */
export function sizeText(b: number) {
  const i = b < 1024 ** 2 ? 0 : b < 1024 ** 3 ? 1 : 2;
  const n = Math.max(b / 1024 ** (i + 1), i ? 0 : 1);
  return `${n.toLocaleString(t.locale, { maximumFractionDigits: i && n < 10 ? 1 : 0 })} ${t.recover.units[i]}`;
}

/** "Trash · deleted 28 Nov, 14:00 · Folder · 12 files · 3 MB". */
export const metaText = (f: Found) =>
  `${t.recover.source[f.source]?.(whenText(f)) ?? whenText(f)} · ${f.kind === "folder" ? `${t.recover.folder} · ${t.recover.files(f.files ?? 0)} · ` : ""}${sizeText(f.size)}`;
