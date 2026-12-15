// The app's words, one file per language in ./i18n (en.ts is the source of truth; the others are typed by it, so a
// missing key fails `pnpm check`; adding a language = a new file + a line in `languages`). `t` is reactive: picking
// another language re-renders every text in place. The choice is kept in this webview's storage; until the user
// picks one, the system's language is used when Autoheal has it, else English.
import { en, type Strings } from "./i18n/en";
import { it } from "./i18n/it";
import { de } from "./i18n/de";
import { ru } from "./i18n/ru";
import { answerLang } from "./answerlang";

/** Each language by its own name, as the picker shows it. */
export const languages = {
  en: { name: "English", strings: en },
  it: { name: "Italiano", strings: it },
  de: { name: "Deutsch", strings: de },
  ru: { name: "Русский", strings: ru },
} satisfies Record<string, { name: string; strings: Strings }>;
export type Lang = keyof typeof languages;

const KEY = "autoheal.locale";

/** The first of the system's languages (BCP 47 tags; in the app's webview, the OS display language) Autoheal has. */
export function systemLang(tags: readonly string[] = typeof navigator === "undefined" ? [] : navigator.languages?.length ? navigator.languages : [navigator.language]): Lang {
  for (const tag of tags) {
    const l = (tag ?? "").toLowerCase().split(/[-_]/)[0];
    if (l in languages) return l as Lang;
  }
  return "en";
}

function saved(): Lang | null {
  try {
    const l = localStorage.getItem(KEY);
    return l && l in languages ? (l as Lang) : null;
  } catch {
    return null; // private mode: the system's language each time
  }
}

/** `chosen`: the user picked it (Settings or the tour); otherwise it follows the system. */
export const lang = $state({ current: saved() ?? systemLang(), chosen: saved() !== null });
/** A language's texts, with its phone wording (`android`) laid over them on the phones. */
const forOs = (s: Strings): Strings =>
  typeof document !== "undefined" && "phone" in document.documentElement.dataset ? { ...s, ...s.android } : s;
export const t: Strings = $state({ ...forOs(languages[lang.current].strings) });
if (typeof document !== "undefined") document.documentElement.lang = lang.current;

/** Switches every text at once and remembers the choice. */
export function setLang(l: Lang) {
  lang.current = l;
  lang.chosen = true;
  Object.assign(t, forOs(languages[l].strings));
  document.documentElement.lang = l;
  try {
    localStorage.setItem(KEY, l);
  } catch {} // private mode: asked again next time
}

/** The words of an Ask Autoheal answer's own lines and buttons (issue #29): in the language the answer is written in
 *  (`Result.language`) when the app has it, else the app's. Reactive to the app's language like `t`. */
export const answerStrings = (r: { language?: string } | null | undefined): Strings =>
  languages[answerLang(r?.language, lang.current, Object.keys(languages) as Lang[])].strings;

/** The OS's own name (app.html's data-os), for texts that name it. */
export const osName = ({ macos: "macOS", windows: "Windows", linux: "Linux", android: "Android", ios: "iOS" } as Record<string, string>)[
  typeof document === "undefined" ? "" : (document.documentElement.dataset.os ?? "")
] ?? "";

type CatText = { label: string; hint: string; working: string; fixed: string; stuck: string };
/** Texts for any category, including ones only background checks flag: generic ones for unknown categories. */
export const catText = (c: string, s: Strings = t): CatText =>
  (s.categories as Record<string, CatText>)[c] ?? { label: c[0].toUpperCase() + c.slice(1), ...s.otherCategory };
