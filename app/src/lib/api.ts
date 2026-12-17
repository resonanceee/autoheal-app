// Engine access. Inside Tauri it goes through the Rust commands (named pipe to the service);
// in a plain browser, or in a dev build when the service isn't reachable, it uses ./mock.
import { getVersion } from "@tauri-apps/api/app";
import { invoke, Channel } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { openPath, openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { runsCode } from "./opensafe";
import * as mock from "./mock";
import { t } from "./strings.svelte";
import type { A11yStatus } from "./a11yguide";
export type { A11yStatus };

// Mirrors the result JSON contract in docs/DESIGN.md.
export type Status = "fixed" | "not_your_fault" | "needs_user" | "needs_reboot" | "failed" | "healthy";
export type Known = "internet" | "slow" | "audio" | "printer" | "pointer" | "bluetooth" | "freeform";
/** Plus any category the service flags in the background (driver, camera, …): those only ever run `fix`. */
export type Category = Known | (string & {});
/** In a fix result: the state after the repair; `before_ok: false` = this check failed before it (resolved when `ok`). */
export interface Finding { id: string; layer: string; ok: boolean; summary: string; evidence?: unknown; before_ok?: boolean }
export interface Action { fix: string; status: "applied" | "failed" | "rolled_back" | "skipped" | "pending"; journal_id?: string; summary: string }
/** `options`: a choice (installed printers): the answer is one of them. A `confirm_*` kind (confirm_action: any fix
 *  Autoheal offers) is a yes/no offer whose `prompt` is the one line shown. */
/** File recovery in the chat: `finds` (shown with a preview; `choose_found`: the answer is one's id, `confirm_action`:
 *  the one find), `more` not shown (the recovery screen has them, searching `query`); `confirm_fda`: the query to search
 *  once Full Disk Access is there. */
export interface NeedsUser {
  kind: string; prompt: string; ssid?: string; options?: string[]; query?: string; finds?: Found[]; more?: number; router?: { app: string; page: string };
  /** `choose_trash` (issue #48): the big files to pick from, the disk's free and total bytes, where "Copy first" can
   *  copy to; `copied`: they are copied already, only the move is left. The answer: `trash:<ids>`, `copy:<ids>|<folder>`
   *  or `keep`. */
  files?: BigFile[]; free?: number; size?: number; destinations?: Destination[]; copied?: boolean;
}
export interface BigFile { id: string; name: string; from: string; size: number; when?: string | null; video?: boolean }
export interface Destination { name: string; path: string; kind: "drive" | "icloud" }
export interface Result {
  run_id: string;
  category: Category;
  status: Status;
  summary: string;
  root_cause?: string | null;
  findings: Finding[];
  actions: Action[];
  needs_user: NeedsUser | null;
  steps_for_user: string[];
  /** Healthy: steps for when it still doesn't work (shown folded under the short summary); missing: none. */
  tips?: string[];
  /** The user stopped it and its changes were put back (missing: not stopped). */
  stopped?: boolean;
  /** The steps are the user's because the OS lets no app do them (a security limit); missing: false. */
  os_limit?: boolean;
  /** The long explanation (cause, what was checked): only in History and the saved report, never on the result. */
  details?: string;
  /** Why the steps are the user's; "os_forbids" goes with `os_limit`. */
  steps_reason?: "physical" | "credentials" | "user_choice" | "os_forbids" | "no_tool";
  /** The language the answer is written in (en, it... or other; issue #29): its lines and buttons use it. Missing: the app's. */
  language?: string;
  /** The user ordered something done ("close Teams"), not a problem fixed: the chat thanks instead of "It works now".
   *  Missing: a problem. */
  order?: boolean;
  /** A check's result whose steps Ask Autoheal does itself on this computer (service `assistable`): "Let Autoheal do it". */
  assist?: boolean;
  /** The answer asks for a photo (issue #46): the chat offers "Add photo" under it. */
  photo?: boolean;
}
/** `pct` is absent for open-ended (AI) runs. */
export interface Progress { step: string; pct?: number }
/** `escalate` + `run_id`: "Still not working" on that earlier result (the assistant starts from it).
 *  `conversation_id`: an Ask Autoheal conversation; follow-ups continue it. */
export interface RunParams {
  category: Category;
  text?: string;
  answer?: Record<string, string>;
  escalate?: boolean;
  run_id?: string;
  conversation_id?: string;
  /** With `run_id`: "Let Autoheal do it" on that result; Ask Autoheal starts with its own offer for it. */
  assist?: boolean;
  /** Photos sent with this message (photos.ts `shrink`: JPEG data URLs, at most 3). Only this message carries them. */
  images?: string[];
}
export type TrayState = "ok" | "fixing" | "problem";
/** A problem the service noticed in the background (`status.flagged`, `flagged` events), keyed by category + root_cause.
 *  A main category's row turns yellow; any other category gets a temporary row with `title`.
 *  `maybe_deliberate`: the state may be the user's choice (WiFi switched off), so it reads as a possible problem. */
export interface Flag { category: Category; root_cause: string; title: string; summary: string; run_id?: string | null; maybe_deliberate?: boolean }
export type ServiceEvent =
  | { event: "auto_fixed"; result: Result }
  | ({ event: "flagged" } & Flag)
  | { event: "cleared"; category: Category; root_cause?: string }
  | PhoneLinkEvent
  | { event: "phone_link_closed"; id: string }
  | { event: "watch"; watch: WatchState }
  | { event: "watch_done"; result: Result };
/** The connection watch running in the service (issue #45): `summary` is the line the app shows. */
export interface WatchState { running: true; minutes: number; drops: number; summary: string }
/** Ends the connection watch now; its report (what it saw so far) comes as a `watch_done` event. */
export const watchStop = (): Promise<unknown> => (useMock ? Promise.resolve() : invoke("watch_stop").catch(console.error));
/** A phone signed in to this computer's account asks for a check (issue #42, the service's link.rs). */
export type PhoneLinkEvent = { event: "phone_link"; id: string; platform: "ios" | "android"; model?: string };
/** The service's phone check: a rules result with `phone`: none (nothing plugged in), seen (there, not readable yet:
 *  locked, not trusted, not allowed) or read. */
export type PhoneResult = Result & { phone: "none" | "seen" | "read" };
export const phoneCheck = (): Promise<PhoneResult> => (useMock ? mock.phoneCheck() : invoke("phone_check"));
export type LinkState = "opened" | "phone_seen" | "checking" | "done" | "failed";
/** `{error: "closed"}`: the phone gave up or the request expired. */
export const linkReport = (report: { id: string; state: LinkState; summary?: string; findings?: string[] }): Promise<{ ok?: true; error?: string }> =>
  (useMock ? mock.linkReport(report) : invoke("link_report", { report }));

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
// VITE_AUTOHEAL_MOCK=1: a debug phone build answers from the mock (layout screenshots without an account).
let useMock = !inTauri || import.meta.env.VITE_AUTOHEAL_MOCK === "1";
export const isMock = () => useMock;

/** Called first: decides pipe vs mock. Throws if the service is unreachable in a release build. `categories`: what the
 *  service's engine has rules for on this OS (the GUI shows exactly those rows); missing from older services. */
/** The signed-in Ask Autoheal account; `used`: its own questions; `resets`: the next reset of `used` (YYYY-MM-DD);
 *  `computer_used`: this computer's questions, only when more than `used` (they limit every account on it);
 *  `upgrade_url`: only when an upgrade can be bought. */
export interface Account { email: string; plan: "free"; used: number; limit: number; resets: string; computer_used?: number; upgrade_url?: string }
/** `assistant`: "ready", or why Ask Autoheal can't run: "not_set_up" | "offline" | "unreachable" | "limit_reached" | "paused" |
 *  "sign_in_required" (older services: "invite_required" | "code_disabled"). `account`: null or missing = not signed in. */
export interface ServiceStatus { online: boolean; watch?: WatchState | null; assistant?: string; flagged?: Flag[]; categories?: string[]; test_build?: boolean; limit?: { summary: string }; account?: Account | null }
export async function status(): Promise<ServiceStatus> {
  if (useMock) return mock.status();
  try {
    return await invoke("status");
  } catch (e) {
    if (!import.meta.env.DEV) throw e;
    useMock = true;
    return mock.status();
  }
}

export async function run(params: RunParams, onProgress: (p: Progress) => void): Promise<Result> {
  if (useMock) return mock.run(params, onProgress).finally(ended);
  const ch = new Channel<Progress>();
  ch.onmessage = onProgress;
  return invoke<Result>("run", { params, onProgress: ch }).finally(ended);
}

/** When the last run or Undo ended: lib.rs brings the window back after one (`front`), which is no return from the
 *  tray (startpage.ts `stays`). */
let endedAt = 0;
const ended = () => (endedAt = Date.now());
export const sinceRun = () => Date.now() - endedAt;

/** Which window material lib.rs applied: mica | acrylic | vibrancy | none (a browser has none). */
export const windowEffect = (): Promise<string> => (inTauri ? invoke<string>("window_effect") : Promise.resolve("none"));

/** Speech to text on this computer (stt.rs); none in a browser. Errors reject with a short code (no_mic, mic_denied,
 *  offline, download, failed). `sttModel` fetches the model the first time, reporting `{done, total}` bytes. */
/** False in a browser and on a CPU whisper.cpp's build can't run on (stt_available): no mic button then. */
export const sttAvailable = (): Promise<boolean> => (inTauri ? invoke<boolean>("stt_available").catch(() => false) : Promise.resolve(false));
export function sttModel(onProgress: (p: { done: number; total: number }) => void): Promise<void> {
  const ch = new Channel<{ done: number; total: number }>();
  ch.onmessage = onProgress;
  return invoke("stt_model", { onProgress: ch });
}
export const sttStart = (): Promise<void> => invoke("stt_start");
/** Stops and returns the text ("": nothing heard) in the language spoken (en/it/de/ru, `lang` of the reply); `lang` is the app's language, a tie-breaker. */
export const sttStop = (lang: string): Promise<{ text: string; lang: string }> => invoke("stt_stop", { lang });

/** The native window's light/dark (null: the system's); the material behind the page follows it. */
export const setWindowTheme = (theme: "light" | "dark" | null): Promise<void> =>
  inTauri ? getCurrentWindow().setTheme(theme).catch(console.error) : Promise.resolve();

/** The service forgets every Ask Autoheal conversation of this session ("New chat", window closed). The mock has none. */
export const forgetChats = (): Promise<void> => (useMock ? Promise.resolve() : invoke<void>("forget_chats").catch(console.error));

/** A possible problem the user dismissed for good (Settings lists it with "Show again"). */
export interface Dismissed { category: Category; root_cause: string; title: string }
/** Per-user preferences the service keeps. `auto_brightness`: background checks may point out a very dark screen
 *  (default off; then the service brightens it by itself for that user). `dismissed`: missing from a service that can't hide flags.
 *  `warn_bluetooth`: Bluetooth switched off is flagged (default off); missing from an older service. */
export interface Prefs { auto_brightness: boolean; dismissed?: Dismissed[]; share_chats?: boolean; warn_bluetooth?: boolean; baseline?: Choice[] | null }
/** Issue #53: the user's answer for a possibly deliberate state (the first scan's "On purpose?", a flag's keep), or
 *  "policy" for one the organisation set. `at`: unix seconds. Missing from an older service (`dismissed` instead). */
export interface Choice { category: Category; root_cause: string; title: string; decision: "keep" | "fixed" | "policy"; at: number }

/** Beta: a click in Ask Autoheal only the app sees, for the shared conversation (the service drops it when sharing
 *  is off). Best effort, never awaited. */
export type ChatClick = "details" | "done" | "chip" | "still_not_working" | "tell_autoheal";
export const chatClick = (conversationId: string | undefined, action: ChatClick, label?: string): void => {
  if (useMock || !conversationId) return;
  invoke("chat_event", { conversationId, action, label: label ?? null }).catch(() => {});
};
/** null: no service that keeps preferences (an older one, or none): the tour and Settings leave them out. */
export const getPrefs = (): Promise<Prefs | null> =>
  (useMock ? mock.prefs() : invoke<Prefs>("prefs")).catch(() => null);
/** Resolves to the preferences now in force, or rejects when the service didn't take them. */
export const setPrefs = (set: Partial<Prefs>): Promise<Prefs> => (useMock ? mock.prefs(set) : invoke<Prefs>("prefs", { set }));
/** Hides a background flag from this user (`again`: shows it again); resolves to the preferences now in force. */
export const dismiss = (f: { category: Category; root_cause: string }, again = false): Promise<Prefs> =>
  useMock ? mock.dismiss(f, again) : invoke<Prefs>("dismiss", { category: f.category, rootCause: f.root_cause, again });

/** Records the user's answer for a possibly deliberate state ("reset": asked again at the next scan); resolves to the
 *  preferences now in force. */
export const choose = (f: { category: Category; root_cause: string }, decision: "keep" | "fixed" | "reset"): Promise<Prefs> =>
  useMock ? mock.choose(f, decision) : invoke<Prefs>("choose", { category: f.category, rootCause: f.root_cause, decision });

/** Windows tour: keep the tray icon next to the clock. Resolves true only when Windows took the setting.
 *  The mock says yes, unless `?tray=fail`. */
export const promoteTray = (): Promise<boolean> =>
  inTauri ? invoke<boolean>("tray_promote").catch(() => false)
  : new Promise((r) => setTimeout(() => r(new URLSearchParams(location.search).get("tray") !== "fail"), 400));
/** Linux tour: the desktop (XDG_CURRENT_DESKTOP) and whether a tray host is running (null: unknown).
 *  The mock reads `?desktop=KDE&sni=0` (default GNOME with a tray host). */
export interface TrayHost { desktop: string; watcher: boolean | null }
export const trayHost = (): Promise<TrayHost | null> => {
  if (inTauri) return invoke<TrayHost | null>("tray_host").catch(() => null);
  const q = new URLSearchParams(location.search);
  return Promise.resolve({ desktop: q.get("desktop") ?? "GNOME", watcher: q.get("sni") !== "0" });
};
export const declineTray = () => (inTauri ? invoke("tray_decline").catch(console.error) : Promise.resolve());

/** The window was closed (hidden to the tray); for the chat that counts as closing the app. */
export function onWindowClosed(cb: () => void) {
  if (inTauri) listen("window-closed", () => cb());
}

/** Stops waiting for the running fix; the pending `run` then rejects. */
export const cancel = () => (useMock ? mock.cancel() : invoke("cancel").catch(console.error));

/** `language`: the answer's (`Result.language`), so the result comes back in it, as the answer was (issue #29). */
export const rollback =(runId: string, language?: string): Promise<Result> =>
  (useMock ? mock.rollback(runId) : invoke<Result>("rollback", { runId, language: language ?? null })).finally(ended);

/** What "Report a problem" is about: runs (their saved reports), and in Ask Autoheal its conversation and what the user wrote. */
export interface ReportAbout { runIds: string[]; conversationId?: string; messages?: string[] }
/** `send` false: the exact JSON the service would send (shown to the user first); true: sent, `{id}` or `{error}`. */
export const reportProblem = (about: ReportAbout, comment: string, send: boolean): Promise<Record<string, unknown>> =>
  useMock
    ? mock.reportProblem(about, comment, send)
    : invoke("report_problem", { runIds: about.runIds, conversationId: about.conversationId ?? null, messages: about.messages ?? [], comment, send });
export const history = (): Promise<Result[]> => (useMock ? mock.history() : invoke("history"));

/** Once per machine, read-only (service `first_scan`): the result of the first look at every category, or null when
 *  it already ran (an older service without it rejects). */
export const firstScan = (): Promise<Result | null> =>
  useMock ? mock.firstScan() : invoke<Result | { skipped: true }>("first_scan").then((r) => ("run_id" in r ? r : null));

/** macOS's Accessibility permission, which the `ui` tool needs before it may operate System Settings. The mock says
 *  macOS 15 without it, unless `?a11y_macos=12`, `?a11y_trusted=1` or `?a11y_needed=0`. */
export const a11yStatus = (): Promise<A11yStatus> => {
  if (!useMock) return invoke<A11yStatus>("a11y_status");
  const q = new URLSearchParams(location.search);
  return Promise.resolve({ needed: q.get("a11y_needed") !== "0", trusted: q.get("a11y_trusted") === "1", macos_major: Number(q.get("a11y_macos") ?? 15) });
};
/** Opens Accessibility in System Settings (System Preferences before macOS 13; lib.rs picks the address). */
export const a11yOpenPrivacy = (): Promise<void> => (useMock ? Promise.resolve() : invoke("a11y_open_privacy"));
/** Restarts Autoheal (some macOS versions apply the permission only to a newly started app). */
export const relaunch = (): Promise<void> => (useMock ? Promise.resolve() : invoke("relaunch"));
/** Logs into the router page with the password typed in Autoheal's window; it never goes to the service. */
export const routerLogin = (app: string, page: string, secret: string): Promise<{ ok: boolean; logged_in: boolean; error?: string }> =>
  useMock ? Promise.resolve({ ok: true, logged_in: secret.length > 0 }) : invoke("router_login", { app, page, secret });

/** Mock never restarts the machine it runs on. */
export const restart = (): Promise<void> => (useMock ? Promise.resolve() : invoke("restart"));

/** The report as lib.rs renders it into a PDF (report.rs `Doc`): every text already in the user's language. */
export interface ReportDoc {
  lang: string;
  title: string;
  date: string;
  tone: "ok" | "look" | "past";
  outcome: string;
  summary: string;
  facts: [string, string][];
  /** Labels for the computer's name and its OS; lib.rs fills in the values. */
  device: [string, string];
  id: string;
  sections: { title: string; rows: { state: string; text: string }[] }[];
}

/** Saves `name`.pdf plus the raw result as `name`.json into Downloads; returns the PDF's full path. A browser has no
 *  PDF renderer: it downloads the .json only and returns the PDF's would-be name, so the saved line still shows. */
export async function saveReport(name: string, doc: ReportDoc, json: string): Promise<string> {
  if (inTauri) return invoke("save_report", { name, doc, json });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([json], { type: "application/json" }));
  a.download = name + ".json";
  a.click();
  URL.revokeObjectURL(a.href);
  return name + ".pdf";
}

/** Opens the file manager with the file selected (Explorer, Finder; Linux: FileManager1 ShowItems, else the folder). */
export const revealFile = (path: string): Promise<void> => (inTauri ? revealItemInDir(path) : Promise.resolve());
/** Opens a file in its default app; programs, installers and disk images are only shown in their folder (opensafe.ts). */
export const openFile = (path: string): Promise<void> => (!inTauri ? Promise.resolve() : runsCode(path) ? revealItemInDir(path) : openPath(path));
/** "Copy first" to a folder of the user's choice: the system's folder picker (null: cancelled). */
export const pickFolder = (): Promise<string | null> => (inTauri ? openDialog({ directory: true, multiple: false }) : Promise.resolve(mock.pickedFolder()));

// Recover a deleted file (Windows, macOS, Linux): the service's recover_search / recover_restore.
export type RecoverFolder = "desktop" | "documents" | "downloads" | "pictures";
export interface Found {
  id: string;
  name: string;
  /** The folder it was deleted from. */
  from: string;
  /** trash: the macOS/Linux Trash; time_machine: a macOS local snapshot or backup; snapshot: Linux Snapper/Timeshift. */
  source: "recycle_bin" | "restore_point" | "file_history" | "dropbox_cache" | "trash" | "time_machine" | "snapshot";
  /** UTC: restore point / snapshot / backup time, deletion time, File History version or cache file time. */
  when: string;
  /** A folder: `size` is the total of its `files`. */
  kind: "file" | "folder";
  files?: number;
  size: number;
}
export interface RecoverSearch {
  /** Newest first. */
  results: Found[];
  /** The drive the searched folder is on. */
  disk: "ssd" | "hdd" | "unknown";
  drive: string;
  onedrive: boolean;
  /** A work or school OneDrive. */
  onedrive_business: boolean;
  google_drive: boolean;
  dropbox: boolean;
  /** unreachable: set up, but its drive or share isn't connected. */
  file_history: "on" | "off" | "unreachable";
  restore_points: number;
  /** A time or size budget cut the search short. */
  truncated: boolean;
  /** macOS: false = the service lacks Full Disk Access (no Trash, Desktop, Documents or Time Machine). */
  full_disk_access?: boolean;
  /** macOS. unreachable: set up, but its disk isn't connected. */
  time_machine?: "on" | "off" | "unreachable";
  /** macOS: iCloud Drive is in use. */
  icloud?: boolean;
}
/** A find before it is restored, read-only: a folder's first items (`more`: how many else), an image, a text's first
 *  lines, a PDF (base64, shown by a web view that can: WebView2); "none": only its name, size, date and place. */
export type RecoverPreview =
  | { kind: "folder"; items: { name: string; folder: boolean }[]; more: number }
  | { kind: "image"; mime: string; data: string }
  | { kind: "text"; text: string }
  | { kind: "pdf"; data: string }
  | { kind: "none" };
export const recoverPreview = (id: string): Promise<RecoverPreview> => (useMock ? mock.recoverPreview(id) : invoke("recover_preview", { id }));
/** Up to ~60 s; `cancel()` stops it (the promise then rejects). Errors are the service's translated text. */
export const recoverSearch = (query: string, folder?: RecoverFolder): Promise<RecoverSearch> =>
  useMock ? mock.recoverSearch(query, folder) : invoke("recover_search", { query, folder });
/** Copies the file or folder to Desktop\Recovered by Autoheal; `rollback(run_id)` deletes only that copy. A folder
 *  reports progress ("Copied 12 of 340 files"); `cancel()` stops it and the service removes the partial copy. */
export async function recoverRestore(id: string, onProgress: (p: Progress) => void = () => {}): Promise<{ path: string; run_id: string }> {
  if (useMock) return mock.recoverRestore(id, onProgress);
  const ch = new Channel<Progress>();
  ch.onmessage = onProgress;
  return invoke("recover_restore", { id, onProgress: ch });
}
/** An earlier copy of a folder: a restore point, Time Machine, a Linux snapshot (`when`: its time, UTC) or File History. */
export interface RecoverPoint { source: "restore_point" | "file_history" | "time_machine" | "snapshot"; when?: string }
export type RecoverPoints = { points: RecoverPoint[] } & Pick<RecoverSearch, "file_history" | "full_disk_access" | "time_machine">;
/** Newest first, File History last. */
export const recoverPoints = (folder?: RecoverFolder): Promise<RecoverPoints> =>
  useMock ? mock.recoverPoints(folder) : invoke("recover_points", { folder });
/** The top-level files and folders that copy had and the folder doesn't now; ids restore with `recoverRestore`.
 *  Up to ~45 s; `cancel()` stops it. */
export const recoverMissing = (folder: RecoverFolder | undefined, point: RecoverPoint): Promise<{ results: Found[]; truncated: boolean }> =>
  useMock ? mock.recoverMissing(folder, point) : invoke("recover_missing", { folder, source: point.source, when: point.when });
export const openFileHistory = (): Promise<void> => (inTauri ? invoke("open_file_history") : Promise.resolve());
/** macOS System Settings panes (reject elsewhere). */
export const openTimeMachine = (): Promise<void> => (inTauri ? invoke("open_time_machine") : Promise.resolve());
export const openFullDiskAccess = (): Promise<void> => (inTauri ? invoke("open_full_disk_access") : Promise.resolve());

/** Every web page the app opens. capabilities/default.json allows only these hosts: change both together. */
export const LINKS = {
  // No documented direct link to the recycle bin; this one works for personal and work or school accounts.
  onedrive: "https://onedrive.com/",
  google_drive: "https://drive.google.com/drive/trash",
  dropbox: "https://www.dropbox.com/deleted_files",
  icloud: "https://www.icloud.com/iclouddrive",
  // Settings' "Source code" (AGPL): the public repository. Empty = no button.
  source: "https://github.com/resonanceee/autoheal-app",
} as const;
export const openLink = (key: keyof typeof LINKS): Promise<void> =>
  inTauri ? openUrl(LINKS[key]) : Promise.resolve(void window.open(LINKS[key], "_blank", "noopener"));

/** Ask Autoheal sign-in, done in the system browser on api.autoheal.app (Apple, GitHub, Google or an email code; the
 *  invite code is asked there). `lang`: the app's language, so the pages match. Then `signInPoll(flow)` every 2 s. */
export const signIn = (lang: string): Promise<{ flow: string; url: string } | { error: string }> =>
  useMock ? mock.signIn() : invoke("sign_in", { lang });
/** `error` ("unreachable") is transient: keep polling. */
export const signInPoll = (flow: string): Promise<{ status: "pending" | "done" | "expired" } | { error: string }> =>
  useMock ? mock.signInPoll() : invoke("sign_in_poll", { flow });
/** The iPhone: the emailed code inside the app (no browser), for the flow `signIn` started; then `signInPoll` is not
 *  needed, `signInCode` signs in. Errors: the proxy's codes (bad_code, code_expired, too_many, limit...). */
export const signInEmail = (flow: string, email: string): Promise<{ ok: true } | { error: string }> => invoke("sign_in_email", { flow, email });
export const signInCode = (flow: string, code: string): Promise<{ status: string } | { error: string }> => invoke("sign_in_code", { flow, code });
/** The iPhone: `url` (the sign-in page with `via`) in the app's own browser sheet (ASWebAuthenticationSession), not
 *  Safari. Resolves when it closes: the callback URL once the page handed back, null when the user closed it. */
export const authSession = (url: string): Promise<string | null> => (useMock ? Promise.resolve(null) : invoke("auth_session", { url }));
/** The phone to computer link (issue #42). */
export const linkStart = (): Promise<{ id: string; expires_in?: number }> => (useMock ? mock.linkStart() : invoke("link_start"));
export const linkState = (id: string): Promise<{ state: string; summary?: string; findings?: string[] }> =>
  useMock ? mock.linkState() : invoke("link_state", { id });
/** The phone gave up: the request closes, and the computer's view with it. */
export const linkCancel = (id: string): Promise<unknown> => (useMock ? mock.linkCancel(id) : invoke("link_cancel", { id }));
export const usbState = (): Promise<{ connected: boolean | null; configured?: boolean }> => invoke("usb_state");
export const signOut = (): Promise<{ ok: true }> => (useMock ? mock.signOut() : invoke("sign_out"));
/** Deletes the account, its sessions and its email address for good. */
export const deleteAccount = (): Promise<{ ok?: true; error?: string }> => (useMock ? mock.deleteAccount() : invoke("delete_account"));
/** The sign-in page or `upgrade_url` in the system browser (capabilities/default.json allows them). The mock's are fake. */
export const openAccountPage = (url: string): Promise<void> => (useMock ? Promise.resolve() : openUrl(url));

/** The running app's version (tauri.conf.json, or the installer build's override); "" outside Tauri. */
export const appVersion = (): Promise<string> => (inTauri ? getVersion() : Promise.resolve(""));

/** Where updates are announced: per OS the latest `version`, the oldest still allowed (`min`) and the download page.
 *  A plain GET: no cookies, no referrer, nothing about this computer. */
export const DOWNLOAD = "https://autoheal.app/download/";
export const PRIVACY = "https://autoheal.app/privacy/";
export interface Release { version: string; min?: string; url: string }
export async function latestRelease(os: string): Promise<Release | null> {
  if (!inTauri) return null;
  const v = (await invoke<Record<string, any>>("version_info"))?.[os];
  if (typeof v?.version !== "string") return null;
  // Only our own site is ever opened (capabilities/default.json allows https://autoheal.app/* too).
  const url = typeof v.url === "string" && v.url.startsWith("https://autoheal.app/") ? v.url : DOWNLOAD;
  return { version: v.version, min: typeof v.min === "string" ? v.min : undefined, url };
}
/** "Update now": installs the newest version, checked against the release key, and starts the app again (update.rs).
 *  Settles only when it couldn't. */
export const updateNow = (): Promise<void> => (inTauri ? invoke<void>("update_now") : Promise.reject("not in the app"));
export const openDownload =(url: string): Promise<void> => (inTauri ? openUrl(url) : Promise.resolve(void window.open(url, "_blank", "noopener")));

/** The user's language: lib.rs sends it with every request and the event subscription, so the service answers in it
 *  (results, progress, flags, notifications). The mock answers in English. */
export const setLocale = (locale: string): Promise<void> => (inTauri ? invoke<void>("set_locale", { locale }).catch(console.error) : Promise.resolve());

/** `problems`: how many flags are up (the tooltip counts them); `maybe`: each may be the user's choice. With reduced
 *  motion the "fixing" dot keeps its ring still. `update`: a newer version adds "Update Autoheal" to the menu; a
 *  required one also turns the dot amber and says so in the tooltip (Linux shows no tooltip, issue #60). */
export function setTray(state: TrayState, problems: number, maybe: boolean, update: "" | "available" | "required" = "") {
  if (!inTauri) return;
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const tooltip = update === "required" ? t.notifyUpdateTitle : t.trayTip(state, problems, maybe);
  if (update === "required" && state === "ok") state = "problem";
  invoke("set_tray", { state, tooltip, labels: [t.tray.open, t.tray.fix, t.tray.quit], update: update && t.tray.update, still }).catch(console.error);
}

/** Left click on the tray icon (lib.rs has shown the window by then). */
const trayOpenListeners = new Set<() => void>();
export function onTrayOpen(cb: () => void) {
  trayOpenListeners.add(cb);
  if (inTauri) listen("tray-open", () => cb());
}
export const simulateTrayOpen = () => trayOpenListeners.forEach((cb) => cb());

/** The window back after it was hidden to the tray or minimized (from the tray, the dot, the taskbar or Dock, opening
 *  Autoheal again); a mere switch back from another app doesn't count. Windows' webview stays "visible" while hidden or
 *  minimized, hence the window's own events too. */
export function onWindowBack(cb: () => void) {
  let away = false;
  const leave = () => (away = true);
  const back = () => away && ((away = false), cb());
  document.addEventListener("visibilitychange", () => (document.hidden ? leave() : back()));
  if (!inTauri) return;
  const w = getCurrentWindow();
  listen("window-closed", leave);
  w.onResized(() => !away && w.isMinimized().then((m) => m && leave(), () => {}));
  w.onFocusChanged((e) => e.payload && back());
}

export async function notify(title: string, body: string) {
  // Android: the webview has no Notification API (the plugin's permission check reads it) and v1 sends none.
  if (!inTauri || "phone" in document.documentElement.dataset) return;
  if (!(await isPermissionGranted()) && (await requestPermission()) !== "granted") return;
  sendNotification({ title, body });
}

export function onTrayFix(cb: (category: Category) => void) {
  if (inTauri) listen<Category>("tray-fix", (e) => cb(e.payload));
}

// Background events from the service: auto_fixed, flagged, cleared (DESIGN.md "IPC details").
const serviceListeners = new Set<(e: ServiceEvent) => void>();
export function onServiceEvent(cb: (e: ServiceEvent) => void) {
  serviceListeners.add(cb);
  if (inTauri) listen<ServiceEvent>("service-event", (e) => cb(e.payload));
}
const emit = (e: ServiceEvent) => serviceListeners.forEach((cb) => cb(e));
mock.setEmitter(emit); // mock scenarios that change over time (flags clearing)
export const simulateServiceEvent = () => emit({ event: "auto_fixed", result: mock.backgroundFix() });
export const simulateFlag = () => {
  const f = mock.newFlag();
  if (f) emit({ event: "flagged", ...f });
};
