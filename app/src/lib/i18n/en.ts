// English: the source of truth for the app's words. Every other language file is typed by this one (`Strings`), so a
// missing or misshapen text fails `pnpm check`. Texts the service sends (results, flags, progress) come translated
// from it; these are only the app's own.
import { plural } from "./plural";

const p = plural("en");
// `stuck`: the healthy result's folded tips ("Still can't connect a device?").
type CatText = { label: string; hint: string; working: string; fixed: string; stuck: string };

export const en = {
  /** For dates and numbers (Intl). */
  locale: "en-GB",
  categories: {
    internet: { label: "Internet / Wi-Fi", hint: "No internet, Wi-Fi keeps dropping", working: "Fixing your internet", fixed: "The internet is working again", stuck: "Still can't get online?" },
    slow: { label: "Slow computer", hint: "Everything takes ages", working: "Speeding up your computer", fixed: "Your computer is quicker again", stuck: "Still slow?" },
    audio: { label: "Sound or microphone", hint: "People can't hear me in calls", working: "Fixing sound and microphone", fixed: "Sound is working again", stuck: "Still no sound?" },
    printer: { label: "Printer", hint: "Nothing comes out", working: "Fixing your printer", fixed: "The printer is working again", stuck: "Still not printing?" },
    pointer: { label: "Trackpad or mouse", hint: "The pointer won't move", working: "Fixing your trackpad or mouse", fixed: "The trackpad is working again", stuck: "Pointer still not moving?" },
    bluetooth: { label: "Bluetooth", hint: "Headphones or speaker won't connect", working: "Fixing Bluetooth", fixed: "Bluetooth is working again", stuck: "Still can't connect a device?" },
    freeform: { label: "Your problem", hint: "", working: "Looking into your problem", fixed: "Fixed", stuck: "Still not working?" },
    // An answer about what an app is (Ask Autoheal): no checks ran.
    info: { label: "About an app", hint: "", working: "Looking it up", fixed: "Done", stuck: "Still not sure?" },
    // Android rows.
    hogs: { label: "Battery and data", hint: "The battery runs out fast or the data is used up", working: "Looking at your apps", fixed: "Done", stuck: "Battery still runs out fast?" },
    storage: { label: "Storage", hint: "The phone is full", working: "Checking your storage", fixed: "There is space again", stuck: "Still full?" },
    computer: { label: "Deeper check on a Mac", hint: "Battery wear and crashes", working: "Looking it up", fixed: "Done", stuck: "Still not sure?" },
    // Not main rows: shown when a background check flags them, or reached through Ask Autoheal.
    battery: { label: "Battery", hint: "Battery or charging", working: "Checking your battery", fixed: "The battery is working again", stuck: "Battery still runs out fast?" },
    camera: { label: "Camera", hint: "", working: "Fixing your camera", fixed: "The camera is working again", stuck: "Camera still not working?" },
    display: { label: "Screen", hint: "", working: "Fixing your screen", fixed: "The screen is fine again", stuck: "Screen still not right?" },
    keyboard: { label: "Keyboard", hint: "", working: "Fixing your keyboard", fixed: "The keyboard is working again", stuck: "Keys still not working?" },
    // Ask Autoheal's "Is my computer up to date?" (issue #51; History lists it).
    uptodate: { label: "Up to date?", hint: "", working: "Checking what is up to date", fixed: "Done", stuck: "Still not sure?" },
    driver: { label: "Device drivers", hint: "", working: "Fixing a device", fixed: "The device is working again", stuck: "Device still not working?" },
    // Windows: a file copied back by Recover a deleted file (History lists it).
    recover: { label: "Recover a deleted file or folder", hint: "", working: "Searching", fixed: "The file is back", stuck: "Still missing?" },
    // The first scan on a new machine (History lists it).
    first_scan: { label: "First check", hint: "", working: "Checking your computer", fixed: "Fixed", stuck: "Still not working?" },
  } satisfies Record<string, CatText>,
  /** Any other category: generic texts (the label is the category's name). */
  otherCategory: { hint: "", working: "Fixing the problem", fixed: "The problem is fixed", stuck: "Still not working?" },

  // Android: texts above that name the computer, as they read on a phone (strings.svelte.ts lays them over the rest).
  android: {
    undone: "All changes were undone. The phone is back the way it was.",
    undoFailed: "Some changes couldn't be undone. Tap Undo again.",
    chatNotSolved: "Didn't help?",
    describePlaceholder: "Or describe it…",
    notYourFaultTitle: "It's not your phone",
    healthyHint: "If something still feels wrong, restart the phone and try again.",
    providerHint: "Still not working? Visit your internet provider's website or app to see if there's an outage in your area.",
    errorHint: "Restart the phone, then open Autoheal again.",
    chatOffline: "Needs the internet, and this phone is offline",
    chatCantOffline: "Ask Autoheal needs the internet, and this phone is offline. Meanwhile, pick your problem from the list.",
  },

  // The phones: the tour's steps (no tray, nothing in the background, no undo), Ask Autoheal's consent and the iPhone's
  // sign-in by emailed code inside the app.
  mobile: {
    // The phone to computer link (LinkCheck.svelte).
    link: {
      button: "Check with your computer",
      buttonIos: "Check with your Mac",
      title: "Check with your computer",
      titleIos: "Check with your Mac",
      opening: "Opening Autoheal on your Mac or PC…",
      openingIos: "Opening Autoheal on your Mac…",
      opened: "Autoheal is open. Plug in your phone.",
      openedIos: "Autoheal is open. Plug in your iPhone.",
      openedIpad: "Autoheal is open. Plug in your iPad.",
      seen: "Phone connected",
      seenIos: "iPhone connected",
      seenIpad: "iPad connected",
      checking: "Checking…",
      failed: "The check didn't finish.",
      cable: "Cable connected",
      fallback: "Open Autoheal on your Mac or PC.",
      fallbackIos: "Open Autoheal on your Mac.",
      get: "Get Autoheal",
      steps: "Steps",
    },
    nudgeIos: "Battery health and restart logs: plug it into your Mac.",
    nudgeAndroid: "Battery health and app crashes: plug it into your Mac or PC.",
    nudgeHow: "How",
    tourSteps: [
      { icon: "check", title: "Autoheal checks your phone", body: "Pick what's wrong. It checks the phone and the network and tells you what helps." },
      { icon: "speed", title: "How fast is your internet?", body: "Tap Wi-Fi speed under the list. It measures only when you tap, uses about 20 MB of data and says how fast it is." },
      { icon: "chat", title: "Describe it in your own words", body: "Under Ask Autoheal, write it the way you'd tell a friend. This part needs the internet." },
    ] as { icon: string; title: string; body: string }[],
    // App Store guideline 5.1.2: who gets what, asked once before the first question.
    consentTitle: "Before your first question",
    consent: "Your question, any photos and network results go to Autoheal, OpenRouter and the AI maker (Z.ai or Anthropic). Leave out passwords and personal details.",
    consentYes: "Agree",
    privacy: "Privacy policy",
    // The iPhone's sign-in (in the app's own browser sheet), then the emailed code below "or". The Apple button's title is
    // Apple's own wording in each language (Human Interface Guidelines, Sign in with Apple): keep it exact.
    apple: "Sign in with Apple",
    google: "Sign in with Google",
    github: "Sign in with GitHub",
    or: "or",
    email: "Email address",
    sendCode: "Send me a code",
    codeSent: (email: string): string => `Enter the 6-digit code we sent to ${email}.`,
    code: "Code",
    verify: "Sign in",
    otherEmail: "Use another email",
    errors: {
      invalid_email: "Enter a valid email address.",
      bad_code: "That code is not right.",
      code_expired: "That code has expired. Ask for a new one.",
      too_many: "Too many tries. Ask for a new code.",
      limit: "Too many codes. Try again tomorrow.",
      try_later: "Too many tries. Try again tomorrow.",
      invite_required: "New accounts need an invite during the beta. Sign up at autoheal.app first.",
    } as Record<string, string>,
  },
  // Android: the two switches Autoheal needs from the user (Settings and the home screen's one-time offer).
  phone: {
    offer: "Let Autoheal switch settings for you?",
    setUp: "Set up",
    later: "Not now",
    title: "On this phone",
    helper: "Do it for me",
    usage: "Usage access",
    on: "On",
    off: "Off",
    // Prominent disclosure (Play's AccessibilityService policy): what the helper does, before the user turns it on.
    disclosure: "Autoheal uses accessibility only after you tap Yes, only in Settings. It never reads what you type.",
    restricted: "Switch grey? App info, ⋮, Allow restricted settings.",
    openAppInfo: "App info",
    helperStep: "Then turn on Autoheal under Downloaded apps.",
    agree: "Agree",
    usageLead: "Autoheal needs usage access to rank apps.",
    usageStep: "Turn on Autoheal there.",
    openUsage: "Open",
  },

  appName: "Autoheal",
  // phoneFix, phoneChat: the phones' bottom bar, one short word under the icon (issue #47).
  nav: { fix: "Fix a problem", chat: "Ask Autoheal", phoneFix: "Fix", phoneChat: "Ask", past: "History", settings: "Settings", label: "Sections" },
  // The health card and the tray show only what is true right now: a flag the service raised, or a run in progress.
  health: { ok: "Everything looks OK", fixing: "Fixing…" },
  // `maybe`: every flag may be the user's choice (WiFi or Bluetooth switched off), so it is only a possible problem.
  healthFlagged: (n: number, maybe = false): string =>
    p(n, maybe ? { one: "Autoheal noticed a possible problem", other: "Autoheal noticed # possible problems" } : { one: "Autoheal noticed a problem", other: "Autoheal noticed # problems" }),
  healthFlaggedHint: (n: number, maybe = false) =>
    p(n, maybe ? { one: "Show the possible problem", other: "Show the possible problems" } : { one: "Show the problem", other: "Show the problems" }),
  // Eyebrow over the temporary rows (problems in categories without a main row), kept apart from the main list.
  noticedLabel: "Autoheal noticed",
  // Problems beyond the first few temporary rows fold into one row that shows them all.
  moreProblems: (n: number) => p(n, { one: "1 more problem", other: "# more problems" }),
  // The flagged row's only subtitle: real status from the service, not a hint. The yellow already says "a problem";
  // a state the user may have chosen (`maybe`) says it is only a possible one.
  flagReason: (summary: string, maybe = false) => (maybe ? "Possible problem: " : "") + summary.trim().replace(/\.$/, ""),
  checkedAgo: (min: number) => (min < 1 ? "Checked just now" : p(min, { one: "Checked 1 min ago", other: "Checked # min ago" })),
  homeTitle: "What do you need help with?",
  recently: "Recently",
  describeLabel: "Describe the problem in your own words",
  describePlaceholder: "Or describe the problem in your own words…",
  describeSubmit: "Get help",
  busy: "Autoheal is already working on something. It will be free in a moment.",
  back: "Back to start",
  // History opened from a result's Details: back to that result (or wherever Details was).
  goBack: "Back",
  // The window header's Back / Forward pair (issue #56).
  goForward: "Forward",
  // History, an Ask Autoheal entry: the conversation still open goes on; an older one starts a new chat from it.
  chatContinue: "Continue chat",
  chatAbout: "New chat about this",
  done: "Done",

  workingLead: "You don't need to do anything. This usually takes a minute or two.",
  workingLeadFreeform: "You don't need to do anything. This can take a few minutes. You can close this window; Autoheal will let you know when it's done.",
  workingLong: "This one is taking a little longer. Autoheal is still working, and everything is fine.",
  stop: "Stop",
  stopped: "Autoheal stopped. Anything it changed during that check is put back.",
  workingDoneList: "Already checked",

  saveReport: "Save report",
  savedTo: (file: string) => `Saved to Downloads: ${file}`,
  // `os`: strings.svelte's osName. Each OS's own file manager.
  showIn: (os: string): string => (os === "macOS" ? "Show in Finder" : os === "Windows" ? "Show in Explorer" : "Show in Files"),
  showInFolder: "Show in folder",
  saveFailed: "The report couldn't be saved. Try again in a moment.",

  fixedTitle: "Fixed!",
  whatIDid: "What Autoheal changed",
  healthyTitle: "Everything looks fine",
  healthyHint: "If something still feels wrong, restart the computer and try again.",

  notYourFaultTitle: "It's not your computer",
  notYourFaultSteps: "Please try this",
  providerHint: "Still not working? On your phone (using mobile data), visit your internet provider's website or app to see if there's an outage in your area.",
  // An internet result while Autoheal's assistant can't be reached (issue #34): Ask Autoheal on a phone hotspot starts from it.
  hotspotHint: "Need more help? Connect to your phone's hotspot and tell Autoheal: it keeps this result.",
  checkAgain: "Check again",

  needsUserTitle: "Autoheal needs one thing from you",
  // A run that ends with steps only the user can do (no question): the heading says what to do.
  userStepsTitle: (n: number): string => (n === 1 ? "Try this" : "Try these steps"),
  // Under those steps when the OS forbids apps from doing them (`os_limit`); `os` is its name (macOS, Windows, Linux).
  osLimit: (os: string) => `${os} doesn't let apps change this for you. It's a security protection, so this part is up to you.`,
  yes: "Yes, go ahead",
  no: "No, leave it",
  declinedTitle: "OK, Autoheal left it as it is",
  declinedLead: "Nothing was deleted or closed.",
  showPassword: "Show what I typed",
  continue: "Continue",
  cancel: "Cancel",

  rebootTitle: "Almost done: restart needed",
  rebootHint: "Save anything you're working on first. You can also restart later yourself.",
  restartNow: "Restart now",
  later: "Later",
  restartFailed: "The computer couldn't be restarted automatically. Please restart it from the Start menu.",

  failedTitle: "Autoheal couldn't fix this",
  undo: "Undo changes",
  undoing: "Undoing changes…",
  undone: "All changes were undone. Your computer is back the way it was.",
  undoneTitle: "Changes undone",
  undoFailed: "Some changes couldn't be undone. Save a report and show it to someone who can help.",
  // A quiet link on the one change in "What Autoheal changed"; several changes are undone together.
  undoChange: "Undo",
  undoAll: "Undo all changes",
  // On a printer result when other real printers are set up: asks which one to use (the choice), never by itself.
  otherPrinter: "Use a different printer",
  // The Wi-Fi speed check: a row under the main list, and its card on the internet result. `v`: a formatted number,
  // `band`: "2.4", "5" or "6" with the language's decimal sign.
  speed: {
    title: "Wi-Fi speed",
    down: "Download",
    latency: "Latency",
    signal: "Signal",
    band: "Band",
    crowd: "Networks on this channel",
    failed: "The speed could not be measured",
    mbps: (v: string) => `${v} Mbps`,
    ms: (v: string) => `${v} ms`,
    ghz: (band: string, ch: number) => `${band} GHz · channel ${ch}`,
    before: (v: string) => `before ${v}`,
  },

  errorTitle: "Autoheal's helper isn't answering",
  errorHint: "Restart the computer, then open Autoheal again.",
  tryAgain: "Try again",

  chatTitle: "Ask Autoheal",
  chatNeedsNet: "Uses the internet",
  chatOffline: "Needs the internet, and this computer is offline",
  chatNotSetUp: "Not set up on this computer yet",
  chatEmpty: "Tell Autoheal what's wrong, in your own words. For example: “My email won't open since this morning.”",
  // In the conversation when the assistant can't run, with a button back to the problem list.
  chatCantNotSetUp: "Ask Autoheal isn't set up on this computer yet. Meanwhile, pick your problem from the list.",
  chatCantOffline: "Ask Autoheal needs the internet, and this computer is offline. Meanwhile, pick your problem from the list.",
  chatToList: "Show the list",
  chatStart: "Let me look into that.",
  chatNotSolved: "Not solved? Tell Autoheal what happened…",
  chatYou: "You:",
  rowOk: "OK:",
  rowProblem: "Problem:",
  chatPlaceholder: "Reply to Autoheal…",
  chatAnswerPlaceholder: "Type your answer…",
  chatSend: "Send",
  chatNew: "New chat",
  // "Report a problem" (chat heading, History): the comment box, the disclosure holding the exact JSON sent, results.
  report: {
    action: "Report a problem",
    comment: "What went wrong?",
    sent: "What is sent",
    send: "Send",
    done: "Sent. Thank you.",
    rateLimited: "Too many reports today. Try again tomorrow.",
    failed: "Could not send. Check the internet and try again.",
  },
  // A message typed while Autoheal is busy waits its turn: the bubble's label, and its remove button (screen readers).
  chatQueued: "Queued",
  chatUnqueue: "Don't send",
  // Photos in the chat box (issue #46): the attach button and chip, a thumbnail's remove button (screen readers), the
  // one line shown while photos wait to be sent, the words sent with photos alone, and the errors.
  photo: {
    add: "Add photo",
    remove: "Remove photo",
    note: "Photos go to the AI to read them, like your messages. Leave out passwords and documents.",
    only: "Here's a photo.",
    max: "Up to 3 photos",
    failed: "Couldn't read that photo. Try another one",
  },
  router: { loggedIn: "Logged in to the router.", typed: "I typed the new Wi-Fi password.", cancel: "Don't change the Wi-Fi password.", wrong: "The router did not accept that password. Check the sticker on the router and try again." },
  chatSecret: "(hidden)",
  chatWorks: "It works now",
  chatGlad: "Good. If it happens again, just tell me.",
  // The same after an order ("close Teams"): nothing was broken, so thanks instead of "it works".
  orderWorks: "Thanks",
  orderGlad: "You're welcome.",
  // Reply buttons (1 to 3 words, lib/replies.ts): "works" after a fix closes it; "still" and "can't find" send that
  // reply to the same conversation; "done" (after steps) checks again. `rawError`: an answer that is only a raw error.
  replyWorks: "Works now",
  replyStill: "Still broken",
  replyDone: "Done",
  replyCantFind: "Can't find it",
  rawError: "Autoheal could not finish the check.",
  // The microphone button in the chat box (screen readers) and the line above it: speech turned into text on this
  // computer. `voiceSetup`: the one-time speech model download. Errors are one line.
  voice: "Speak instead of typing",
  voiceStop: "Stop recording",
  voiceSetup: (pct: number) => `Setting up voice input ${pct}%`,
  voiceListening: "Listening",
  voiceBusy: "Writing it down…",
  voiceError: {
    no_mic: "No microphone found",
    mic_denied: "Autoheal can't hear the microphone. Allow it in your privacy settings",
    offline: "Connect to the internet once to set up voice input",
    download: "Couldn't set up voice input. Try again",
    nothing: "Didn't catch that. Try again",
    failed: "Voice input didn't work. Try again",
  },
  chatStill: "It's still not working",
  orderStill: "It didn't work",
  // On a result, the way on when the fix wasn't what the user needed: the assistant starts from that result. The
  // first time, `describeLabel` under it says what happens next.
  tellAutoheal: "Not what you needed? Tell Autoheal",
  // "Still not working" on a result: the assistant starts from what was already checked.
  chatLookFurther: "Let me look further, starting from what Autoheal already checked.",
  chatEarlier: "Earlier result",
  stillOffline:
    "To look further, Autoheal's assistant needs the internet, and it isn't available right now. Restarting the computer fixes many problems; you can also save a report and show it to someone who can help.",
  stillNotSetUp:
    "Autoheal's assistant isn't set up on this computer yet. Restarting the computer fixes many problems; you can also save a report and show it to someone who can help.",
  stepsTitle: "What I checked",
  moreOk: (n: number) => p(n, { one: "1 more check was fine", other: "# more checks were fine" }),

  settingsTitle: "Settings",
  settingsHelper: "Autoheal helper",
  helperState: { checking: "Checking…", pipe: "Running", mock: "Demo mode (not a real repair)", none: "Not running" },
  settingsInternet: "Internet",
  internetState: (on: boolean): string => (on ? "Connected" : "Offline"),
  settingsBrightness: "Brighten a very dark screen automatically",
  // Screen readers only (minimal copy): what the switch really does.
  settingsBrightnessHint: "When the screen is almost black, Autoheal turns the brightness up by itself and tells you.",
  // Off by default: many keep Bluetooth off on purpose (asked once in the tour).
  settingsBluetooth: "Warn when Bluetooth is off",
  settingsBluetoothHint: "A yellow dot on the Bluetooth row shows when Bluetooth is switched off.",
  // Beta: on by default; off stops sharing and deletes what was shared.
  settingsShare: "Share Ask Autoheal conversations to help fix bugs",
  settingsLanguage: "Language",
  settingsLook: "Appearance",
  looks: { system: "System", light: "Light", dark: "Dark" },
  settingsVersion: "Version",
  settingsTour: "Introduction",
  showTour: "Show the tour again",
  settingsLicense: "License",
  sourceCode: "Source code",
  settingsLicenses: "Open-source licenses",
  licensesToggle: (open: boolean): string => (open ? "Hide" : "Show"),

  // First-run tour: one idea per step, plain words.
  tour: {
    label: "Welcome to Autoheal",
    // First step: the language every other step is in, picked from the system's until the user chooses.
    language: { title: "Which language should Autoheal use?" },
    steps: [
      { icon: "check", title: "Autoheal fixes your computer for you", body: "Tell it what's wrong. It checks everything and fixes what it can by itself. Don't like a change? You can undo it." },
      { icon: "wrench", title: "Pick what's wrong", body: (n: number) => `Click a problem in the list. The keyboard works too: ${n === 1 ? "key 1 picks it" : `keys 1 to ${n} pick a row`}, Tab moves and Enter chooses.` },
      { icon: "speed", title: "How fast is your Wi-Fi?", body: "Click Wi-Fi speed under the list. It measures only when you click, uses about 20 MB of data and says if something would make it faster." },
      { icon: "chat", title: "Describe it in your own words", body: "Under Ask Autoheal, write it the way you'd tell a friend. This part needs the internet." },
      { icon: "clock", title: "Autoheal keeps watch", body: "It keeps running in the background and fixes some problems on its own. History lists what it did, and every change can be undone there." },
    ] as { icon: string; title: string; body: string | ((n: number) => string) }[],
    // Asked once, default off: 0% brightness is readable on some screens and can be a choice.
    brightness: {
      title: "Brighten the screen automatically when it's very dark?",
      yes: "Yes",
      no: "No, leave it",
    },
    // Asked once, default off: Bluetooth switched off is often a choice.
    bluetooth: {
      title: "Warn you when Bluetooth is off?",
      yes: "Yes",
      no: "No",
    },
    // Beta notice, not a question: sharing is on, and the switch turns it off in one click.
    share: {
      title: "Help us fix bugs during the beta",
      body: "During the beta, your Ask Autoheal conversations are shared with us to find and fix bugs. Photos are never shared. You can turn this off anytime in Settings.",
      switch: "Share my conversations",
    },
    // Windows only: offer to keep the tray icon out of the ^ overflow.
    tray: {
      title: "Autoheal lives next to the clock. Show it there all the time?",
      yes: "Yes, show it",
      no: "No, thanks",
      working: "One moment…",
      done: "Done. Autoheal now stays next to the clock.",
      failed: "That didn't work here. You can do it yourself:",
      manual: "Click ^ next to the clock, then drag Autoheal's icon onto the taskbar.",
      picture: "The ^ button next to the clock opens hidden icons; Autoheal's icon is dragged from there onto the taskbar.",
      // macOS 26 names (Apple's Mac User Guide): System Settings > Menu Bar > "Allow in the Menu Bar".
      mac: {
        title: "Autoheal lives in the menu bar",
        where: "Click its dot at the top right to open this window.",
        missing: "No dot? In {ui:settings} System Settings, open {ui:menu_bar} Menu Bar and switch Autoheal on under “Allow in the Menu Bar”.",
        notch: "On a Mac with a notch, a crowded menu bar hides icons behind it. Quitting apps you aren't using makes room.",
        picture: "The menu bar at the top of the screen: the notch in the middle, Autoheal's dot on the right near the clock.",
      },
      // Linux: the tray depends on the desktop; without one, the window is the only way in.
      linux: {
        title: "Where to find Autoheal",
        gnome: "Autoheal's dot sits at the top right of the screen. Click it to open this window.",
        kde: "Autoheal's dot sits next to the clock. Can't see it? Click the {ui:tray_chevron} small arrow there.",
        other: "Autoheal's dot sits in the panel, near the clock. Click it to open this window.",
        none: "This desktop shows no tray icons, so this window is the way in. To open it again, search for Autoheal in the app menu.",
        gnomeNone: "GNOME shows tray icons only with the extension “AppIndicator and KStatusNotifierItem Support”.",
      },
    },
    step: (i: number, n: number) => `Step ${i} of ${n}`,
    skip: "Skip",
    back: "Back",
    next: "Next",
    finish: "Start using Autoheal",
  },

  // The Phone tile, and the view a phone opens when it asks this computer for a check (PhoneCheck.svelte).
  phoneCheck: {
    tile: "Phone",
    titleTile: "Check a phone",
    titleIos: "Your iPhone wants a check",
    title: "Your phone wants a check",
    plugIos: "Plug it in",
    plug: "Plug in your phone",
    usb: "USB debugging on",
    either: "iPhone: tap Trust. Android: USB debugging on.",
    steps: "Steps",
    stepIos: "Unlock the iPhone and tap Trust.",
    stepsAndroid: [
      "On the phone, open Settings, then About phone, and tap Build number 7 times.",
      "Go back to Settings, open Developer options and switch on USB debugging.",
      "Plug the phone into this computer, unlock it, tick \"Always allow from this computer\" and tap Allow.",
    ],
    macOnly: "iPhone needs a Mac",
    checked: "Phone checked",
    again: "Check again",
  },

  // Ask Autoheal's card of big files (issue #48): the ticked ones go to the Trash (Windows: the Recycle Bin), with Undo.
  trash: {
    move: "Move to Trash",
    moveBin: "Move to Bin",
    copy: "Copy first",
    keep: "Keep",
    copyTo: "Copy to",
    other: "Other folder",
    total: (size: string) => `Total ${size}`,
    picked: (files: string, size: string) => `${files} · ${size}`,
  },

  // Windows: Recover a deleted file. `{ui:NAME}` marks what to click (icons.ts uiIcons).
  recover: {
    title: "Recover a deleted file or folder",
    query: "File or folder name",
    where: "Where to look",
    folders: { anywhere: "Anywhere", desktop: "Desktop", documents: "Documents", downloads: "Downloads", pictures: "Pictures" },
    search: "Search",
    searching: "Searching…",
    found: (n: number) => p(n, { one: "1 match", other: "# matches" }),
    // `w`: when it was saved or deleted ("28 Nov, 14:00").
    source: {
      restore_point: (w: string) => `Restore point · ${w}`,
      recycle_bin: (w: string) => `Recycle Bin · deleted ${w}`,
      file_history: (w: string) => `File History · ${w}`,
      dropbox_cache: (w: string) => `Dropbox · ${w}`,
      trash: (w: string) => `Trash · deleted ${w}`,
      time_machine: (w: string) => `Time Machine · ${w}`,
      snapshot: (w: string) => `Snapshot · ${w}`,
    },
    restore: "Restore",
    restoring: "Restoring…",
    restoreLabel: (name: string) => `Restore ${name}`,
    // `folder`: the folder on the Desktop the copy went into.
    copied: (folder: string) => `Copied to Desktop › ${folder}`,
    files: (n: number) => p(n, { one: "1 file", other: "# files" }),
    folder: "Folder",
    preview: "Preview",
    // A folder find's preview: its first items.
    held: (name: string) => `What ${name} held`,
    more: (n: number) => p(n, { one: "1 more", other: "# more" }),
    emptyFolder: "Empty folder",
    // Ask Autoheal shows a few finds; this opens the recovery screen with all of them.
    showAll: (n: number) => `Show all ${n}`,
    stoppedCopy: "Stopped. The partial copy was removed.",
    // Earlier copies of the chosen place, each with what it had that is gone now.
    earlier: "Earlier copies",
    fhPoint: "File History",
    showMissing: "Show what's missing here",
    comparing: "Comparing…",
    missing: (n: number) => p(n, { one: "1 item is missing here", other: "# items are missing here" }),
    missingNone: "Nothing is missing here compared to that copy.",
    undo: "Undo",
    undoing: "Undoing…",
    truncated: "Not everything could be searched.",
    none: "No copy of this file or folder was found",
    noneHdd: "No copy was found, but it may still be on the disk",
    ssd: "This computer has an SSD. Once a file is gone from the Recycle Bin, an SSD clears its space within minutes, so getting it back is very unlikely.",
    hddSteps: (drive: string) => [
      "Use the computer as little as possible: new files can overwrite the deleted one.",
      "Open {ui:store} Microsoft Store and get Microsoft's free app “Windows File Recovery”.",
      `Plug in a USB stick or another drive. Recover to that drive, never to ${drive}.`,
      "Right-click {ui:start} Start, choose “Terminal (Admin)” and type this (E: is the USB drive):",
    ],
    copy: "Copy",
    copiedCmd: "Copied",
    fhUnreachable: "Connect the drive File History uses, then search again.",
    fhNext: "For next time: turn on File History",
    fhOpen: "Turn on File History",
    fhAsk: "Open File History settings? You'll need a USB drive or a second drive.",
    fhFailed: "File History settings couldn't be opened.",
    onedrive: (business: boolean) => `Your Desktop and Documents are kept in OneDrive. Deleted OneDrive files stay in its online recycle bin for ${business ? "93" : "30"} days.`,
    // `business`: a work or school account, which has a second-stage recycle bin.
    onedriveSteps: (business: boolean) => [
      "Click “Open OneDrive” and sign in if asked.",
      "Click {ui:recycle_bin} Recycle bin in the left pane.",
      "Select the file and click {ui:restore} Restore.",
      ...(business ? ["Not there? Click “Second-stage recycle bin” at the bottom of that page, or ask your IT department."] : []),
    ],
    onedriveOpen: "Open OneDrive",
    winfrMore: "Nothing found? Run this instead:",
    winfrWhere: "What it finds goes into a folder named “Recovery_” and the date, on E:.",
    units: ["KB", "MB", "GB"],
    google: "Google Drive keeps deleted files in its Trash for 30 days.",
    googleOpen: "Open Google Drive Trash",
    dropbox: "Dropbox keeps deleted files for at least 30 days.",
    dropboxOpen: "Open Dropbox deleted files",
    // macOS and Linux, when nothing was found.
    macNone: "Once a file is gone from the Trash, the Mac's SSD clears its space within minutes, so getting it back is very unlikely.",
    linuxNone: "Once a file is gone from the Trash, Autoheal can't get it back.",
    icloud: "iCloud Drive keeps deleted files in Recently Deleted on iCloud.com for 30 days.",
    icloudOpen: "Open iCloud Drive",
    tmUnreachable: "Connect your Time Machine disk, then search again.",
    tmNext: "For next time: turn on Time Machine",
    tmOpen: "Turn on Time Machine",
    tmAsk: "Open Time Machine settings? You'll need an external drive.",
    tmFailed: "Time Machine settings couldn't be opened.",
    // macOS: the service needs Full Disk Access to see the Trash, Time Machine, Desktop and Documents.
    fdaTitle: "Allow Full Disk Access",
    fdaWhy: "So Autoheal can search the Trash, Time Machine and your folders.",
    // Guide.svelte with fdascene.ts; `fdaOldSteps`: System Preferences (10.15 to 12).
    fdaSteps: [
      "Click “Open Full Disk Access”.",
      "Drag “autoheal” from Finder into the list.",
      "Confirm with your password or Touch ID if asked.",
      "Check that its {ui:switch} switch is on.",
    ],
    fdaOldSteps: [
      "Click “Open Full Disk Access”.",
      "Click the {ui:lock} lock and enter your password.",
      "Drag “autoheal” from Finder into the list.",
      "Check that its {ui:checkbox} box is ticked.",
    ],
    fdaOpen: "Open Full Disk Access",
    // The chat offered to look for a deleted file and the user said no.
    chatNo: "OK. “Recover a deleted file or folder” is under “Fix a problem” whenever you need it.",
  },

  historyTitle: "History",
  historyEmpty: "Nothing here yet. Each time Autoheal checks or fixes something, it shows up here.",
  historyChecked: "What was checked",
  historyChanged: "What was changed",
  historySteps: "Steps suggested",
  // A quiet link on a result to its History entry, and the label of the long explanation there and in the report.
  details: "Details",

  outcome: {
    fixed: "Fixed",
    healthy: "All fine",
    not_your_fault: "Not your computer",
    needs_user: "Waiting for you",
    needs_reboot: "Needs restart",
    failed: "Not fixed",
    stopped: "Stopped",
    undone: "Undone",
  },

  bgFixedBanner: (summary: string) => `While you were away, Autoheal fixed something: ${summary}`,
  // The first scan's one line on the home screen (`n`: what it found, listed in the rows below it), and its question:
  // what a yes does (`fix` of them, one fix run after another; the others may be the user's choice and are only shown).
  firstScan: (n: number): string =>
    n ? p(n, { one: "Autoheal checked your computer and found 1 thing.", other: "Autoheal checked your computer and found # things." }) : "Autoheal checked your computer. Everything looks fine.",
  fixThem: (fix: number, n: number): string =>
    fix === n ? (fix === 1 ? "Let Autoheal fix it?" : "Let Autoheal fix them one by one?") : p(fix, { one: "Let Autoheal fix 1 of them? The rest may be your own choice.", other: "Let Autoheal fix # of them? The rest may be your own choice." }),
  dismiss: "Dismiss",
  updateAvailable: "Update available",
  updateRequired: "Update required",
  updateNow: "Update now",
  updating: "Updating…",
  updateFailed: "The update didn't work.",
  download: "Download",
  // Ask Autoheal needs an account; signing in happens in the system browser (Apple, GitHub, Google or an email code).
  account: {
    label: "Account",
    title: "Sign in to use Ask Autoheal",
    signIn: "Sign in",
    waiting: "Finish signing in in your browser.",
    openAgain: "Open the page again",
    expired: "The sign-in link expired.",
    unreachable: "Can't reach Autoheal right now.",
    // Signed in, but the invite code this account was made with was switched off.
    codeDisabled: "This account's invite code no longer works.",
    other: "Sign in with another account",
    plan: "Plan",
    plans: { free: "Free" } as Record<string, string>,
    upgrade: "Upgrade",
    // `resets`: the next reset, already a short date ("6 Jan").
    usage: (used: number, limit: number, resets: string): string => `${used} of ${p(limit, { one: "1 question", other: "# questions" })} this month, resets ${resets}`,
    // Shown when this computer has used more than the account: its count limits every account on it.
    computer: "This computer (all accounts)",
    signOut: "Sign out",
    delete: "Delete account",
    deleteButton: "Delete",
    // Irreversible: the service deletes the account, its sessions and its email address.
    deleteWarn: "This deletes your account and your email address and signs you out everywhere. It can't be undone.",
    deleteYes: "Delete for good",
    deleteFailed: "The account couldn't be deleted. Try again later.",
  },
  // A check's result whose steps Ask Autoheal does itself here (`assist`): one line and its button; the button's
  // words are also the user's first message in the chat.
  assistNote: "Autoheal can do this for you.",
  assistDo: "Let Autoheal do it",
  // A flagged row's buttons: Fix, and keeping it (for good when it may be the user's choice, else for now).
  flagFix: "Fix",
  flagKeep: (forGood: boolean): string => (forGood ? "I did this on purpose" : "Not now"),
  hidden: (forGood: boolean): string => (forGood ? "Dismissed. It won't show again." : "Hidden for now."),
  undoHide: "Undo",
  showAgain: "Show again",
  // Issue #53: the first scan asks once about states that may be on purpose; Settings lists the answers.
  onPurpose: "On purpose?",
  keep: "Keep",
  keepAll: "Keep all",
  policyLabel: "Locked",
  policyNote: "Your organisation set this. Ask your IT department.",
  settingsChoices: "Your choices",
  choiceTag: { keep: "Kept", fixed: "Fixed" },
  askAgain: "Ask again",
  notifyFixedTitle: "Autoheal fixed a problem",
  notifyProblemTitle: "Autoheal found a problem",
  notifyUpdateTitle: "Autoheal needs an update",
  notifyUpdateBody: "Open Autoheal to update it.",
  watchStop: "Stop watching",
  watchDoneTitle: "Autoheal finished watching the connection",

  /** macOS, installed from the DMG: the app sets up its helper itself (HelperSetup.svelte); `prompt*` show in macOS's
   *  password dialog. */
  // The Accessibility permission guide (A11yGuide.svelte), shown before Autoheal operates System Settings. `steps`:
  // System Settings (macOS 13+); `oldSteps`: System Preferences (10.15 to 12). `mac`: macOS's own labels in this
  // language, as Apple's support pages have them, for the drawing (`securityPrivacy`: 10.15 and 11; `securityPrivacy12`:
  // 12, renamed in German).
  a11y: {
    title: "One permission first",
    why: "So Autoheal can change settings for you. You can turn it off anytime.",
    steps: [
      "Click “Open Settings”.",
      "Find Autoheal in the list. If it's missing, click {ui:add} + and add Autoheal from the Applications folder.",
      "Turn its {ui:switch} switch on.",
      "Confirm with your password or Touch ID if asked.",
      "Come back here: Autoheal notices by itself.",
    ],
    oldSteps: [
      "Click “Open Settings”.",
      "Click the {ui:lock} lock at the bottom left and enter your password.",
      "Find Autoheal in the list. If it's missing, click {ui:add} + and add Autoheal from the Applications folder.",
      "Tick the {ui:checkbox} box next to Autoheal.",
      "Come back here: Autoheal notices by itself.",
    ],
    open: "Open Settings",
    didIt: "I did it",
    notNow: "Not now",
    checking: "Checking…",
    restartWhy: "Some macOS versions only apply this after Autoheal restarts.",
    readd: "Still off? Select Autoheal in the list, remove it with −, then add it again with +.",
    restart: "Restart Autoheal",
    outside: (path: string) => `This Autoheal runs from ${path}, not from Applications.`,
    eject: (names: string) => `Eject the Autoheal disk images first: ${names}.`,
    copies: (paths: string) => `Pick Autoheal in Applications, not ${paths}.`,
    mac: { settings: "System Settings", privacySecurity: "Privacy & Security", accessibility: "Accessibility", fullDiskAccess: "Full Disk Access", prefs: "System Preferences", securityPrivacy: "Security & Privacy", securityPrivacy12: "Security & Privacy",privacyTab: "Privacy" },
  },

  setup: {
    title: "Set up Autoheal",
    missing: "Autoheal needs to set up its helper. macOS will ask for your password.",
    outdated: "Autoheal needs to update its helper. macOS will ask for your password.",
    prompt: "Autoheal needs to set up its helper.",
    ok: "OK",
    later: "Not now",
    working: "Setting up…",
    failed: (e: string) => `The helper couldn't be set up: ${e}`,
    uninstallMenu: "Uninstall Autoheal…",
    uninstallTitle: "Uninstall Autoheal?",
    uninstallBody: "This removes Autoheal and its helper from this Mac. Your repair history is kept. macOS will ask for your password.",
    uninstall: "Uninstall",
    uninstallPrompt: "Autoheal wants to remove itself and its helper.",
    uninstallFailed: (e: string) => `Autoheal couldn't be removed: ${e}`,
  },

  tray: {
    open: "Open Autoheal",
    update: "Update Autoheal",
    fix: "Fix internet",
    quit: "Quit",
  },
  trayTip: (state: "ok" | "fixing" | "problem", n: number, maybe = false): string =>
    state === "fixing" ? "Autoheal is fixing something"
    : state === "problem" ? en.healthFlagged(n, maybe)
    : "Autoheal: everything looks OK",

  actionStatus: { applied: "", failed: " (didn't work)", rolled_back: " (undone)", skipped: " (skipped)", pending: "" },

  today: "Today",
  yesterday: "Yesterday",
  seeAll: "See all",
  reportHeader: "Autoheal report",
  reportProblem: "Problem area",
  reportComputer: "Computer",
  reportSystem: "System",
  reportWrong: "What was wrong",
  reportDid: "What Autoheal did",
  reportChecked: "Also checked",
};

export type Strings = typeof en;
