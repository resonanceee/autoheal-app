<script lang="ts">
  import "@fontsource-variable/inter/wght.css";
  import { onMount, tick, untrack } from "svelte";
  import { fade, slide } from "svelte/transition";
  import * as api from "$lib/api";
  import { save, shortWhen } from "$lib/report";
  import { answerStrings, catText, lang, languages, osName, setLang, t, type Lang } from "$lib/strings.svelte";
  import { look, looks, setLook, type Look } from "$lib/theme.svelte";
  import { iconFor } from "$lib/icons";
  import { newer } from "$lib/version";
  import { updateNotice } from "$lib/updatenotice";
  import { scenarios, settings } from "$lib/mock";
  import { choiceOf, scanAsk, scanFixable, scanFixes, scanFound, scanPolicy, scanReal } from "$lib/firstscan";
  import { needsGuide } from "$lib/a11yguide";
  import { forGood, goesOn } from "$lib/flagrow";
  import { remember, startPage, stays } from "$lib/startpage";
  import { fileName } from "$lib/savedfile";
  import A11yGuide from "$lib/A11yGuide.svelte";
  import FdaGuide from "$lib/FdaGuide.svelte";
  import { Run, checkRows, pastLine, pastOutcome, pastState, printerChoices, shortLine, stepRows } from "$lib/run.svelte";
  import Lamp from "$lib/Lamp.svelte";
  import StatusDot from "$lib/StatusDot.svelte";
  import Icon from "$lib/Icon.svelte";
  import Rows from "$lib/Rows.svelte";
  import History from "$lib/History.svelte";
  import Tips from "$lib/Tips.svelte";
  import Changes from "$lib/Changes.svelte";
  import Chat, { type Turn } from "$lib/Chat.svelte";
  import Tour from "$lib/Tour.svelte";
  import Logo from "$lib/Logo.svelte";
  import HelperSetup from "$lib/HelperSetup.svelte";
  import SignIn from "$lib/SignIn.svelte";
  import { consent } from "$lib/consent.svelte";
  import { DESKTOP_PHONE_CHECK, nudge } from "$lib/nudge";
  import LinkCheck from "$lib/LinkCheck.svelte";
  import SignInDialog from "$lib/SignInDialog.svelte";
  import ReportDialog from "$lib/ReportDialog.svelte";
  import { chatReport } from "$lib/reportabout";
  import Recover from "$lib/Recover.svelte";
  import { SPEED, measured, speedOf, speedRows } from "$lib/speed";
  import Demo, { examples as demoExamples, setup as demoSetup, variant as demoVariant } from "$lib/Demo.svelte";
  import PhoneSetup from "$lib/PhoneSetup.svelte";
  import PhoneCheck from "$lib/PhoneCheck.svelte";
  import { invoke, type PluginListener } from "@tauri-apps/api/core";
  import { onBackButtonPress } from "@tauri-apps/api/app";
  import * as navstack from "$lib/navstack";
  import { demoRecover } from "$lib/demo-content";

  type Nav = "fix" | "chat" | "past" | "settings";
  // The phones: their own rows (crates/android), a phone layout (bottom bar); Android's setup (PhoneSetup).
  const android = document.documentElement.dataset.os === "android";
  const ios = document.documentElement.dataset.os === "ios";
  const phone = android || ios;
  type Tile = "internet" | "slow" | "audio" | "printer" | "pointer" | "bluetooth" | "hogs" | "storage" | "battery" | "computer";
  const allTiles: readonly Tile[] = android ? ["internet", "hogs", "storage"] : ios ? ["internet", "storage", "battery", ...(DESKTOP_PHONE_CHECK ? (["computer"] as const) : [])] : ["internet", "slow", "audio", "printer", "pointer", "bluetooth"];
  const PHONE_KEY = "autoheal.phoneOffer";
  // The home screen's one-time offer to set up "Do it for me", while it is off and not declined.
  let phoneOffer = $state(false);
  /** Android hides the accessibility switch of an app from outside the Play Store until "Allow restricted settings". */
  let restricted = $state(false);
  /** The offer's second stage: the disclosure and the way to Android's switch. */
  let phoneSteps = $state(false);
  /** The phone to computer link's sheet (LinkCheck.svelte). */
  let linkOpen = $state(false);
  function checkPhone() {
    if (!android) return;
    try {
      if (localStorage.getItem(PHONE_KEY) === "no") return void (phoneOffer = false);
    } catch {}
    invoke<{ helper: boolean; restricted: boolean }>("phone_setup").then((s) => ((phoneOffer = !s.helper), (restricted = s.restricted)), () => {});
  }
  /** One of Android's own screens (the Kotlin plugin): coming back re-checks (`shown`). */
  const phoneOpen = (target: string) => invoke("phone_open", { target }).catch(console.error);
  // Linux: the assistant is new there, so Ask Autoheal and "Still not working" only show while the service says it can
  // run (`status.online`: key set up, internet up) rather than shown and then refused. Never used to pick rows.
  const linux = document.documentElement.dataset.os === "linux";
  // Rows: the main categories the service supports (`status.categories`), in this fixed order, so their number keys
  // 1-N never change. Until the service answers (or an older one without the field): Linux internet only, else all.
  let tiles = $state<readonly Tile[]>(linux ? ["internet"] : allTiles);
  const LONG_RUN_MS = 30_000;
  // The website's demo (lib/Demo.svelte): no tour; the rows and the result's buttons work, and with no visitor it plays
  // itself. Whatever would leave the scripted fixes (sidebar, chat, saving a file) is out; Recover searches made-up files.
  const demo = import.meta.env.VITE_AUTOHEAL_DEMO === "1";
  // Recover a deleted file: the service has it on Windows, macOS and Linux (not the phones); the website demo's made-up files are Windows ones.
  const recoverTile = (!demo && !phone) || document.documentElement.dataset.os === "windows";
  // Check a phone over USB (PhoneCheck.svelte): macOS and Windows. `link`: a phone signed in to the same account asked
  // for it (the service's link.rs); `gone`: that request is no longer open.
  const phoneTile = !demo && !phone && !linux;
  let phoneView = $state<{ link?: api.PhoneLinkEvent; gone?: boolean } | null>(null);
  if (demo) demoSetup();

  // The website demo's variant B opens on Ask Autoheal (issue #32).
  let nav = $state<Nav>(demoVariant() === "b" ? "chat" : "fix");
  /** The History entry a result's "Details" link opens (its run_id); null: History as usual. */
  let pastFocus = $state<string | null>(null);
  /** Where that Details link was: History's Back (and Esc) goes there. */
  let pastBack: Nav = "fix";
  let online = $state(false);
  let testBuild = $state(false); // a UX-test build (key baked in): Settings says so
  /** Why the assistant can't run ("not_set_up" | "offline" | "unreachable" | "limit_reached") as the service says;
   *  "" when it can or doesn't say. */
  let why = $state("");
  /** The service's own sentence for "limit_reached" (when the questions reset), already in the user's language. */
  let note = $state("");
  // Ask Autoheal needs signing in (older services: an invite code); the chat then shows only sign-in (never with an own
  // OpenRouter key).
  const needsSignIn = $derived(why === "sign_in_required" || why === "invite_required" || why === "code_disabled");
  const assistant = $derived(!demo && (!linux || online || needsSignIn));
  /** The signed-in account; null: none; undefined: the service doesn't say (older, or not reachable): no Account rows. */
  let account = $state<api.Account | null | undefined>(undefined);
  // The service's state as Settings shows it: "Running" only after it answered `status`.
  let helper = $state<"checking" | "pipe" | "mock" | "none">("checking");
  // The service's per-user preferences; null when it keeps none (older service, or not reachable).
  let prefs = $state<api.Prefs | null>(null);
  const loadPrefs = () => api.getPrefs().then((p) => (prefs = p));
  /** A Settings switch (automatic brightening, the Bluetooth warning); the flags shown follow the new choice. */
  async function setPref(set: Partial<api.Prefs>) {
    try {
      prefs = await api.setPrefs(set);
    } catch {
      await loadPrefs(); // the switch shows what the service really kept
    }
    refreshStatus();
  }
  // Beta: off stops sharing Ask Autoheal conversations and deletes what this computer shared.
  async function setShare(on: boolean) {
    try {
      prefs = await api.setPrefs({ share_chats: on });
    } catch {
      await loadPrefs();
    }
  }
  // Settings > Licenses: Autoheal's license and the third-party notices (app/static, made by tools/licenses.sh).
  let notices = $state<string | null>(null);
  async function toggleNotices() {
    if (notices !== null) return void (notices = null);
    const texts = await Promise.all(["LICENSE.txt", "THIRD_PARTY_LICENSES.txt"].map((f) => fetch(f).then((r) => r.text())));
    notices = texts.join("\n\n");
  }
  // A flagged row's "I did this on purpose" / "Not now". The service dismisses a possible problem for good (Settings
  // lists it) and hides a true one, or the watcher's internet flag, until it clears; `forGood` mirrors that.
  let hid = $state<{ f: api.Flag; forGood: boolean; error?: string } | null>(null);
  let hidTimer: ReturnType<typeof setTimeout> | undefined;
  async function hide(f: api.Flag) {
    try {
      prefs = await api.dismiss(f);
      clearFlags(f.category, f.root_cause);
      hid = { f, forGood: forGood(f) };
    } catch (e) {
      hid = { f, forGood: false, error: e instanceof Error ? e.message : String(e) };
    }
    clearTimeout(hidTimer);
    hidTimer = setTimeout(() => {
      if (document.activeElement?.closest(".hid")) focusHeading();
      hid = null;
    }, 10_000);
    await tick();
    document.querySelector<HTMLElement>(".hid button")?.focus();
  }
  /** Undo right after hiding, or "Show again" in Settings: the service sends the flag again while it is still up. */
  async function showAgain(f: { category: string; root_cause: string }) {
    hid = null;
    try {
      prefs = await api.dismiss(f, true);
    } catch {
      await loadPrefs();
    }
    await refreshStatus();
    await tick();
    (document.querySelector<HTMLElement>(".dismissed .btn") ?? document.querySelector<HTMLElement>(".pane h1"))?.focus();
  }
  /** Settings' "Your choices": the baseline's keep and fixed answers, or an older service's dismissed list (all kept). */
  const choices = $derived(
    prefs?.baseline ? prefs.baseline.filter((c): c is api.Choice & { decision: "keep" | "fixed" } => c.decision !== "policy") :(prefs?.dismissed ?? []).map((d) => ({ ...d, decision: "keep" as const })),
  );
  /** "Ask again": the service forgets the answer, asks at the next scan and flags the state while it's there. */
  async function askAgain(c: { category: string; root_cause: string }) {
    if (!prefs?.baseline) return showAgain(c); // older service: no baseline, the dismissed list's "Show again"
    try {
      prefs = await api.choose(c, "reset");
    } catch {
      await loadPrefs();
    }
    await refreshStatus();
    await tick();
    (document.querySelector<HTMLElement>(".dismissed .btn") ?? document.querySelector<HTMLElement>(".pane h1"))?.focus();
  }
  /** A flagged row's "Fix": the row's usual check, then straight on to Autoheal's own offer for it where it has one
   *  (Bluetooth on, an app's microphone or camera), with its Yes/No first as always. */
  async function fixFlag(f: api.Flag) {
    const run = await start({ category: f.category }, false);
    if (run && goesOn(run.result, assistant && (online || needsSignIn))) assist(run);
  }
  let text = $state("");
  let fixRun = $state<Run | null>(null);
  let recover = $state(false);
  /** What the chat heard the user wants back: Recover opens with it and searches at once ("" = an empty box). */
  let recoverAsk = $state("");
  let turns = $state<Turn[]>([]);
  // Ask Autoheal messages typed while a run is going: sent one by one, in order, as runs end (`sendQueued`).
  let queued = $state<{ id: number; text: string; images?: string[] }[]>([]);
  let queueNo = 0;
  let active = $state<Run | null>(null);
  let recent = $state<api.Result[]>([]);
  /** The last Wi-Fi speed measured in this session: the next measurement shows it as "before". */
  let lastSpeed: number | null = null;
  // Wi-Fi speed: only where the service runs the internet check; never in the website demo (no real measurement).
  const speedTile = $derived(!demo && tiles.includes("internet"));
  let banner = $state<{ tone: "ok" | "calm"; text: string; run?: api.Result } | null>(null);
  /** The connection watch running in the service (issue #45), with its Stop. */
  let watching = $state<api.WatchState | null>(null);
  // The first scan (once per machine, read-only): asked the first time the service answers, while the tour may still
  // be open; its one line waits on the home screen until answered or dismissed.
  let scan = $state<api.Result | null>(null);
  let scanAsked = false;
  // Issue #53: the scan's possibly deliberate states, asked once (Keep / Fix), and the policy-set ones, only shown.
  // The service already kept every asked one, so closing the card is a keep.
  let asks = $state<api.Finding[]>([]);
  let policies = $state<api.Finding[]>([]);
  let checkedAt = $state(Date.now());
  let now = $state(Date.now());
  let answer = $state("");
  // Height of the result's buttons (more than one line when long labels wrap in a narrow window).
  let footH = $state(0);
  let showAnswer = $state(false);
  let dev = $state({ scenario: settings.scenario, online: settings.online });
  let flags = $state<api.Flag[]>([]);
  let showAllSpawned = $state(false);
  let tour = $state(false);
  let runNo = 0;
  // The Ask Autoheal conversation follow-ups continue (the service remembers it, in memory, for a while).
  const newConvo = () => (crypto.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`);
  let convo = newConvo();
  // "Report a problem": what the open dialog is about (null: closed).
  let reportAbout = $state<api.ReportAbout | null>(null);
  const reportChat = () => (reportAbout = chatReport(turns, convo));
  const TOUR_KEY = "autoheal.tourSeen";
  // "Not what you needed? Tell Autoheal" carries a one-line hint until the user has used it once.
  const TELL_KEY = "autoheal.tellUsed";
  // The page the window was last on: where it opens next time when nothing is wrong (issue #33, lib/startpage.ts).
  const PAGE_KEY = "autoheal.lastPage";
  let lastPage: string | null = null;
  try {
    lastPage = localStorage.getItem(PAGE_KEY);
  } catch {}
  // The tour showed at this start: as it closes, the first start's page.
  let firstStart = false;
  // Updates: autoheal.app/version.json at start, every 6 h, and when the window is opened or focused (at most every
  // 10 min: the app lives in the tray for days, issue #60). "Update available" until dismissed for that version;
  // below its `min`, or when the proxy refuses this version, only "Update required". A failed check never blocks.
  // The tray offers "Update Autoheal" for either; a required one also notifies once per version (window not in front).
  const UPDATE_KEY = "autoheal.updateDismissed";
  let running = $state("");
  let release = $state<api.Release | null>(null);
  let skipped = $state<string | null>(null);
  const update = $derived(!!release && newer(release.version, running) && release.version !== skipped);
  const required = $derived(!demo && ((!!release?.min && newer(release.min, running)) || why === "update_required"));
  const NOTIFIED_KEY = "autoheal.updateNotified";
  let notified: string | null = null;
  try {
    notified = localStorage.getItem(NOTIFIED_KEY);
  } catch {}
  $effect(() => {
    const v = updateNotice(required, release?.version ?? running, notified);
    if (!v) return;
    notified = v;
    try {
      localStorage.setItem(NOTIFIED_KEY, v);
    } catch {}
    // In front, the window already shows "Update required"; that counts as seen.
    if (!document.hasFocus()) api.notify(t.notifyUpdateTitle, t.notifyUpdateBody);
  });
  let updateChecked = 0;
  async function checkUpdate() {
    updateChecked = Date.now();
    try {
      release = await api.latestRelease(document.documentElement.dataset.os ?? "");
    } catch {} // offline or bad JSON: keep what is known
  }
  // "Update now": on success the app restarts as the new version, so only a failure comes back.
  let updating = $state(false);
  let updateFailed = $state(false);
  let setup = $state<HelperSetup>();
  async function updateNow() {
    [updating, updateFailed] = [true, false];
    try {
      await api.updateNow();
    } catch (e) {
      console.error(e);
      // No newer app: this app is current, so its helper is what the proxy refused (macOS, after the .app was swapped).
      updateFailed = !(e === "no_update" && (await setup?.check()));
    }
    updating = false;
  }
  function skipUpdate() {
    skipped = release!.version;
    try {
      localStorage.setItem(UPDATE_KEY, skipped);
    } catch {}
    focusHeading();
  }
  let firstTell = $state(true);
  try {
    firstTell = localStorage.getItem(TELL_KEY) !== "1";
  } catch {} // private mode: keep the hint
  const reduceMotion = typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;

  // Background-detected problems: a main row turns yellow in place (rows and number keys never move); any other
  // category gets a temporary row above the list, without a number key. More than MAX_SPAWNED fold into one row.
  const MAX_SPAWNED = 3;
  const isTile = (c: string) => (tiles as readonly string[]).includes(c);
  const flagKey = (f: api.Flag) => `${f.category}/${f.root_cause}`;
  const rowFlags = $derived(new Map(flags.filter((f) => isTile(f.category)).reverse().map((f) => [f.category, f]))); // oldest wins
  const spawned = $derived(flags.filter((f) => !isTile(f.category) && f.category !== "freeform"));
  const shownSpawned = $derived(showAllSpawned || spawned.length <= MAX_SPAWNED ? spawned : spawned.slice(0, MAX_SPAWNED));
  // One source of truth for the health card and the tray: a run in progress, else the flags up right now. A finished
  // run's outcome stays on its result screen, in the chat and in history; it never lingers as a global status.
  const health = $derived<api.TrayState>(active ? "fixing" : flags.length ? "problem" : "ok");
  // Every flag may be the user's choice (WiFi switched off): the card and the tray say "possible problem".
  const maybe = $derived(flags.length > 0 && flags.every((f) => f.maybe_deliberate));
  $effect(() => api.setTray(health, flags.length, maybe, required ? "required" : update ? "available" : ""));
  // Another language: the service answers in it from now on, and what it said before (flags, recent fixes) is asked
  // for again in it. The app's own words switch by themselves (`t`).
  let langShown = lang.current;
  $effect(() => {
    if (lang.current === langShown) return;
    langShown = lang.current;
    api.setLocale(lang.current).then(() => {
      refreshStatus();
      refreshRecent();
    });
  });

  // Rows already there when the window opens just appear; only later changes animate.
  let settled = $state(false);
  const motion = $derived({ duration: reduceMotion || !settled ? 0 : 220 });

  function addFlag(f: api.Flag) {
    const i = flags.findIndex((o) => flagKey(o) === flagKey(f));
    if (i >= 0) flags[i] = f;
    else flags.push(f);
    checkedAt = Date.now();
  }

  /** No root_cause: every flag of that category. */
  function clearFlags(category: string, rootCause?: string) {
    flags = flags.filter((f) => f.category !== category || (rootCause !== undefined && f.root_cause !== rootCause));
    if (spawned.length <= MAX_SPAWNED) showAllSpawned = false;
    checkedAt = Date.now();
  }

  async function showAll() {
    showAllSpawned = true;
    await tick();
    document.querySelector<HTMLElement>(`[data-spawn="${MAX_SPAWNED}"]`)?.focus();
  }

  // Move focus to the pane's heading so screen readers announce the new screen.
  async function focusHeading() {
    await tick();
    if (demo && !document.hasFocus()) return; // the self-playing demo must not pull focus into its frame
    document.querySelector<HTMLElement>(".pane h1")?.focus();
  }

  // Number keys pick a tile on the home screen: someone whose touchpad is dead can reach it in one key press.
  function onKey(e: KeyboardEvent) {
    const el = e.target as HTMLElement | null;
    const step = mac ? e.metaKey && !e.altKey && ({ "[": -1, "]": 1 } as const)[e.key] : e.altKey && !e.ctrlKey && !e.metaKey && ({ ArrowLeft: -1, ArrowRight: 1 } as const)[e.key];
    if (step) {
      e.preventDefault();
      if (!tour && !document.querySelector('[aria-modal="true"]')) travel(step);
      return;
    }
    // Esc backs out of a sub-screen (a result, Recover, a phone check, History from Details) as its Back or Done does.
    // Not while a dialog is open (it closes that), a check is running (Stop is a choice) or a field holds typed text.
    if (e.key === "Escape") {
      if (tour || document.querySelector('[aria-modal="true"]') || (el as HTMLInputElement | null)?.value) return;
      const back = document.querySelector<HTMLElement>(".pane [data-back]");
      if (back) back.click();
      else if (nav === "fix" && fixRun && !fixRun.active) done();
      else return;
      e.preventDefault();
      return;
    }
    if (tour || e.ctrlKey || e.altKey || e.metaKey || nav !== "fix" || fixRun || recover || phoneView || active || el?.closest("input, textarea, select, [contenteditable]")) return;
    const c = tiles[Number(e.key) - 1];
    if (c) {
      e.preventDefault();
      start({ category: c }, false);
    }
  }

  /** A section. Its own item again (`home`) goes to its start; another section and back keeps a result, Recover or a
   *  phone check where they were (a run that ended meanwhile shows its result). */
  function go(n: Nav, home = nav === n) {
    nav = n;
    pastFocus = null;
    if (n === "fix" && home) {
      recover = false;
      phoneView = null;
      if (fixRun && !fixRun.active) fixRun = null;
    }
    if (n === "settings") checkHelper();
    focusHeading();
  }

  // Back / Forward (issue #56): the screens seen, as a browser keeps pages (lib/navstack.ts). A fix running is no entry
  // (Stop is its way out), nor is a dialog; a question answered leaves one entry, its outcome.
  type Spot = { nav: Nav; focus: string | null; run: Run | null; recover: boolean; phone: boolean };
  const spot = $derived<Spot | null>(
    nav === "fix" && fixRun?.active
      ? null
      : { nav, focus: nav === "past" ? pastFocus : null, run: nav === "fix" && !recover && !phoneView ? fixRun : null, recover: nav === "fix" && recover, phone: nav === "fix" && !recover && !!phoneView },
  );
  const asked = (run: Run | null) => !!run?.result?.needs_user && run.result.status === "needs_user" && !run.calm;
  const sameSpot = (a: Spot, b: Spot) =>
    a.nav === b.nav && a.focus === b.focus && a.recover === b.recover && a.phone === b.phone && (a.run === b.run || (!!b.run && asked(a.run)));
  let hist = $state.raw(navstack.empty<Spot>());
  $effect(() => {
    if (!settled || demo) return;
    const s = spot;
    hist = navstack.push(untrack(() => hist), s, sameSpot);
  });
  /** One step back (-1) or forward (1); not while a fix runs on screen. */
  function travel(d: -1 | 1) {
    if (!spot) return;
    const s = d < 0 ? navstack.back(hist) : navstack.forward(hist);
    if (!s) return;
    hist = s;
    const e = s.entries[s.i];
    nav = e.nav;
    pastFocus = e.focus;
    if (e.nav === "fix") {
      if (e.recover && !recover) recoverAsk = "";
      recover = e.recover;
      phoneView = e.phone ? (phoneView ?? {}) : null;
      if (!fixRun?.active) fixRun = e.run;
    }
    if (e.nav === "settings") checkHelper();
    focusHeading();
  }
  const canBack = $derived(!!spot && navstack.canBack(hist));
  const canForward = $derived(!!spot && navstack.canForward(hist));
  // Android's back gesture goes back here while there is somewhere to go; else Android's own (closing the app).
  $effect(() => {
    if (!android || !canBack) return;
    let l: PluginListener | undefined;
    let gone = false;
    onBackButtonPress(() => travel(-1)).then((x) => void (gone ? x.unregister() : (l = x)), () => {});
    return () => {
      gone = true;
      l?.unregister();
    };
  });
  // The shortcuts as each system has them for Back / Forward.
  const mac = document.documentElement.dataset.os === "macos";
  const backKeys = mac ? ["Meta+[", "Meta+]"] : ["Alt+ArrowLeft", "Alt+ArrowRight"];

  // The QA hook of the phones' debug builds (qa.js) starts a row with given answers through the page itself, so the
  // screens it shows are the real ones.
  if (phone) (window as unknown as { __qaStart?: typeof start }).__qaStart = (p, inChat, said) => start(p, inChat, said);
  async function start(p: api.RunParams, inChat = p.category === "freeform", said?: string): Promise<Run | undefined> {
    if (active) return;
    if (p.category === "freeform" && !consent.agreed) return void go("chat");
    const run = new Run(p);
    if (inChat) {
      if (said) turns.push({ me: said, images: p.images });
      turns.push({ run });
      nav = "chat";
    } else {
      fixRun = run;
      recover = false;
      phoneView = null;
      nav = "fix";
      answer = "";
      showAnswer = false;
      focusHeading();
    }
    active = run;
    banner = null;
    const my = ++runNo;
    const timer = setTimeout(() => (run.longRun = true), LONG_RUN_MS);
    try {
      const r = await api.run(p, (next) => {
        if (my !== runNo) return;
        if (run.step) run.steps.push(run.step);
        run.step = next.step;
        run.pct = next.pct;
      });
      if (my !== runNo) return; // stopped meanwhile
      if (run.step) run.steps.push(run.step);
      run.step = "";
      const sp = speedOf(r);
      if (sp) {
        run.speedBefore = lastSpeed;
        lastSpeed = sp.down_mbps;
      }
      run.result = r;
      if (r.status === "fixed" || r.status === "healthy") clearFlags(p.category);
      checkedAt = Date.now();
      if (document.hidden) api.notify(catText(p.category).label, r.summary);
      refreshRecent();
      if (!inChat) focusHeading();
    } catch (e) {
      if (my !== runNo) return;
      console.error(e);
      run.error = true;
      if (!inChat) focusHeading();
    } finally {
      clearTimeout(timer);
      if (active === run) active = null;
      // After any chat answer: the account's question count (Settings) is the service's new one, and a failed question
      // may have met Ask Autoheal paused for everyone (the status then hides the box and says until when).
      if (inChat) recheck();
      sendQueued();
    }
    return run;
  }

  function firstScan() {
    if (scanAsked || demo) return;
    scanAsked = true;
    api.firstScan().then((r) => {
      scan = r;
      if (r) (asks = scanAsk(r), policies = scanPolicy(r), refreshRecent());
    }, () => {}); // an older service has none; a failed one is in History
  }

  /** "Keep" (or "Keep all"): already recorded by the scan; said again so the answer is explicit. */
  async function keepAsk(fs: api.Finding[]) {
    asks = asks.filter((a) => !fs.includes(a));
    await tick();
    (document.querySelector<HTMLElement>(".onpurpose .btn, .onpurpose .x") ?? document.querySelector<HTMLElement>(".pane h1"))?.focus();
    for (const f of fs) prefs = await api.choose(choiceOf(f), "keep").catch(() => prefs);
  }
  /** "Fix": the category's usual fix, with its Undo; a good result is recorded as fixed and leaves the card. */
  async function fixAsk(f: api.Finding) {
    const c = choiceOf(f);
    const run = await start({ category: c.category }, false);
    if (!run?.good) {
      if (run && goesOn(run.result, assistant && (online || needsSignIn))) assist(run);
      return;
    }
    asks = asks.filter((a) => a !== f);
    prefs = await api.choose(c, "fixed").catch(() => prefs);
  }

  /** "Fix them?": yes runs the usual fix of each category with a real problem, one after another. A result that isn't
   *  fixed or fine (a question, a restart, a failure, Stop) stays on screen and ends it; the rest stay flagged. */
  async function fixScan(yes: boolean) {
    const cats = yes && scan ? scanFixes(scan) : [];
    scan = null;
    for (const c of cats) if (!(await start({ category: c }, false))?.good) break;
    if (!cats.length) focusHeading();
  }

  /** The next queued message, once nothing runs, the assistant is reachable and no question waits for an answer. */
  function sendQueued() {
    const last = turns.at(-1);
    const asking = !!last && "run" in last && last.run.result?.status === "needs_user" && !last.run.calm;
    if (active || !online || asking) return;
    const next = queued.shift();
    if (next) ask(next.text, false, next.images);
  }

  function stop() {
    if (!active) return;
    runNo++;
    api.cancel();
    active.stopped = true;
    if (active === fixRun) {
      fixRun = null;
      banner = { tone: "calm", text: t.stopped };
      focusHeading();
    }
    active = null;
    sendQueued();
  }

  /** The card of big files: its answer as the button the user pressed ("Copy first › USB" names where to). */
  function trashSaid(run: Run, v: string) {
    if (v === "keep") return t.trash.keep;
    if (!v.startsWith("copy:")) return !v.startsWith("trash:") ? v : document.documentElement.dataset.os === "windows" ? t.trash.moveBin : t.trash.move;
    const to = v.slice(v.indexOf("|") + 1);
    const name = run.result?.needs_user?.destinations?.find((d) => d.path === to)?.name ?? to.split(/[\\/]/).filter(Boolean).pop() ?? to;
    return `${t.trash.copy} › ${name}`;
  }

  /** Answer a needs_user question; in the chat the answer also shows as the user's message (never a secret). */
  async function reply(run: Run, kind: string, value: string, inChat: boolean, shown?: string) {
    if (kind === "confirm_fda") return fdaReply(run, value === "yes", inChat);
    // The router's password goes only to this window's login (never to the service); then the conversation goes on.
    if (kind === "router_password") return routerReply(run, value);
    if (kind === "confirm_router_continue") return ask(value === "yes" ? t.router.typed : t.router.cancel, false);
    // A yes to Autoheal operating Settings needs macOS's Accessibility permission first: without it the guide opens,
    // and "Not now" answers no (the service then gives the steps instead).
    if (kind === "confirm_ui" && value === "yes") {
      if (a11y) return;
      if (!(await uiAllowed())) value = "no";
    }
    // A find picked in the chat shows as its name, not its id.
    // "Can they see you now?" answered: the chip's own words ("It works now"), not an approval's (issue #43).
    const check = kind === "confirm_works";
    const said = shown ?? (value === "yes" ? (check ? t.replyWorks : t.yes) : value === "no" ? (check ? t.replyStill : t.no) : kind.includes("password") ? t.chatSecret : kind === "choose_found" ? (run.result?.needs_user?.finds?.find((f) => f.id === value)?.name ?? value) : kind === "choose_trash" ? trashSaid(run, value) : value);
    // An answer goes to whoever asked; it is not another "still not working" (the conversation keeps that context).
    // Photos went with the message that asked; an answer doesn't send them again.
    const { escalate: _e, run_id: _r, images: _i, ...params } = run.params;
    // A question the assistant asked through a category's tool (which printer to use) goes back to that category's
    // rules; its own data-loss question goes back to the assistant.
    const asker = run.result?.category;
    const category = params.category === "freeform" && asker && asker !== "freeform" && kind !== "confirm_data_loss" && kind !== "confirm_ui" ? asker : params.category;
    // `run_id`: the run that asked, so History shows how the question ended instead of "Waiting for you".
    start({ ...params, category, run_id: run.result?.run_id, answer: { [kind]: value } }, inChat, said);
  }

  /** Logs into the router with the password the user typed; the chat shows it hidden and goes on with "logged in". */
  async function routerReply(run: Run, secret: string) {
    const at = run.result?.needs_user?.router;
    const r = at ? await api.routerLogin(at.app, at.page, secret) : { ok: false, logged_in: false };
    turns.push({ me: t.chatSecret });
    if (r.logged_in) ask(t.router.loggedIn, false);
    else turns.push({ ai: t.router.wrong });
  }

  /** Ask Autoheal's file recovery on a Mac without Full Disk Access: yes opens its guide, and once the access is there the
   *  same search runs again (the name as the answer to "what was it called?"); no, or "Not now", ends calmly. */
  let fdaFor = $state<{ run: Run; inChat: boolean } | null>(null);
  function fdaReply(run: Run, yes: boolean, inChat: boolean) {
    if (yes) return void (fdaFor = { run, inChat });
    if (inChat) turns.push({ me: t.no }, { ai: t.recover.chatNo });
    else {
      fixRun = null;
      banner = { tone: "calm", text: t.recover.chatNo };
    }
    sendQueued();
  }
  async function fdaCheck() {
    const ok = await api.recoverPoints().then((r) => r.full_disk_access !== false, () => false);
    const f = fdaFor;
    if (!ok || !f) return;
    fdaFor = null;
    reply(f.run, "recover_name", f.run.result?.needs_user?.query ?? "", f.inChat, t.yes);
  }
  function fdaLater() {
    const f = fdaFor;
    fdaFor = null;
    if (f) fdaReply(f.run, false, f.inChat);
  }

  /** The recovery screen, searching `query` at once ("" = an empty box). */
  function openRecover(query: string) {
    recoverAsk = query.trim();
    nav = "fix";
    recover = true;
    focusHeading();
  }

  /** The Accessibility guide while open; `done(true)`: the permission is there. */
  let a11y = $state<{ status: api.A11yStatus; done: (granted: boolean) => void } | null>(null);
  /** True when Autoheal may operate Settings now, after the guide when the permission is missing. A failed check
   *  answers true: the service then reports what it couldn't do. */
  const uiAllowed = (): Promise<boolean> =>
    api.a11yStatus().then((s) => (needsGuide(s) ? new Promise<boolean>((done) => (a11y = { status: s, done })) : true), () => true);
  function a11yDone(granted: boolean) {
    const g = a11y;
    a11y = null;
    g?.done(granted);
  }

  /** "Still not working" on a result: the assistant starts from everything that run checked and changed, in the chat.
   *  From a result screen that result opens a new conversation and shows as its context. */
  function stillBroken(run: Run, fromChat: boolean) {
    const r = run.result!;
    firstTell = false;
    try {
      localStorage.setItem(TELL_KEY, "1");
    } catch {} // private mode: the hint just shows again next time
    if (!online && needsSignIn) {
      signInAsk = { then: () => stillBroken(run, fromChat) };
      return;
    }
    if (!online) {
      run.saved = ""; // the reveal button goes with the save note only
      // The router's result (issue #34): from a phone hotspot, Ask Autoheal starts from it.
      run.note = note || (why === "not_set_up" ? t.stillNotSetUp : r.category === "internet" ? t.hotspotHint : t.stillOffline);
      return;
    }
    if (!fromChat) {
      convo = newConvo();
      turns.push({ prior: r });
    }
    start({ category: "freeform", text: run.params.text, escalate: true, run_id: r.run_id, conversation_id: convo }, true, r.order ? t.orderStill : t.chatStill);
  }

  /** The sign-in popup while open; `then`: what goes on once signed in. */
  let signInAsk = $state<{ then: () => void } | null>(null);
  /** "Let Autoheal do it" on a check's result (`assist`): Ask Autoheal starts from that result with its own one-line
   *  offer, no typing. Not signed in: the sign-in popup comes first, and signing in goes straight on. */
  function assist(run: Run) {
    const go = () => {
      const r = run.result!;
      convo = newConvo();
      turns.push({ prior: r });
      start({ category: "freeform", text: t.assistDo, assist: true, run_id: r.run_id, conversation_id: convo }, true, t.assistDo);
    };
    if (needsSignIn) signInAsk = { then: go };
    else go();
  }
  function signInDone(ok: boolean) {
    const then = signInAsk?.then;
    signInAsk = null;
    if (ok) then?.();
    else focusHeading();
  }

  /** A new problem typed on the home screen starts a new conversation; the chat box continues the current one. */
  function ask(s: string, fresh: boolean, images?: string[]) {
    if (fresh) convo = newConvo();
    // The first message of a "New chat about this" (History): the assistant starts from that earlier result.
    const prior = !fresh && turns.length === 1 && "prior" in turns[0] ? { escalate: true, run_id: turns[0].prior.run_id } : {};
    start({ category: "freeform", text: s, conversation_id: convo, images, ...prior }, true, s);
  }

  /** A History entry's way back to Ask Autoheal. The conversation still open here goes on; the service keeps none
   *  longer (in memory only, gone with "New chat" or the window), so an older one starts a new chat from that result. */
  const inChat = (r: api.Result) => turns.some((x) => ("run" in x && x.run.result?.run_id === r.run_id) || ("prior" in x && x.prior.run_id === r.run_id));
  const chatAction = (r: api.Result) =>
    !assistant || (r.category !== "freeform" && !inChat(r)) ? null : { label: inChat(r) ? t.chatContinue : t.chatAbout, run: () => chatAbout(r) };
  function chatAbout(r: api.Result) {
    if (!inChat(r) && !active) {
      clearChat();
      turns.push({ prior: r });
    }
    go("chat");
  }

  /** "New chat", and closing the window: the thread goes and the service forgets the conversations (they only carry
   *  context). Never while the chat is running something: then it waits for the next close. Queued messages always go. */
  function clearChat() {
    queued = [];
    if (active && turns.some((x) => "run" in x && x.run === active)) return;
    turns = [];
    convo = newConvo();
    api.forgetChats();
  }

  async function saveRun(run: Run) {
    try {
      run.saved = await save(run.result!);
      run.note = t.savedTo(fileName(run.saved));
    } catch {
      run.saved = "";
      run.note = t.saveFailed;
    }
  }

  async function undoRun(run: Run) {
    run.undo = "busy";
    try {
      const back = await api.rollback(run.result!.run_id, run.result!.language);
      // macOS asks for the user's approval to put it back: its question (Yes reads the setting back) replaces the answer.
      if (back?.status === "needs_user" && back.needs_user) {
        run.result = back;
        run.undo = "idle";
        return;
      }
      // The service replies with the updated result (actions now rolled_back); keep ours if it sent none.
      if (back?.actions) run.result = back;
      run.undo = "done";
      run.note = t.undone;
      refreshRecent();
    } catch {
      run.undo = "idle";
      run.saved = "";
      run.note = t.undoFailed;
    }
  }

  async function restart(run: Run) {
    try {
      await api.restart();
    } catch {
      run.saved = "";
      run.note = t.restartFailed;
    }
  }

  /** A result's "Details": its History entry, opened and focused there (History focuses it, not the heading). */
  function showDetails(r: api.Result) {
    pastBack = nav;
    pastFocus = r.run_id;
    nav = "past";
  }
  /** History's Back after Details: the screen it came from, focus on its Details link again. */
  async function detailsBack() {
    nav = pastBack;
    pastFocus = null;
    await tick();
    (document.querySelector<HTMLElement>(".pane .to-details, .pane .banner .link") ?? document.querySelector<HTMLElement>(".pane h1"))?.focus();
  }

  function done() {
    fixRun = null;
    focusHeading();
  }

  async function refreshStatus() {
    try {
      const st = await api.status();
      online = st.online;
      testBuild = !!st.test_build;
      why = st.assistant && st.assistant !== "ready" ? st.assistant : "";
      note = st.limit?.summary ?? "";
      account = st.account;
      // Prefs (the rows' × and the brightness switch) come from the service too: not there yet when the window opened
      // before it (the macOS app sets its helper up after starting, a login item can start before the service).
      if (!prefs) loadPrefs();
      flags = st.flagged ?? [];
      watching = st.watch ?? null;
      if (st.categories) tiles = allTiles.filter((c) => st.categories!.includes(c));
      showAllSpawned = false;
      checkedAt = Date.now();
      helper = api.isMock() ? "mock" : "pipe";
      firstScan();
    } catch {
      online = false;
      helper = "none";
    }
  }

  /** Whether the assistant can run, kept live (a key set up or the internet back while the window is open): on focus,
   *  back from the tray, and every minute while the window shows. One status call; rows and flags are left alone.
   *  Skipped while something runs, so a slow answer then can't hide Ask Autoheal mid-conversation. */
  async function recheck() {
    if (Date.now() - updateChecked > 600_000) checkUpdate();
    if (active || !settled) return;
    try {
      const st = await api.status();
      online = st.online;
      why = st.assistant && st.assistant !== "ready" ? st.assistant : "";
      note = st.limit?.summary ?? "";
      account = st.account;
    } catch {
      online = false;
    }
  }
  const shown = () => {
    if (document.visibilityState !== "visible") return;
    recheck();
    checkPhone();
    // Back from the Android screen a result opened, that row checks again by itself (usage access: the list of apps;
    // storage: the free space now). Not after an app's own page: its result stays.
    const r = fixRun?.result;
    // Back from switching on "Do it for me" for Wi-Fi: the check runs again and switches it on, no second question.
    if (android && r && !active && r.actions.some((a) => a.fix === "helper_first")) return void start({ category: "internet", answer: { resume: "wifi_on" } });
    if (android && r && !active && r.status === "needs_user" && ((r.category === "hogs" && r.steps_reason === "os_forbids") || (r.category === "storage" && r.steps_reason === "user_choice"))) {
      // The same run again without its yes to opening the screen; an app whose change waited for "Do it for me" goes on
      // to that change by itself.
      const answer = Object.fromEntries(
        Object.entries(fixRun!.params.answer ?? {}).flatMap(([k, v]) =>
          k.startsWith("confirm_helper:") ? [[`hog_action:${k.slice(15)}`, "hogs.restrict"]] : k.startsWith("confirm_") ? [] : [[k, v]],
        ),
      );
      start({ category: r.category, ...(Object.keys(answer).length && r.category === "hogs" ? { answer } : {}) });
    }
  };

  /** Settings asks the service again each time it opens: the state shown is what the service answers now. */
  async function checkHelper() {
    helper = "checking";
    try {
      const st = await api.status();
      online = st.online;
      account = st.account;
      helper = api.isMock() ? "mock" : "pipe";
      loadPrefs();
    } catch {
      online = false;
      helper = "none";
    }
  }

  const refreshRecent = () => (phone ? undefined : api.history().then((h) => (recent = h.slice(0, 3)), () => {}));

  /** The health card's "show me": go home and put focus on the first flagged row (temporary rows come first). */
  async function showFlag() {
    if (!flags.length) return;
    if (nav !== "fix" || (fixRun && !fixRun.active) || recover || phoneView) go("fix", true);
    await tick();
    document.querySelector<HTMLElement>(".cats .cat.flagged")?.focus();
  }

  /** The page to open on (lib/startpage.ts): at start, after the first-start tour, and back from the tray or minimized.
   *  A run going, a conversation in Ask Autoheal and the window a run just brought back stay in view (`stays`); a
   *  flagged problem gets focus, as the tray click gives it. */
  function land(first = false) {
    if (demo || active || (!first && settled && stays({ running: false, page: nav, chatting: turns.length > 0, sinceRun: api.sinceRun() }))) return;
    const to = startPage({ first, last: lastPage, flagged: flags.length > 0, offline: why === "offline", chat: assistant });
    unpicked(() => (to === "fix" && flags.length && !first ? showFlag() : to !== nav && go(to, true)));
  }
  // Only a page the user picks is stored as the last one: not where land() or a tray click to a problem put the window,
  // nor the page showing when startup settles. `ruled`: the next page change is one of those.
  let ruled = false;
  let seen: Nav | null = null;
  function unpicked(move: () => unknown) {
    const was = nav;
    move();
    if (nav !== was) ruled = true;
  }
  $effect(() => {
    if (!settled || demo) return;
    const byUser = seen !== null && nav !== seen && !ruled;
    [seen, ruled] = [nav, false];
    const keep = remember(lastPage, nav, byUser);
    if (keep === lastPage) return;
    lastPage = keep;
    try {
      localStorage.setItem(PAGE_KEY, nav);
    } catch {} // private mode: the next start doesn't know it
  });

  // Settings' Account rows: Sign out, Delete account (asked first: it can't be undone).
  let accountBusy = $state(false);
  let deleting = $state<"" | "ask" | "failed">("");
  const resetsOn = $derived(account ? new Intl.DateTimeFormat(t.locale, { day: "numeric", month: "short" }).format(new Date(account.resets + "T00:00")) : "");
  async function accountDone() {
    await refreshStatus();
    await tick();
    document.querySelector<HTMLElement>(".account .primary")?.focus();
  }
  async function signOut() {
    accountBusy = true;
    await api.signOut().catch(console.error);
    accountBusy = false;
    // The account's conversation goes with it (a shared phone or computer: the next person never sees it).
    clearChat();
    await accountDone();
  }
  async function deleteAccount() {
    accountBusy = true;
    const r = await api.deleteAccount().catch(() => ({ error: "unreachable" }));
    accountBusy = false;
    if (r.error) return void (deleting = "failed");
    deleting = "";
    clearChat();
    await accountDone();
  }
  async function askDelete(ask: boolean) {
    deleting = ask ? "ask" : "";
    await tick();
    document.querySelector<HTMLElement>(ask ? ".confirm .btn" : ".delete .btn")?.focus();
  }

  function closeTour() {
    tour = false;
    try {
      localStorage.setItem(TOUR_KEY, "1");
    } catch {} // private mode: the tour just shows again next time
    if (firstStart) {
      firstStart = false;
      land(true);
    }
    focusHeading();
  }

  onMount(() => {
    try {
      tour = !demo && localStorage.getItem(TOUR_KEY) !== "1";
    } catch {
      tour = !demo;
    }
    firstStart = tour;
    try {
      skipped = localStorage.getItem(UPDATE_KEY);
    } catch {}
    // Dev in a browser: `?a11y_guide=1` opens the Accessibility guide (screenshots; `?a11y_macos=12` the old variant).
    if (import.meta.env.DEV && api.isMock() && new URLSearchParams(location.search).has("a11y_guide"))
      api.a11yStatus().then((s) => (a11y = { status: s, done: () => {} }));
    api.appVersion().then((v) => (running = v), () => {});
    checkUpdate();
    // lib.rs reports the material behind the page; only Mica / vibrancy may show through (app.html).
    api.windowEffect().then((e) => (document.documentElement.dataset.effect = e), () => {});
    api.setLocale(lang.current).then(refreshStatus).then(async () => {
      await tick();
      if (!tour) land();
      settled = true;
      refreshRecent();
    });
    checkPhone();
    api.onTrayFix((c) => start({ category: c }));
    // Left click on the tray icon: the window is open; with something flagged, show it.
    api.onTrayOpen(() => unpicked(showFlag));
    api.onTrayOpen(recheck);
    api.onWindowClosed(clearChat);
    api.onWindowBack(async () => (await recheck(), land()));
    api.onServiceEvent((e) => {
      if (e.event === "flagged") {
        const { event: _, ...f } = e;
        addFlag(f);
        if (!prefs) loadPrefs(); // the service came up after the window: its row needs the ×
        return;
      }
      if (e.event === "cleared") {
        clearFlags(e.category, e.root_cause);
        return;
      }
      // A phone asks for a check: its view, unless it is already up (the service repeats it until the view reports).
      if (e.event === "phone_link") {
        if (phoneView?.link?.id === e.id || !phoneTile) return;
        go("fix");
        phoneView = { link: e };
        return;
      }
      if (e.event === "phone_link_closed") {
        if (phoneView?.link?.id === e.id) phoneView = { ...phoneView, gone: true };
        return;
      }
      if (e.event === "watch") {
        watching = e.watch;
        return;
      }
      if (e.event === "watch_done") {
        watching = null;
        banner = { tone: e.result.status === "healthy" ? "ok" : "calm", text: e.result.summary, run: e.result };
        api.notify(t.watchDoneTitle, e.result.summary);
        refreshRecent();
        return;
      }
      const r = e.result;
      banner = { tone: "ok", text: t.bgFixedBanner(r.summary) };
      const fixed = r.status === "fixed";
      // Not fixed: the service raises a flag for it, and the flag is what turns the tray amber.
      api.notify(fixed ? t.notifyFixedTitle : t.notifyProblemTitle, r.summary);
      refreshRecent();
    });
    const tickTimer = setInterval(() => (now = Date.now()), 30_000);
    const statusTimer = setInterval(shown, 60_000);
    // recheck: version.json and the proxy's answer (update_required), also while the window stays in the tray.
    const updateTimer = setInterval(recheck, 21_600_000);
    return () => (clearInterval(tickTimer), clearInterval(statusTimer), clearInterval(updateTimer));
  });

  const navItems = $derived(
    [
      { id: "fix", icon: "wrench", label: phone ? t.nav.phoneFix : t.nav.fix },
      { id: "chat", icon: "chat", label: phone ? t.nav.phoneChat : t.nav.chat },
      { id: "past", icon: "clock", label: t.nav.past },
    // The phones: no History (owner's choice: less to read on a small screen), so nothing leads there.
    ].filter((n) => (assistant || demo || n.id !== "chat") && (!phone || n.id !== "past") && !(demo && n.id === "past")) as { id: Nav; icon: "wrench" | "chat" | "clock"; label: string }[],
  );
</script>

<!-- A file dropped outside Ask Autoheal's box must not open in the window (Chat.svelte takes photos dropped on it). -->
<!-- A mouse's own Back / Forward buttons (3, 4); on mouseup, where the browser would act on them. -->
<svelte:window onkeydown={onKey} onmouseup={(e) => (e.button === 3 || e.button === 4) && (e.preventDefault(), travel(e.button === 3 ? -1 : 1))} onfocus={recheck} ondragover={(e) => e.preventDefault()} ondrop={(e) => e.preventDefault()} />
<svelte:document onvisibilitychange={shown} />

<!-- "Not what you needed? Tell Autoheal" on a result; until it was used once, a second line says what happens. -->
{#snippet tell(run: Run)}
  <button class="btn tell" onclick={() => stillBroken(run, false)}>
    <span>{t.tellAutoheal}{#if firstTell && !phone}<small>{t.describeLabel}</small>{/if}</span>
  </button>
{/snippet}

<!-- A flagged row's two buttons under its text: Fix, and keeping it (for good when it may be the user's choice). -->
{#snippet flagActs(f: api.Flag)}
  <div class="acts" transition:slide={motion}>
    <button class="btn small primary" aria-label="{t.flagFix}: {f.title}" onclick={() => fixFlag(f)} disabled={!!active}>{t.flagFix}</button>
    {#if prefs?.dismissed}<button class="btn small" aria-label="{t.flagKeep(forGood(f))}: {f.title}" onclick={() => hide(f)}>{t.flagKeep(forGood(f))}</button>{/if}
  </div>
{/snippet}

<!-- A result's quiet way to its long explanation and checks (History); none when it has neither, or in the demo. -->
{#snippet details(r: api.Result)}
  {#if !demo && !phone && (r.details || r.findings.length)}<button class="link to-details" onclick={() => showDetails(r)}>{t.details}</button>{/if}
{/snippet}

<div class="app" class:demo inert={tour || required || !!a11y || !!signInAsk}>
  <!-- macOS overlay title bar: the traffic lights sit here; the strip drags the window. -->
  <div class="chrome" data-tauri-drag-region>
    {#if !demo && !phone}
      <!-- Back / Forward: arrows as Windows draws them, chevrons as macOS does. -->
      <button class="hb back" aria-label={t.goBack} title={t.goBack} aria-keyshortcuts={backKeys[0]} disabled={!canBack} onclick={() => travel(-1)}><Icon name={mac ? "chevron" : "arrow"} /></button>
      <button class="hb" aria-label={t.goForward} title={t.goForward} aria-keyshortcuts={backKeys[1]} disabled={!canForward} onclick={() => travel(1)}><Icon name={mac ? "chevron" : "arrow"} /></button>
    {/if}
    <span class="title" data-tauri-drag-region><Logo size={19} />{t.appName}</span>
  </div>

  <aside class="side">
    <nav aria-label={t.nav.label}>
      {#each navItems as n}
        <button class="nav" class:on={nav === n.id} aria-current={nav === n.id ? "page" : undefined} onclick={() => go(n.id)}>
          <Icon name={n.icon} /><span>{n.label}</span>
        </button>
      {/each}
    </nav>
    <div class="spacer"></div>
    {#if update}
      <div class="update">
        <span role="status">{updateFailed ? t.updateFailed : t.updateAvailable}</span>
        <button class="x" aria-label={t.dismiss} title={t.dismiss} onclick={skipUpdate}><Icon name="x" /></button>
        <button class="link" disabled={updating} onclick={updateNow}>{updating ? t.updating : t.updateNow}</button>
      </div>
    {/if}
    {#if health === "problem"}
      <button class="health" onclick={showFlag} aria-describedby="health-hint">
        <b><StatusDot state="problem" />{t.healthFlagged(flags.length, maybe)}</b>
        <small id="health-hint">{t.healthFlaggedHint(flags.length, maybe)}</small>
      </button>
    {:else}
      <div class="health" role="status">
        <b><StatusDot state={health} />{t.health[active ? "fixing" : "ok"]}</b>
        <small>{t.checkedAgo(Math.floor((now - checkedAt) / 60_000))}</small>
      </div>
    {/if}
    {#if !demo}
    <button class="nav" class:on={nav === "settings"} aria-current={nav === "settings" ? "page" : undefined} onclick={() => go("settings")}>
      <Icon name="gear" /><span>{t.nav.settings}</span>
    </button>
    {/if}
  </aside>

  <main class="pane">
    {#if nav === "fix" && recover}
      <Recover onback={() => { recover = false; focusHeading(); }} start={demo ? demoRecover[lang.current].query : recoverAsk} auto={!!recoverAsk} />
    {:else if nav === "fix" && phoneView}
      {#key phoneView.link?.id}
        <PhoneCheck link={phoneView.link} gone={phoneView.gone} onback={() => { phoneView = null; focusHeading(); }} />
      {/key}
    {:else if nav === "fix" && !fixRun}
      <div class="scroll">
        {#if watching}
          <div class="banner calm" role="status">
            <Lamp tone="working" size={30} />
            <p>{watching.summary}</p>
            <button class="btn" onclick={() => api.watchStop()}>{t.watchStop}</button>
          </div>
        {/if}
        {#if banner}
          <div class="banner {banner.tone}" role="status">
            <Lamp tone={banner.tone} size={30} />
            <p>{banner.text}</p>
            {#if banner.run}<button class="link" onclick={() => showDetails(banner!.run!)}>{t.details}</button>{/if}
            <button class="btn" onclick={() => (banner = null)}>{t.dismiss}</button>
          </div>
        {/if}
        <!-- Real problems only (the "On purpose?" card below has the rest); "Everything looks fine" only when it found nothing. -->
        {#if scan && !active && (scanReal(scan).length || !scanFound(scan).length)}
          {@const found = scanReal(scan).length}
          {@const fix = scanFixable(scan).length}
          <div class="banner {found ? 'calm' : 'ok'}" role="status" transition:slide={motion}>
            <Lamp tone={found ? "ask" : "ok"} size={30} />
            <!-- The space as an expression: Svelte trims whitespace at the start of an {#if} block ("2 things.Fix them?"). -->
            <p>{t.firstScan(found)}{#if fix}{" "}{t.fixThem(fix, found)}{/if}</p>
            {#if fix}
              <button class="btn primary" onclick={() => fixScan(true)}>{t.yes}</button>
              <button class="btn" onclick={() => fixScan(false)}>{t.no}</button>
            {:else}
              <button class="btn" onclick={() => fixScan(false)}>{t.dismiss}</button>
            {/if}
            {#if found}<button class="link" onclick={() => showDetails(scan!)}>{t.details}</button>{/if}
          </div>
        {/if}
        {#if (asks.length || policies.length) && !active}
          <section class="group onpurpose" aria-labelledby="onpurpose" transition:slide={motion}>
            <div class="head">
              <h2 id="onpurpose">{asks.length ? t.onPurpose : t.policyLabel}</h2>
              {#if asks.length > 2}<button class="btn small" onclick={() => keepAsk(asks)}>{t.keepAll}</button>{/if}
              <button class="x" aria-label={t.dismiss} title={t.dismiss} onclick={() => ((asks = []), (policies = []), focusHeading())}><Icon name="x" /></button>
            </div>
            {#if asks.length}
              <ul aria-labelledby="onpurpose">
                {#each asks as f (f.id)}
                  <li transition:slide={motion}>
                    <span>{f.summary}</span>
                    <button class="btn small" aria-label="{t.keep}: {f.summary}" onclick={() => keepAsk([f])}>{t.keep}</button>
                    <button class="btn small primary" aria-label="{t.flagFix}: {f.summary}" onclick={() => fixAsk(f)} disabled={!!active}>{t.flagFix}</button>
                  </li>
                {/each}
              </ul>
            {/if}
            {#if policies.length}
              {#if asks.length}<h3 class="label" id="policy-label">{t.policyLabel}</h3>{/if}
              <ul aria-labelledby={asks.length ? "policy-label" : "onpurpose"}>
                {#each policies as f (f.id)}<li><span>{f.summary}</span></li>{/each}
              </ul>
              <p class="note">{t.policyNote}</p>
            {/if}
          </section>
        {/if}
        {#if hid}
          <div class="banner calm hid" role="status" transition:slide={motion}>
            <p>{hid.error ?? t.hidden(hid.forGood)}</p>
            {#if !hid.error}<button class="btn" onclick={() => showAgain(hid!.f)}>{t.undoHide}</button>{/if}
          </div>
        {/if}
        {#if phoneOffer && !active && !tour}
          <div class="banner calm" role="status" transition:slide={motion}>
            <!-- Set up: the disclosure (Play's AccessibilityService policy), then straight to Android's switch. -->
            {#if !phoneSteps}
              <p>{t.phone.offer}</p>
              <button class="btn primary" onclick={() => (phoneSteps = true)}>{t.phone.setUp}</button>
            {:else}
              <p>{t.phone.disclosure}</p>
              {#if restricted}
                <p>{t.phone.restricted}</p>
                <button class="btn" onclick={() => phoneOpen("app_info")}>{t.phone.openAppInfo}</button>
              {/if}
              <p>{t.phone.helperStep}</p>
              <button class="btn primary" onclick={() => phoneOpen("accessibility")}>{t.phone.agree}</button>
            {/if}
            <button class="btn" onclick={() => { phoneOffer = false; try { localStorage.setItem(PHONE_KEY, "no"); } catch {} }}>{t.phone.later}</button>
          </div>
        {/if}
        <h1 tabindex="-1">{t.homeTitle}</h1>
        {#if active}<p class="sub" role="status">{t.busy}</p>{/if}
        <!-- Windows Settings-style list. Hints are for assistive tech only (aria-describedby); the one visible
             subtitle is a flagged row's reason, because that is real status. Temporary rows for problems in other
             categories come first (also in Tab order) and have no number key, so 1-6 never move. -->
        {#if spawned.length}
          <h2 class="label eyebrow" id="noticed" transition:slide={motion}>{t.noticedLabel}</h2>
          <div class="group cats" role="group" aria-labelledby="noticed" transition:slide={motion}>
          {#each shownSpawned as f, i (flagKey(f))}
            <div class="line" transition:slide={motion}>
              <button class="cat flagged" data-spawn={i} onclick={() => start({ category: f.category }, false)} disabled={!!active}>
                <span class="tile"><Icon name={iconFor(f.category)} /><i class="dot" aria-hidden="true"></i></span>
                <span class="what">
                  <b>{f.title}</b>
                  {#if f.maybe_deliberate}<small>{t.flagReason(f.summary, true)}</small>
                  {:else if f.summary && f.summary !== f.title}<small>{f.summary}</small>{/if}
                </span>
              </button>
              {@render flagActs(f)}
            </div>
          {/each}
          {#if shownSpawned.length < spawned.length}
            <button class="cat more" transition:slide={motion} onclick={showAll}>
              <span class="tile"><Icon name="chevron" /></span>
              <span class="what"><b>{t.moreProblems(spawned.length - shownSpawned.length)}</b></span>
            </button>
          {/if}
          </div>
        {/if}
        <div class="group cats">
          {#each tiles as c}
            {@const f = rowFlags.get(c)}
            <div class="line">
            <button
              id="cat-{c}"
              class="cat"
              class:flagged={!!f}
              onclick={() => start({ category: c }, false)}
              disabled={!!active}
              aria-keyshortcuts={String(tiles.indexOf(c) + 1)}
              aria-describedby="hint-{c}"
            >
              <span class="tile"><Icon name={c} />{#if f}<i class="dot" aria-hidden="true" transition:fade={motion}></i>{/if}</span>
              <span class="what">
                <b>{t.categories[c].label}</b>
                {#if f}<small transition:slide={motion}>{t.flagReason(f.summary, f.maybe_deliberate)}</small>{/if}
              </span>
              <kbd aria-hidden="true">{tiles.indexOf(c) + 1}</kbd>
            </button>
            {#if f}{@render flagActs(f)}{/if}
            </div>
          {/each}
        </div>
        <!-- Wi-Fi speed and Recover sit in their own group under the main list, not in it: they aren't problems to
             fix, and the main rows and their number keys 1-6 never move. No number keys. The speed is measured only
             here, when the user asks (it uses about 20 MB of data), never in the background. -->
        {#if speedTile || recoverTile || phoneTile}
          <div class="group cats">
            {#if speedTile}
              <button class="cat" onclick={() => start({ category: "internet", answer: { [SPEED]: "1" } }, false)} disabled={!!active}>
                <span class="tile"><Icon name="speed" /></span>
                <span class="what"><b>{t.speed.title}</b></span>
              </button>
            {/if}
            {#if recoverTile}
              <button class="cat" onclick={() => { recoverAsk = ""; recover = true; focusHeading(); }} disabled={!!active}>
                <span class="tile"><Icon name="recover" /></span>
                <span class="what"><b>{t.recover.title}</b></span>
              </button>
            {/if}
            {#if phoneTile}
              <button class="cat" onclick={() => { phoneView = {}; focusHeading(); }} disabled={!!active}>
                <span class="tile"><Icon name="phone" /></span>
                <span class="what"><b>{t.phoneCheck.tile}</b></span>
              </button>
            {/if}
          </div>
        {/if}
        <div hidden>
          {#each tiles as c}<span id="hint-{c}">{t.categories[c].hint}</span>{/each}
        </div>
        {#if recent.length}
          <div class="labelrow"><h2 class="label">{t.recently}</h2>{#if !demo}<button class="link" onclick={() => go("past")}>{t.seeAll}</button>{/if}</div>
          <Rows
            label={t.recently}
            rows={recent.map((r) => ({ state: pastState(r), text: pastLine(r), end: `${t.outcome[pastOutcome(r)]} · ${shortWhen(r)}`, open: demo ? undefined : () => showDetails(r) }))}
          />
        {/if}
      </div>
      {#if online && !demo}
        <form class="float glass" onsubmit={(e) => { e.preventDefault(); if (text.trim() && !active) { ask(text.trim(), true); text = ""; } }}>
          <label class="sr-only" for="describe">{t.describeLabel}</label>
          <input id="describe" bind:value={text} placeholder={t.describePlaceholder} autocomplete="off" disabled={!!active} />
          <button class="go" aria-label={t.describeSubmit} disabled={!text.trim() || !!active}><Icon name="arrow" /></button>
        </form>
      {/if}
    {:else if nav === "fix" && fixRun}
      {@const run = fixRun}
      {@const r = run.result}
      <!-- Ends with steps only the user can do (no question): what's wrong in one line first, then the steps. -->
      {@const userSteps = r?.status === "needs_user" && !r.needs_user && !run.calm}
      <!-- Steps Ask Autoheal does itself here (`assist`): its one line and button first, the steps stay as the other way. -->
      {@const assistable = userSteps && !!r?.assist && assistant && (online || needsSignIn)}
      <!-- A fix Autoheal offers shows only its one-line question; the why and the checks are behind Details. -->
      {@const offer = r?.status === "needs_user" && !!r.needs_user?.kind.startsWith("confirm_") && !run.calm}
      <!-- Healthy with tips: the short line is the heading (a longer answer goes under the usual one), the tips fold under it.
           A fixed result's tips (what advisory rules found: a weak WiFi signal) fold under it the same way. -->
      {@const tips = (r?.status === "healthy" || r?.status === "fixed") && r.tips?.length ? r.tips : null}
      {@const head = (!!tips || phone) && r?.status === "healthy" && shortLine(r.summary)}
      <!-- Room under the content for the buttons, also when their labels wrap onto more lines (narrow window). -->
      <div class="scroll" style:--below-capsule={footH > 58 ? `max(${footH + 18}px, var(--below-capsule-min, 0px))` : null}>
        <div class="result" class:solo={userSteps}>
          {#if !userSteps}<div class="hero">
            <Lamp tone={run.tone} />
            <h1 tabindex="-1">
              {#if run.error}{t.errorTitle}
              {:else if !r && Object.values(run.params.answer ?? {}).includes("no")}{t.declinedTitle}
              {:else if !r}{catText(run.category).working}…
              {:else if run.undo === "done"}{t.undoneTitle}
              {:else if run.calm}{t.declinedTitle}
              {:else if r.status === "fixed"}{catText(run.category).fixed}
              {:else if r.status === "healthy"}{head ? r.summary : t.healthyTitle}
              {:else if r.status === "not_your_fault"}{t.notYourFaultTitle}
              {:else if r.status === "needs_user"}{t.needsUserTitle}
              {:else if r.status === "needs_reboot"}{t.rebootTitle}
              {:else}{t.failedTitle}{/if}
            </h1>
            <!-- A question whose card already says the same words: said once. -->
            {#if !head && !offer && !(r?.needs_user && !run.calm && r.summary === r.needs_user.prompt)}<p>
              {#if run.error}{t.errorHint}
              {:else if !r}{run.longRun ? t.workingLong : t.workingLead}
              {:else if run.undo === "done"}{t.undone}
              {:else if run.calm && r.status !== "failed"}{t.declinedLead}
              {:else}{r.summary}{/if}
            </p>{/if}
            {#if !r && !run.error}
              <p class="step" aria-live="polite">{run.step}</p>
            {/if}
          </div>{/if}

          <div class="detail">
            {#if r && userSteps}
              <h1 tabindex="-1" class="lead">{r.summary}</h1>
              {#if assistable}
                <div class="group ask assist" role="group" aria-labelledby="assist-note">
                  <p id="assist-note" class="question">{t.assistNote}</p>
                  <div class="actions"><button class="btn primary" onclick={() => assist(run)}>{t.assistDo}</button></div>
                </div>
              {/if}
              <Rows rows={stepRows(r.steps_for_user)} label={t.userStepsTitle(r.steps_for_user.length)} />
              {#if r.os_limit}<p class="hint limit"><Icon name="lock" />{t.osLimit(osName)}</p>{/if}
            {:else if !r && !run.error}
              {#if run.progressRows.length}
                <h2 class="label">{t.stepsTitle}</h2>
                <Rows small rows={run.progressRows.slice(-6)} label={t.stepsTitle} />
              {/if}
            {:else if r && run.calm}
              {#if run.applied.length}<Changes {run} />{/if}
            {:else if r?.status === "needs_user" && r.needs_user}
              {@const need = r.needs_user}
              {#if need.options?.length}
                <!-- A choice (which printer to use): one button per option, the answer is its name. -->
                <div class="group ask" role="group" aria-labelledby="question">
                  <p id="question" class="question">{need.prompt}</p>
                  <div class="choices">
                    {#each need.options as o}
                      <button class="btn choice" onclick={() => reply(run, need.kind, o, false)}><Icon name={iconFor(run.category)} />{o}</button>
                    {/each}
                  </div>
                  <div class="actions"><button class="btn" onclick={done}>{t.cancel}</button></div>
                </div>
              {:else if need.kind.startsWith("confirm_")}
                <div class="group ask" role="group" aria-labelledby="question">
                  <p id="question" class="question">{need.prompt}</p>
                  <div class="actions">
                    <button class="btn primary" onclick={() => reply(run, need.kind, "yes", false)}>{t.yes}</button>
                    <button class="btn" onclick={() => reply(run, need.kind, "no", false)}>{t.no}</button>
                  </div>
                </div>
                {@render details(r)}
              {:else}
                {@const secret = need.kind.includes("password")}
                <form class="group ask" onsubmit={(e) => { e.preventDefault(); if (answer) reply(run, need.kind, answer, false); }}>
                  <label for="answer" class="question">{need.prompt}</label>
                  <input id="answer" class="field" type={secret && !showAnswer ? "password" : "text"} bind:value={answer} autocomplete="off" />
                  {#if secret}<label class="check"><input type="checkbox" bind:checked={showAnswer} /> {t.showPassword}</label>{/if}
                  <div class="actions">
                    <button class="btn primary" disabled={!answer}>{t.continue}</button>
                    <button type="button" class="btn" onclick={done}>{t.cancel}</button>
                  </div>
                </form>
              {/if}
            {:else if r}
              {#if (r.status === "fixed" || r.status === "failed") && run.applied.length}
                <Changes {run} onundo={() => undoRun(run)} />
              {/if}
              {#if r.status === "fixed"}{@render details(r)}{/if}
              {#if r.status === "needs_reboot"}
                {#if run.applied.length}<Changes {run} />{/if}
                <p class="hint">{t.rebootHint}</p>
              {/if}
              {#if r.steps_for_user.length}
                <h2 class="label">{t.notYourFaultSteps}</h2><Rows rows={stepRows(r.steps_for_user)} />
              {/if}
              {#if r.status === "not_your_fault"}<p class="hint">{t.providerHint}</p>{/if}
              {#if r.status === "not_your_fault" && r.category === "internet" && assistant && !online && !phone && !run.note}<p class="hint">{t.hotspotHint}</p>{/if}
              {#if measured(r)}
                <h2 class="label">{t.speed.title}</h2><Rows rows={speedRows(r, run.speedBefore, t)} label={t.speed.title} />
              {/if}
              {#if tips}<Tips category={r.category} {tips} onstill={assistant && online ? () => stillBroken(run, false) : undefined} hint={firstTell} />{/if}
              {#if r.findings.length && r.status !== "needs_reboot" && r.status !== "fixed"}
                <h2 class="label">{t.stepsTitle}</h2><Rows small rows={checkRows(r, 4)} />
              {/if}
              <!-- Other real printers set up, the default works: switching is offered, never asked. Answering "" to the
                   choice asks the question ("Which printer do you want to use?"). -->
              {#if (r.status === "healthy" || r.status === "fixed") && printerChoices(r).length > 1 && !demo}
                <button class="link other" onclick={() => start({ category: run.category, answer: { choose_printer: "" } }, false)}>
                  <Icon name="printer" />{t.otherPrinter}
                </button>
              {/if}
              {#if r.status === "healthy" && !tips && !phone}<p class="hint">{t.healthyHint}</p>{/if}
            {/if}
            {#if r && !run.calm && r.category !== "computer" && nudge(r, run.params.text, run.params.conversation_id)}
              <p class="hint nudge">{ios ? t.mobile.nudgeIos : t.mobile.nudgeAndroid} <button class="link" onclick={() => (linkOpen = true)}>{ios ? t.mobile.link.buttonIos : t.mobile.link.button}</button></p>
            {/if}
            {#if run.note && run.undo !== "done"}<p class="note" role="status">{run.note}{#if run.saved} <button class="btn" onclick={() => api.revealFile(run.saved).catch(console.error)}>{t.showIn(osName)}</button>{/if}</p>{/if}
          </div>
        </div>
      </div>

      {#if !r || r.status !== "needs_user" || run.calm || userSteps}
        <div class="float end glass" bind:clientHeight={footH}>
          {#if run.error}
            <button class="btn" onclick={done}>{t.back}</button>
            <button class="btn primary" onclick={() => start(run.params, false)}>{t.tryAgain}</button>
          {:else if !r}
            <button class="btn" onclick={stop}>{t.stop}</button>
          {:else if r.status === "needs_reboot" && !run.calm}
            <button class="btn" onclick={done}>{t.later}</button>
            <button class="btn primary" onclick={() => restart(run)}>{t.restartNow}</button>
          {:else if r.status === "not_your_fault" || userSteps}
            {#if assistant && !phone}{@render tell(run)}{/if}
            <!-- An explainer (the Mac or computer check, the iPhone's battery) has nothing to check again: Done only. -->
            {@const explainer = phone && (run.category === "computer" || run.category === "battery")}
            <button class="btn" class:primary={explainer} onclick={done}>{t.done}</button>
            {#if !explainer}<button class="btn" class:primary={!assistable} onclick={() => start({ category: run.category, text: run.params.text }, false)}>{t.checkAgain}</button>{/if}
          {:else}
            <!-- Done first in weight; then the way on when this wasn't what the user needed; Undo sits with the changes.
                 The website demo has no "Tell Autoheal" (`assistant` is false there) and no Save report. -->
            {#if !demo && !phone}<button class="link" onclick={() => saveRun(run)}>{t.saveReport}</button>{/if}
            {#if !run.calm && run.undo !== "done" && assistant && !tips && !phone}{@render tell(run)}{/if}
            <!-- Measure again after a change (another band, closer to the router): the card shows the one before. -->
            {#if measured(r)}<button class="btn" onclick={() => start(run.params, false)}>{t.checkAgain}</button>{/if}
            <button class="btn primary" onclick={done}>{t.done}</button>
          {/if}
        </div>
      {/if}
    {:else if nav === "chat"}
      <Chat
        {turns}
        {queued}
        {online}
        {why}
        {note}
        busy={!!active}
        signedIn={!!account}
        onsignedin={refreshStatus}
        onnew={() => { clearChat(); document.getElementById("reply")?.focus(); }}
        onsend={(s, images) => (active ? queued.push({ id: ++queueNo, text: s, images }) : ask(s, false, images))}
        onunqueue={(id) => (queued = queued.filter((q) => q.id !== id))}
        onreply={(run, kind, value) => reply(run, kind, value, true)}
        onstop={stop}
        onundo={async (run) => {
          // Said in the conversation's language (the answer's), as its lines are, not the app's (Windows re-run).
          const s = answerStrings(run.result);
          await undoRun(run);
          turns.push({ ai: run.undo === "done" ? s.undone : run.note === t.undoFailed ? s.undoFailed : run.note });
        }}
        onsave={demo ? undefined : saveRun}
        onrestart={restart}
        onretry={(run, said) => { const { answer: _, ...again } = run.params; start(again, true, said); }}
        onworks={(run) => {
          api.chatClick(convo, "done");
          // In the language of the answer it replies to (issue #29).
          const s = answerStrings(run.result);
          const [me, ai] = run.result?.order ? [s.orderWorks, s.orderGlad] : [s.chatWorks, s.chatGlad];
          turns.push({ me }, { ai });
        }}
        onstill={demo ? undefined : (run) => { api.chatClick(convo, "tell_autoheal"); stillBroken(run, true); }}
        onlist={() => go("fix", true)}
        ondetails={demo || phone ? undefined : (run) => { api.chatClick(convo, "details", run.result?.run_id); showDetails(run.result!); }}
        onrecover={openRecover}
        onreport={demo || phone ? undefined : reportChat}
        examples={demo ? demoExamples() : undefined}
        onnudge={phone ? () => (linkOpen = true) : undefined}
      />
    {:else if nav === "past"}
      <div class="scroll">
        <h1 tabindex="-1">{t.historyTitle}</h1>
        <History focus={pastFocus} chat={chatAction} onreport={demo ? undefined : (r) => (reportAbout = { runIds: [r.run_id] })} />
      </div>
      {#if pastFocus}
        <div class="float end"><button class="btn" data-back aria-keyshortcuts="Escape" onclick={detailsBack}>{t.goBack}</button></div>
      {/if}
    {:else}
      <div class="scroll">
        <h1 tabindex="-1">{t.settingsTitle}</h1>
        {#if assistant && (account !== undefined || needsSignIn)}
          <dl class="group settings account">
            {#if account}
              <div><dt>{t.account.label}</dt><dd class="license">{account.email}<button class="btn" onclick={signOut} disabled={accountBusy}>{t.account.signOut}</button></dd></div>
              <div>
                <dt>{t.account.plan}</dt>
                <dd class="license">{t.account.plans[account.plan] ?? account.plan}<!-- Not on the iPhone: a purchase outside the App Store (guideline 3.1.1). -->{#if !ios}<button class="btn" disabled={!account.upgrade_url} onclick={() => api.openAccountPage(account!.upgrade_url!).catch(console.error)}>{t.account.upgrade}</button>{/if}</dd>
              </div>
              <div><dt>{t.chatTitle}</dt><dd>{t.account.usage(account.used, account.limit, resetsOn)}</dd></div>
              {#if account.computer_used}<div><dt>{t.account.computer}</dt><dd>{t.account.usage(account.computer_used, account.limit, resetsOn)}</dd></div>{/if}
              {#if deleting}
                <div class="confirm">
                  <dt>{t.account.delete}</dt>
                  <dd>
                    <p role="alert">{deleting === "failed" ? t.account.deleteFailed : t.account.deleteWarn}</p>
                    <span class="yesno">
                      <button class="btn" onclick={() => askDelete(false)} disabled={accountBusy}>{t.cancel}</button>
                      <button class="btn danger" onclick={deleteAccount} disabled={accountBusy}>{deleting === "failed" ? t.tryAgain : t.account.deleteYes}</button>
                    </span>
                  </dd>
                </div>
              {:else}
                <div class="delete"><dt>{t.account.delete}</dt><dd><button class="btn" onclick={() => askDelete(true)}>{t.account.deleteButton}</button></dd></div>
              {/if}
            {:else}
              <div><dt>{t.account.label}</dt><dd><SignIn ondone={accountDone} /></dd></div>
            {/if}
          </dl>
        {/if}
        {#if android}<PhoneSetup onstate={(s) => s.helper && (phoneOffer = false)} />{/if}
        <dl class="group settings">
          {#if !phone}<div><dt>{t.settingsHelper}</dt><dd>{t.helperState[helper]}</dd></div>{/if}
          {#if assistant && !phone}<div><dt>{t.settingsInternet}</dt><dd>{t.internetState(online)}</dd></div>{/if}
          {#if prefs}
            {#if !phone}
            <div>
              <dt><label for="auto-brightness">{t.settingsBrightness}</label></dt>
              <dd>
                <input id="auto-brightness" class="switch" type="checkbox" role="switch" aria-describedby="brightness-hint"
                  checked={prefs.auto_brightness} onchange={(e) => setPref({ auto_brightness: e.currentTarget.checked })} />
                <span id="brightness-hint" hidden>{t.settingsBrightnessHint}</span>
              </dd>
            </div>
            {/if}
            {#if prefs.warn_bluetooth !== undefined && tiles.includes("bluetooth")}
              <div>
                <dt><label for="warn-bluetooth">{t.settingsBluetooth}</label></dt>
                <dd>
                  <input id="warn-bluetooth" class="switch" type="checkbox" role="switch" aria-describedby="bluetooth-hint"
                    checked={prefs.warn_bluetooth} onchange={(e) => setPref({ warn_bluetooth: e.currentTarget.checked })} />
                  <span id="bluetooth-hint" hidden>{t.settingsBluetoothHint}</span>
                </dd>
              </div>
            {/if}
            {#if assistant && prefs.share_chats !== undefined}
              <div>
                <dt><label for="share-chats">{t.settingsShare}</label></dt>
                <dd>
                  <input id="share-chats" class="switch" type="checkbox" role="switch"
                    checked={prefs.share_chats} onchange={(e) => setShare(e.currentTarget.checked)} />
                </dd>
              </div>
            {/if}
          {/if}
          <div>
            <dt><label for="language">{t.settingsLanguage}</label></dt>
            <dd>
              <select id="language" value={lang.current} onchange={(e) => setLang(e.currentTarget.value as Lang)}>
                {#each Object.entries(languages) as [code, l]}<option value={code} lang={code}>{l.name}</option>{/each}
              </select>
            </dd>
          </div>
          <div>
            <dt><label for="look">{t.settingsLook}</label></dt>
            <dd>
              <select id="look" value={look.current} onchange={(e) => setLook(e.currentTarget.value as Look)}>
                {#each looks as l}<option value={l}>{t.looks[l]}</option>{/each}
              </select>
            </dd>
          </div>
          <div><dt>{t.settingsVersion}</dt><dd>{running}{testBuild ? " · Test build" : ""}</dd></div>
          <div><dt>{t.settingsTour}</dt><dd><button class="btn" onclick={() => (tour = true)}>{t.showTour}</button></dd></div>
          <div>
            <dt>{t.settingsLicense}</dt>
            <dd class="license">AGPL-3.0-or-later{#if api.LINKS.source}<button class="btn" onclick={() => api.openLink("source")}>{t.sourceCode}</button>{/if}</dd>
          </div>
          <div>
            <dt>{t.settingsLicenses}</dt>
            <dd><button class="btn" aria-expanded={notices !== null} aria-controls="notices" onclick={toggleNotices}>{t.licensesToggle(notices !== null)}</button></dd>
          </div>
        </dl>
        {#if notices !== null}
          <pre id="notices" class="group notices">{notices}</pre>
        {/if}
        {#if choices.length}
          {@const again = prefs?.baseline ? t.askAgain : t.showAgain}
          <h2 class="label" id="dismissed-label">{t.settingsChoices}</h2>
          <div class="group settings dismissed" role="list" aria-labelledby="dismissed-label">
            {#each choices as d (d.category + "/" + d.root_cause)}
              <div role="listitem">
                <span class="what">{d.title}</span>
                <span class="tag">{t.choiceTag[d.decision]}</span>
                <button class="btn" aria-label="{again}: {d.title}" onclick={() => askAgain(d)}>{again}</button>
              </div>
            {/each}
          </div>
        {/if}
        {#if import.meta.env.DEV && helper === "mock"}
          <h2 class="label">Demo controls (dev only)</h2>
          <div class="group dev">
            <label>Scenario
              <select bind:value={dev.scenario} onchange={() => { settings.scenario = dev.scenario; refreshStatus(); }}>
                {#each scenarios as s}<option>{s}</option>{/each}
              </select>
            </label>
            <label><input type="checkbox" bind:checked={dev.online} onchange={() => { settings.online = dev.online; refreshStatus(); }} /> Online</label>
            <button class="btn" onclick={api.simulateServiceEvent}>Simulate background fix</button>
            <button class="btn" onclick={api.simulateFlag}>Simulate new problem</button>
            <button class="btn" onclick={api.simulateTrayOpen}>Simulate tray click</button>
            <span class="traypeek" data-tray={health}><StatusDot state={health} />Tray: {t.trayTip(health, flags.length, maybe)}</span>
          </div>
        {/if}
      </div>
    {/if}
  </main>
</div>

{#if required}
  <div class="required" data-tauri-drag-region>
    <Logo size={48} />
    <h1>{t.updateRequired}</h1>
    <!-- svelte-ignore a11y_autofocus -->
    <button class="btn primary" autofocus disabled={updating} onclick={updateNow}>{updating ? t.updating : t.updateNow}</button>
    {#if updateFailed}
      <!-- Only when installing failed (offline, a damaged download): the download page as the way out. -->
      <p role="status">{t.updateFailed}</p>
      <button class="link" onclick={() => api.openDownload(release?.url ?? api.DOWNLOAD)}>{t.download}</button>
    {/if}
  </div>
{:else if tour}<Tour count={tiles.length} chat={assistant} speed={speedTile} brightness={!!prefs && !phone} bluetooth={prefs?.warn_bluetooth !== undefined && tiles.includes("bluetooth")} sharing={prefs?.share_chats} onprefs={() => (loadPrefs(), refreshStatus())} tray={phone ? "" : document.documentElement.dataset.os} signIn={needsSignIn} onsignedin={refreshStatus} onclose={closeTour} />{/if}
<HelperSetup bind:this={setup} onchange={refreshStatus} />
{#if a11y}<A11yGuide status={a11y.status} ondone={a11yDone} />{/if}
{#if fdaFor}<FdaGuide check={fdaCheck} onlater={fdaLater} />{/if}
{#if reportAbout}<ReportDialog about={reportAbout} onclose={() => (reportAbout = null)} />{/if}
{#if signInAsk}<SignInDialog other={!!account && why === "code_disabled"} onsignedin={refreshStatus} ondone={signInDone} />{/if}
{#if linkOpen}<LinkCheck signedIn={!!account} onsteps={() => ((linkOpen = false), start({ category: "computer" }, false))} onclose={() => (linkOpen = false)} />{/if}
{#if demo}<Demo flag={addFlag} start={(c) => start({ category: c }, false)} busy={() => !!active} done={() => { recover = false; done(); }} {go} nav={() => nav} />{/if}

<style>
  .app {
    --top: 40px;
    height: 100vh;
    display: grid;
    grid-template-columns: 220px 1fr;
    grid-template-rows: var(--top) 1fr;
    min-width: 720px;
  }
  /* The website demo has no Back / Forward: no header row but the macOS one. */
  .app.demo { --top: 8px; }
  :global([data-material][data-os="windows"]) .app.demo { --top: 0px; }
  :global([data-material][data-os="macos"]) .app { --top: 38px; }
  .chrome {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 2px;
    padding-left: 10px;
    font-size: 13px;
    user-select: none;
  }
  .app.demo .chrome, :global([data-phone]) .chrome { display: none; }
  :global([data-material][data-os="macos"]) .app .chrome { display: flex; padding-left: 80px; }
  .hb {
    width: 32px; height: 28px; border-radius: 6px; display: grid; place-items: center; padding: 0;
    background: none; border: 0; color: var(--w-fg);
  }
  .hb :global(.ic) { width: 16px; height: 16px; }
  .hb.back :global(.ic) { transform: scaleX(-1); }
  .hb:hover:not(:disabled) { background: var(--row-hover); }
  .hb:active:not(:disabled) { background: var(--row-press); }
  .hb:disabled { color: var(--w-sub); opacity: 0.45; cursor: default; }
  /* The name shows in the header only where there is no title bar (macOS's overlay); Windows has its own. */
  .chrome .title { display: none; }
  :global([data-material][data-os="macos"]) .chrome .title { display: inline-flex; margin-left: 4px; }
  :global([data-material][data-os="macos"]) .app.demo .chrome .title { margin-left: -8px; }
  .chrome .title { align-items: baseline; gap: 8px; padding: 2px 8px; border-radius: 8px; background: var(--chrome-bg); }

  .side { grid-area: 2 / 1; padding: 6px 10px 14px; background: var(--nav-bg); display: flex; flex-direction: column; gap: 2px; min-height: 0; }
  nav { display: grid; gap: 2px; }
  .nav {
    display: flex; align-items: center; gap: 12px; min-height: 42px; padding: 8px 12px; border-radius: var(--r);
    background: none; border: 1px solid transparent; text-align: left; position: relative; font-size: 15px;
  }
  .nav :global(.ic) { color: var(--w-sub); }
  /* The backplate (dark under see-through glass) is the whole column's: one per item made idle items look selected. */
  .nav:hover { background: var(--row-hover); }
  /* Light: glass selection. Dark (Graphite): a plain 10% fill (tokens in app.html). */
  .nav.on {
    background: var(--nav-on-bg); border-color: var(--nav-on-border); box-shadow: var(--nav-on-shadow);
    -webkit-backdrop-filter: var(--nav-on-blur); backdrop-filter: var(--nav-on-blur);
  }
  .nav.on :global(.ic) { color: var(--acc); }
  :global([data-os="windows"]) .nav.on::before {
    content: ""; position: absolute; left: -1px; top: calc(50% - var(--pill-h) / 2); height: var(--pill-h); width: 3px; border-radius: 3px; background: var(--acc);
  }
  .spacer { flex: 1; }
  .health {
    margin: 0 2px 8px; padding: 10px 12px; border-radius: 10px; font-size: 13.5px; display: grid; gap: 2px; text-align: left;
    background: var(--health-bg); border: 1px solid var(--health-border); box-shadow: inset 0 1px 0 var(--health-spec);
  }
  button.health:hover { background: var(--row-hover); }
  /* The dot on the first line of a two-line title; the line under it starts where the title's text does. */
  .health b { display: flex; align-items: flex-start; gap: 8px; font-weight: 600; }
  .health b :global(.sd) { flex: none; margin-top: 2px; }
  .health small { color: var(--w-sub); padding-left: 24px; }
  .update { display: flex; flex-wrap: wrap; align-items: center; margin: 0 2px 4px; }
  .update span { flex: 1; padding: 8px 10px 0; color: var(--w-sub); font-size: 13px; }
  .update .link { flex-basis: 100%; text-align: left; padding: 2px 10px 8px; }
  .update .x { position: static; }
  /* Below version.json's `min`: the whole window, nothing else to do but update. */
  .required {
    position: fixed; inset: 0; z-index: 20; display: grid; place-content: center; justify-items: center; gap: 18px;
    background: var(--surface); color: var(--w-fg);
  }

  /* The main panel floats on the base layer: inset right and bottom, all corners round. */
  .pane {
    grid-area: 2 / 2; position: relative; min-height: 0; margin: 0 8px 8px 0; overflow: hidden;
    background: var(--pane); border: 1px solid var(--card-stroke); border-radius: calc(var(--r) + 4px);
    box-shadow: var(--pane-shadow), inset 0 1px 0 var(--edge);
  }
  :global([data-os="windows"]) .pane { border-radius: 8px; }
  :global([data-os="macos"]) .pane { border-radius: 12px; }
  /* Vertical only: a horizontal bar (even for a moment, e.g. during a row's slide) would add a scroll corner. */
  .scroll { height: 100%; overflow: hidden auto; padding: 26px 30px 0; display: grid; grid-auto-rows: max-content; gap: 16px; align-content: start; }
  /* Room under "Recently" (or the last row) for the capsule, so the end of the list scrolls clear of it. */
  .scroll::after { content: ""; height: var(--below-capsule); }
  h1 { font-size: 26px; font-weight: 600; line-height: 1.2; letter-spacing: -0.01em; }
  h1:focus { outline: none; }
  .sub { color: var(--w-sub); margin: -8px 0 0; }

  /* Category list (review variant B): one line per row; hover and pressed are quiet fills, never an outline. */
  .cats { display: grid; }
  .cat {
    display: flex; align-items: center; gap: 14px; min-height: 56px; padding: 8px 16px; text-align: left;
    background: none; border: 0; border-radius: 0;
  }
  .cats > * + * { border-top: 1px solid var(--hair); }
  /* A flagged row: its own button, then Fix and keep-it under the text (a button can't hold another). */
  .line { position: relative; display: grid; }
  /* Same space above the text and below the buttons, and a clear gap between them. */
  .line:has(.acts) .cat { padding-top: 12px; padding-bottom: 0; }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; padding: 10px 16px 14px 70px; }
  .btn.small { min-height: 32px; padding: 4px 14px; font-size: 14px; }
  .x {
    position: absolute; right: 12px; top: calc(50% - 16px); width: 32px; height: 32px; border-radius: 8px;
    display: grid; place-items: center; background: none; border: 0; color: var(--w-sub);
  }
  .x:hover { background: var(--row-press); color: var(--w-fg); }
  .x :global(.ic) { width: 16px; height: 16px; }
  .cat:hover:not(:disabled) { background: var(--row-hover); }
  .cat:active:not(:disabled) { background: var(--row-press); color: var(--w-sub); }
  /* A flagged row is its button plus Fix / keep-it under it: the fill covers the whole row, not its top half (#30). */
  .line:has(.acts) .cat:hover:not(:disabled), .line:has(.acts) .cat:active:not(:disabled) { background: none; }
  .line:has(.acts):has(.cat:not(:disabled)):hover { background: var(--row-hover); }
  .line:has(.acts):has(.cat:active:not(:disabled)) { background: var(--row-press); }
  .cat:focus-visible { outline-offset: -3px; border-radius: var(--r); } /* .group clips rings drawn outside */
  .cat:disabled { opacity: 0.55; cursor: not-allowed; }
  .what { flex: 1; display: grid; min-width: 0; }
  .cat b { font-weight: 600; font-size: 16.5px; }
  .cat small { color: var(--warn); font-size: 14px; }
  .tile {
    position: relative; width: 40px; height: 40px; border-radius: 10px; background: var(--acc-soft); color: var(--acc); display: grid; place-items: center; flex: none;
    transition: background-color 0.22s, color 0.22s;
  }
  .flagged .tile { background: var(--warn-soft); color: var(--warn); }
  .more b { font-weight: 500; font-size: 15px; color: var(--w-sub); }
  .more .tile { background: none; color: var(--w-sub); }
  .more .tile :global(.ic) { transform: rotate(90deg); }
  @media (prefers-reduced-motion: reduce) {
    .tile { transition: none; }
  }
  .dot { position: absolute; top: -3px; right: -3px; width: 10px; height: 10px; border-radius: 50%; background: var(--warn); }
  kbd {
    min-width: 22px; height: 22px; padding: 0 6px; border-radius: 6px; border: 1px solid var(--hair);
    background: var(--key-bg); color: var(--w-sub); font: 600 12px/20px var(--f-text); text-align: center; flex: none;
  }
  .eyebrow { margin-bottom: -6px; }
  .labelrow { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: -6px; }
  .link { background: none; border: 0; color: var(--acc); font-size: 14px; font-weight: 600; padding: 6px; }
  .to-details { justify-self: start; color: var(--w-sub); padding: 6px 0; text-decoration: underline; }
  .to-details:hover { color: var(--w-fg); }
  .lead { font-size: 22px; }
  .other { justify-self: start; display: inline-flex; align-items: center; gap: 8px; border-radius: 8px; padding: 6px 8px; margin-left: -8px; }
  .other:hover { background: var(--row-hover); }
  .other :global(.ic) { width: 18px; height: 18px; }

  .banner { display: flex; align-items: center; gap: 14px; padding: 12px 14px; border-radius: var(--r); background: var(--ok-soft); border: 1px solid var(--hair); }
  .banner.calm { background: var(--acc-soft); }
  .banner p { margin: 0; flex: 1; }

  /* Result actions sit directly on the pane, like a dialog footer (review tweak 6): no tray behind them. */
  /* Never wider than the pane: the buttons shrink and their labels wrap (long German and Russian ones). */
  .float.end {
    background: none; border: 0; box-shadow: none; -webkit-backdrop-filter: none; backdrop-filter: none; padding: 0; gap: 10px;
    left: 24px; justify-content: flex-end;
  }
  .float.end > :global(*) { flex: 0 1 auto; min-width: 0; }
  /* A plain button floats over the list as it scrolls: near-opaque glass, so the rows under it never show through its label. */
  .float.end > :global(.btn:not(.primary)) { background: var(--glass-strong); -webkit-backdrop-filter: var(--blur); backdrop-filter: var(--blur); }
  .tell span { display: grid; text-align: left; line-height: 1.25; padding: 4px 0; }
  .tell small { font-weight: 400; font-size: 13px; color: var(--w-sub); }

  .result { display: grid; grid-template-columns: 1fr 1.15fr; gap: 30px; align-items: center; min-height: calc(100vh - 170px); }
  .result.solo { grid-template-columns: minmax(0, 640px); align-items: start; min-height: 0; }
  .hero { display: grid; justify-items: center; text-align: center; gap: 12px; }
  .hero p { margin: 0; color: var(--w-sub); max-width: 34ch; }
  .hero .step { color: var(--w-fg); font-weight: 600; min-height: 1.5em; }
  .detail { display: grid; gap: 12px; align-content: center; min-width: 0; }
  .detail .label { margin-bottom: -4px; }
  .hint, .note { color: var(--w-sub); margin: 0; font-size: 15px; }
  .limit { display: flex; gap: 8px; }
  .limit :global(.ic) { width: 16px; height: 16px; margin-top: 3px; }
  .ask { padding: 18px; display: grid; gap: 14px; }
  .question { font-weight: 600; font-size: 17px; margin: 0; }
  .field { width: 100%; padding: 11px 14px; border-radius: var(--r); border: 1px solid var(--edge); background: var(--pane); }
  .check { display: flex; gap: 10px; align-items: center; }
  .check input { width: 20px; height: 20px; accent-color: var(--acc-fill); }
  .actions { display: flex; gap: 10px; flex-wrap: wrap; }
  .choices { display: grid; gap: 8px; }
  .choice { justify-content: flex-start; white-space: normal; text-align: left; border-radius: var(--r); padding: 10px 16px; }
  .choice :global(.ic) { color: var(--acc); flex: none; }

  .settings { margin: 0; }
  .settings div { display: flex; justify-content: space-between; gap: 16px; padding: 13px 16px; }
  .settings div + div { border-top: 1px solid var(--hair); }
  .settings dt { font-weight: 600; }
  .settings dd { margin: 0; color: var(--w-sub); text-align: right; }
  .settings div:has(.switch, select) { align-items: center; }
  .settings label { cursor: pointer; }
  .dismissed div { align-items: center; }
  .tag { flex: none; font-size: 12.5px; color: var(--w-sub); padding: 2px 9px; border-radius: 999px; background: var(--acc-soft); }
  /* The first scan's "On purpose?" card (issue #53): one line per state, its buttons on the right. */
  .onpurpose .head { display: flex; align-items: center; gap: 8px; padding: 10px 8px 4px 16px; }
  .onpurpose h2 { flex: 1; font-size: 16px; font-weight: 600; }
  .onpurpose .x { position: static; flex: none; }
  .onpurpose ul { list-style: none; margin: 0; padding: 0; }
  .onpurpose li { display: flex; align-items: center; gap: 8px; padding: 8px 16px; min-height: 32px; }
  .onpurpose li + li { border-top: 1px solid var(--hair); }
  .onpurpose li span { flex: 1; min-width: 0; }
  .onpurpose li .btn { flex: none; }
  .onpurpose h3.label { margin: 10px 16px 2px; }
  .onpurpose .note { margin: 0; padding: 2px 16px 12px; color: var(--w-sub); font-size: 14px; }
  .license .btn { margin-left: 10px; }
  .account > div:not(.confirm) { align-items: center; }
  .settings .confirm { flex-direction: column; gap: 10px; }
  .confirm dd { display: grid; gap: 10px; text-align: left; color: var(--w-fg); }
  .confirm p { margin: 0; }
  .confirm .yesno { display: flex; gap: 8px; flex-wrap: wrap; }
  /* Signing in from Settings: the button and the waiting line sit at the row's end like every value. */
  .account dd :global(.signin) { justify-items: end; }
  .account dd :global(.signin .row) { justify-content: flex-end; }
  .btn.danger { background: var(--bad); color: var(--surface); border-color: transparent; }
  .notices { max-height: 50vh; overflow: auto; margin: 12px 0 0; padding: 13px 16px; font-size: 12px; white-space: pre-wrap; overflow-wrap: anywhere; }
  .settings select { min-height: 36px; padding: 0 10px; border-radius: 8px; background: var(--glass); border: 1px solid var(--hair); }
  /* A Windows-style toggle: native checkbox (keyboard, screen readers), drawn as a pill. */
  .switch {
    appearance: none; margin: 0; width: 40px; height: 20px; border-radius: 10px; position: relative; cursor: pointer; flex: none;
    border: 1px solid var(--w-sub); background: transparent; transition: background-color 0.15s;
  }
  .switch::after {
    content: ""; position: absolute; top: 3px; left: 3px; width: 12px; height: 12px; border-radius: 50%;
    background: var(--w-sub); transition: transform 0.15s;
  }
  .switch:checked { background: var(--acc-fill); border-color: transparent; }
  .switch:checked::after { transform: translateX(20px); background: var(--on-acc); }
  @media (prefers-reduced-motion: reduce) { .switch, .switch::after { transition: none; } }
  @media (forced-colors: active) { .switch { appearance: auto; } }
  .dev { padding: 12px 16px; display: flex; gap: 18px; align-items: center; flex-wrap: wrap; font-size: 14px; }
  .traypeek { display: flex; align-items: center; gap: 8px; }

  @media (max-width: 900px) {
    .result { grid-template-columns: 1fr; min-height: 0; }
  }
  /* The phone layout's column is narrow at any window width (the iPad's too): the same rule, as weak as the one above. */
  :global(:where([data-phone])) .result { grid-template-columns: 1fr; min-height: 0; }
  /* The phones: the pane fills the phone, the sections are a bottom bar (Settings is its last item); no number keys, no
     health card or update link (the phone's own store updates it). Edge to edge: the insets keep clear of the system bars. */
  :global([data-phone]) .app {
    grid-template-columns: 1fr; grid-template-rows: 1fr auto; min-width: 0; height: calc(100dvh - var(--kb, 0px));
    padding-top: env(safe-area-inset-top, 24px);
  }
  /* The iPad (issue #66): the phone layout as a centered column, the pane and the bottom bar under it; a narrow Split View
     window is phone width and fills. */
  :global([data-phone]) .app { max-width: 720px; margin-inline: auto; }
  :global([data-phone]) .pane { grid-area: 1 / 1; margin: 6px 8px 0; }
  :global([data-phone]) .side {
    grid-area: 2 / 1; flex-direction: row; align-items: stretch; gap: 0; padding: 2px 4px max(14px, env(safe-area-inset-bottom, 0px) - 6px);
  }
  /* A result's buttons wrap onto two lines at phone width, as in the website demo. */
  :global([data-phone]) .app { --below-capsule: calc(2 * 44px + 10px + 18px); --below-capsule-min: calc(2 * 44px + 10px + 18px); }
  :global([data-phone]) .float.end { left: 12px; right: 12px; flex-wrap: wrap; justify-content: flex-end; }
  /* Its two sections (Fix, Ask Autoheal; no History on the phones) and Settings: equal thirds. */
  :global([data-phone]) .side nav { display: flex; flex: 2; }
  :global([data-softkb]) .side { display: none; }
  :global([data-phone]) .nav {
    flex: 1; flex-direction: column; justify-content: center; gap: 2px; min-height: 48px; padding: 4px 2px; font-size: 12px;
    text-align: center; line-height: 1.2; min-width: 0;
  }
  /* One line under the icon, never two (issue #47). */
  :global([data-phone]) .nav span { max-width: 100%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  :global([data-phone]) .side > .nav { flex: 1; }
  :global([data-phone]) :is(.spacer, .health, .update) { display: none; }
  :global([data-phone]) .cat kbd { display: none; }
  :global([data-phone]) .banner { flex-wrap: wrap; }
  :global([data-phone]) .banner p { flex-basis: 100%; }
  /* Settings at phone width (large text too): a long value (an email) breaks, a value with its button wraps under it. */
  :global([data-phone]) .settings div { flex-wrap: wrap; }
  :global([data-phone]) .settings dd { min-width: 0; margin-left: auto; overflow-wrap: anywhere; }
  :global([data-phone]) .settings .btn { white-space: nowrap; }
  /* Touch targets: 44 px at least on the phones. */
  :global([data-phone]) :is(.settings .btn, .settings select, .banner .btn) { min-height: 44px; }
  :global([data-phone]) .license { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 8px; }
  :global([data-phone]) .license .btn { margin-left: 0; }

  /* The website demo on a phone: the pane alone, at the phone's own width. */
  @media (max-width: 600px) {
    .app.demo { grid-template-columns: 1fr; min-width: 0; --top: 0px; }
    .app.demo .side { display: none; }
    .app.demo .pane { grid-column: 1; margin: 0; }
    /* Long German or Russian result buttons go on two lines; the scroll keeps room for both. */
    .app.demo { --below-capsule: calc(2 * 44px + 10px + 18px); }
    .app.demo .float.end { left: 16px; right: 16px; flex-wrap: wrap; justify-content: flex-end; }
  }
</style>
