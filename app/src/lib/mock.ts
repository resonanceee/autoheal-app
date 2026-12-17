// Fake engine for demos and UI work. Pick a scenario with ?scenario=<name> (and ?offline, ?stepMs=),
// VITE_AUTOHEAL_SCENARIO / VITE_AUTOHEAL_OFFLINE=1, or the dev panel at the bottom of the window.
// Every scenario has content for every category; confirm_* scenarios are Slow-computer questions.
import type { Account, Action, Choice, Finding, Flag, Found, Known, NeedsUser, PhoneResult, Prefs, Progress, RecoverFolder, RecoverPoint, RecoverPoints, RecoverSearch, Result, RunParams, ServiceEvent, ServiceStatus, Status } from "./api";
import { lang } from "./strings.svelte";
import { demoRecover } from "./demo-content";
import { declined, heldItems, pickOne, pickStory, TAXES_ID, type ChatStory, type DemoLang } from "./demo-chat";

// A healthy result as the service sends it (rules/macos/bluetooth.toml `healthy` + `healthy_tips`, translated by the
// service: English and German here), whatever the category.
const healthy = {
  en: {
    summary: "Bluetooth is on and working",
    tips: [
      "Switch the headphones, earbuds or speaker off and on again, and make sure they are charged.",
      "Click the {ui:control_center} Control Center icon in the menu bar, click {ui:bluetooth} Bluetooth and choose your headphones or speaker.",
      "If your headphones or speaker connect but there is no sound, open {ui:settings} System Settings, then {ui:sound} Sound, and choose them under Output.",
    ],
  },
  de: {
    summary: "Bluetooth ist eingeschaltet und funktioniert",
    tips: [
      "Schalten Sie Kopfhörer, Ohrhörer oder Lautsprecher aus und wieder ein, und achten Sie darauf, dass sie geladen sind.",
      "Klicken Sie in der Menüleiste auf das {ui:control_center} Kontrollzentrum, dann auf {ui:bluetooth} „Bluetooth“, und wählen Sie Ihre Kopfhörer oder Ihren Lautsprecher aus.",
      "Wenn Ihre Kopfhörer oder Ihr Lautsprecher verbunden sind, aber kein Ton kommt, öffnen Sie {ui:settings} Systemeinstellungen, dann {ui:sound} „Ton“, und wählen Sie sie unter „Ausgabe“.",
    ],
  },
};

// Issue #53: a click on Pointer with the speed at the fastest setting (a tip, never a problem).
const pointerTip = {
  en: {
    summary: "The trackpad or mouse is working",
    tips: [
      "Your pointer speed is set to the fastest or slowest setting. If the pointer feels hard to control, change it.",
      "Open {ui:settings} System Settings, click Trackpad (or Mouse), and move the \"Tracking speed\" slider towards the middle.",
    ],
  },
  de: {
    summary: "Trackpad oder Maus funktioniert",
    tips: [
      "Die Zeigergeschwindigkeit ist auf die schnellste oder langsamste Stufe gestellt. Wenn sich der Zeiger schwer steuern lässt, ändern Sie sie.",
      "Öffnen Sie die {ui:settings} Systemeinstellungen, klicken Sie auf „Trackpad“ (oder „Maus“) und schieben Sie den Regler „Zeigerbewegung“ zur Mitte.",
    ],
  },
};

export const scenarios = [
  "fixed", "healthy", "not_your_fault", "needs_user", "confirm_empty_recycle_bin", "confirm_close_app",
  "needs_reboot", "failed", "agent_long", "agent_offline", "service_down",
  // Internet: WiFi switched back on, but the internet still doesn't answer after the wait (never "not your computer").
  "still_down",
  // Ask Autoheal: the assistant couldn't solve it (battery); home stays OK, chat and history show it neutrally.
  "agent_failed",
  // The assistant found nothing wrong (any button, or Ask Autoheal): a few sentences and its steps as tips.
  "agent_healthy",
  // The service flagged problems in the background: a main row turns yellow in place, any other category gets a
  // temporary row on top (spawned_*); fixing one clears its category's flags.
  "flagged_internet", "flagged_slow", "flagged_audio", "flagged_printer", "flagged_pointer", "flagged_bluetooth",
  "flagged_two", "spawned_camera", "spawned_three", "spawned_more",
  // spawned_three, then the service clears one problem every few seconds.
  "flagged_clearing",
  // Ask Autoheal: "Nobody can see me on the google meet call", then a follow-up ("I already pressed block") that
  // continues the same conversation instead of starting over.
  "chat_followup",
  // macOS pointer.bt_disconnected: a run that ends with steps only the user can do (no question), any category.
  "bt_disconnected",
  // Printer (Windows rules, English and Italian). printer_choose: two real printers and the default works: healthy,
  // with "Use a different printer", which asks "Which printer do you want to use?". printer_off: the default is
  // switched off, so the other one is offered straight away. Answered: that printer is made the default (fixed).
  "printer_choose", "printer_off",
  // macOS Bluetooth switched off, in the ui group: the result's steps with "Let Autoheal do it" (`assist`), which opens
  // Ask Autoheal on "Bluetooth is switched off. Switch it on?"; Yes switches it on. With `?assistant=sign_in_required`
  // the sign-in popup comes first.
  "bt_off",
  // Ask Autoheal, an Android phone over USB (issue #49): an adb server holds it (phone_busy: only "Check again"), it
  // can't be read (phone_unreadable: one step, "Done"), or the answer is only a raw error (raw_error: plain words, the
  // raw text under Details).
  "phone_busy", "phone_unreadable", "raw_error",
  // The phones' Ask Autoheal answer (crates/android chat.rs): one line and four steps, no checks (issue #47 layout).
  "chat_phone",
  // Ask Autoheal on a nearly full disk (issue #48): the card of big files; a pick goes to the Trash (Recycle Bin on
  // `?os=windows`) with Undo, "Copy first" copies them, then asks for the move. English and German texts.
  "space_full",
  // Issue #53, a Mac with the pointer speed at the maximum and Chrome blocking the camera for Teams, both on purpose:
  // nothing is flagged; a click on Pointer ends fine with a neutral tip (rules/macos/pointer.toml pointer.speed_extreme).
  "deliberate",
] as const;
export type Scenario = (typeof scenarios)[number];

const q = typeof location !== "undefined" ? new URLSearchParams(location.search) : new URLSearchParams();
const ada = { email: "ada@example.com", plan: "free" as const, used: 12, limit: 50, resets: "2027-01-06" };
export const settings = {
  scenario: (q.get("scenario") ?? import.meta.env.VITE_AUTOHEAL_SCENARIO ?? "fixed") as Scenario,
  /** `?assistant=…` other than "ready" also means it can't run. */
  online: !(q.has("offline") || import.meta.env.VITE_AUTOHEAL_OFFLINE === "1" || (q.has("assistant") && q.get("assistant") !== "ready")),
  stepMs: Number(q.get("stepMs") ?? 900),
  /** `?assistant=not_set_up|offline|limit_reached|paused|sign_in_required|code_disabled`: why the assistant can't run, as the
   *  service says it. */
  assistant: q.get("assistant") ?? undefined,
  /** `?account`: signed in as Ada (Settings shows the account); with `?assistant=code_disabled`, her invite code no
   *  longer works. Signing in (`?signin=expired`: the link expires instead) makes the assistant ready. */
  account: q.has("account") ? ada : (null as Account | null),
  /** Website demo (lib/Demo.svelte): resolves when it may go on (paused while the visitor looks). */
  gate: undefined as (() => Promise<void>) | undefined,
  /** Website demo, variant B: shows Autoheal operating Settings; the fix waits for it. */
  ui: undefined as ((ui: NonNullable<ChatStory["ui"]>) => Promise<void>) | undefined,
};
/** Website demo (?variant=a|b): its Ask Autoheal conversations (lib/demo-chat.ts), in the page's language and OS. */
export const chatScripts: ChatStory[] = [];
const chatOf = new Map<string, ChatStory>();
/** Website demo: what the service has already noticed when the page opens. */
export const noticed: Flag[] = [];
/** Website demo: its own runs by category (progress lines and result, in the page's language and OS). */
export const scripted = new Map<string, { steps: string[]; result: Omit<Result, "run_id"> }>();
const demo = import.meta.env.VITE_AUTOHEAL_DEMO === "1";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
const runId = (ago = 0) => new Date(Date.now() - ago).toISOString().slice(0, 19) + "Z-" + Math.random().toString(16).slice(2, 6);
const ok = (id: string, summary: string, layer = "local"): Finding => ({ id, layer, ok: true, summary });
const bad = (id: string, summary: string, layer = "local"): Finding => ({ id, layer, ok: false, summary });
// A check that failed before the run and passes after it (the engine's after-state, rule's `resolved` line).
const resolved = (id: string, summary: string, layer = "local"): Finding => ({ id, layer, ok: true, before_ok: false, summary });
const wifiOk = [
  ok("wlan.connected", "Connected to WiFi.", "association"), ok("ip.ok", "This computer has a network address.", "ip"),
  ok("ip.gateway", "The router answers.", "ip"), ok("dns.ok", "Website names can be looked up.", "dns"),
];
const act = (fix: string, summary: string, status: Action["status"] = "applied"): Action => ({ fix, status, summary, journal_id: fix + "-1" });
const router = [
  "Unplug the router (the box with the blinking lights) from the wall socket.",
  "Wait 30 seconds.",
  "Plug it back in and wait about 2 minutes, until the lights stop blinking.",
  "Come back here and press “Check again”.",
];

const steps: Record<Known, string[]> = {
  internet: ["Checking that WiFi is switched on", "Looking for your WiFi network", "Checking the connection to your router", "Checking that websites can be found", "Testing the internet connection"],
  slow: ["Checking what's using the computer", "Checking free disk space", "Looking for programs that start by themselves", "Checking for stuck updates"],
  audio: ["Finding your speakers and microphone", "Checking volume and mute", "Checking which microphone your call app uses", "Testing the microphone"],
  printer: ["Looking for your printer", "Checking the print queue", "Checking the printer connection", "Sending a test page"],
  pointer: ["Looking for the touchpad", "Checking it is switched on", "Checking the touchpad setting", "Checking for a connected mouse"],
  bluetooth: ["Looking for the Bluetooth hardware", "Checking the Bluetooth service", "Checking Bluetooth is switched on"],
  freeform: ["Reading your description", "Checking the most likely causes", "Testing the fix"],
};
// An AI run: many steps, no percentage, minutes long.
const agentSteps = [
  "Reading your description", "Running the usual checks", "Looking at the email app's settings", "Checking the date and time",
  "Checking the connection to the mail server", "Looking at recent changes on this computer", "Thinking about what else could cause this",
  "Trying a likely fix", "Checking whether that helped", "Undoing it, because it didn't help", "Trying another approach",
  "Checking the security software", "Checking whether that helped", "Putting everything back the way it was", "Writing up what was checked",
];

/** `after`: findings once a question was answered yes (default: the fine ones). */
interface Content { summary: string; findings: Finding[]; actions?: Action[]; steps?: string[]; need?: NeedsUser; yes?: string; no?: string; after?: Finding[] }
type Kind = Exclude<Scenario, "deliberate" | "service_down" | "agent_long" | "agent_offline" | "agent_failed" | "agent_healthy" | "chat_followup" | "chat_phone" | "bt_disconnected" | "bt_off" | "space_full" | `flagged_${string}` | `spawned_${string}` | `printer_${string}` | `phone_${string}` | "raw_error">;

const slowConfirm: Record<"confirm_empty_recycle_bin" | "confirm_close_app", Content> = {
  confirm_empty_recycle_bin: {
    summary: "The disk is almost full. Autoheal cleared 2 GB of temporary files, but the computer needs more room.",
    findings: [bad("slow.disk_full", "The disk is almost full")],
    after: [resolved("slow.disk_ok", "The main disk was almost full · made room")],
    actions: [act("clean_temp", "Deleted 2 GB of old temporary files")],
    need: { kind: "confirm_empty_recycle_bin", prompt: "The Recycle Bin holds 9 GB of deleted files. Empty it to make room? Those files will be gone for good." },
    yes: "Autoheal emptied the Recycle Bin and freed 9 GB. The computer has room to work again.",
    no: "Autoheal freed 2 GB by deleting old temporary files and left the Recycle Bin as it is. The disk is still quite full.",
  },
  confirm_close_app: {
    summary: "One program is using most of the computer's memory.",
    findings: [bad("slow.memory_hog", "One program is using most of the memory")],
    after: [resolved("slow.memory_ok", "The computer was almost out of memory · biggest program closed")],
    need: { kind: "confirm_close_app", prompt: "“Chrome” is using most of the computer's memory. Close it? Anything not saved in it will be lost." },
    yes: "Autoheal closed “Chrome”, which was using most of the memory. You can open it again whenever you like.",
    no: "Autoheal left “Chrome” open. The computer may stay slow while it uses so much memory.",
  },
};

const content: Record<Known, Partial<Record<Kind, Content>>> = {
  internet: {
    fixed: {
      summary: "I switched WiFi back on.",
      findings: [resolved("wlan.radio_on", "WiFi was switched off · switched back on"), ...wifiOk, ok("internet.ok", "The internet works over WiFi.", "upstream")],
      actions: [act("radio_on", "Switched WiFi back on.")],
    },
    still_down: {
      summary: "I switched WiFi back on. Your WiFi and router work, but the internet behind the router is down. The computer is fine. Autoheal could not fix this automatically.",
      findings: [resolved("wlan.radio_on", "WiFi was switched off · switched back on"), ...wifiOk.slice(0, 3), bad("internet.unreachable", "The router is reachable but the internet behind it is not.", "upstream")],
      actions: [act("radio_on", "Switched WiFi back on.")],
      steps: router,
    },
    not_your_fault: {
      summary: "Your computer is connected to your router, but the router can't reach the internet. The problem is with the router or your internet provider.",
      findings: [ok("wlan.assoc", "Connected to your WiFi “Home”", "association"), ok("ip.gateway", "The router answers", "ip"), bad("upstream.no_internet", "The router has no internet", "upstream")],
      steps: router,
    },
    needs_user: {
      summary: "The computer forgot the password for your WiFi network “Home”.",
      findings: [bad("wlan.profile_missing", "The WiFi password is missing", "association")],
      after: [resolved("wlan.connected", "Your WiFi network wasn't saved · connected", "association"), ...wifiOk.slice(1)],
      need: { kind: "wifi_password", ssid: "Home", prompt: "Type the WiFi password for “Home”. It's often printed on a sticker on the bottom of the router." },
      yes: "Autoheal saved your WiFi password and you're connected to “Home” again.",
    },
    needs_reboot: {
      summary: "Autoheal repaired the WiFi driver (the small program that runs your WiFi). A restart finishes the repair.",
      findings: [bad("wlan.driver_broken", "The WiFi driver had stopped working")],
      actions: [act("reinstall_driver", "Reinstalled the WiFi driver from a saved copy")],
    },
    failed: {
      summary: "The WiFi part of your computer isn't responding, even after Autoheal reset it. It may need a repair.",
      findings: [bad("wlan.adapter_unresponsive", "The WiFi hardware doesn't respond")],
      actions: [act("reset_adapter", "Reset the WiFi hardware"), act("reinstall_driver", "Tried to reinstall its driver", "failed")],
      steps: ["To get online meanwhile, connect your phone with its USB cable and turn on “USB tethering” in the phone's settings."],
    },
  },
  slow: {
    fixed: {
      summary: "A stuck update was using most of the computer's power. Autoheal finished it and cleared 6 GB of temporary files.",
      findings: [resolved("slow.update", "An update was stuck · finished"), ok("slow.disk", "There is enough free space now")],
      actions: [act("finish_update", "Finished the stuck update"), act("clean_temp", "Deleted 6 GB of old temporary files")],
    },
    not_your_fault: {
      summary: "Your computer is in good shape. Web pages feel slow because your internet connection is slow right now.",
      findings: [ok("slow.cpu", "The processor isn't busy"), ok("slow.disk", "There is enough free space"), bad("upstream.slow", "The internet connection is slow", "upstream")],
      steps: ["Try again in an hour; evenings are often busier.", "If it stays slow, restart the router: unplug it, wait 30 seconds, plug it back in."],
    },
    needs_user: slowConfirm.confirm_empty_recycle_bin,
    ...slowConfirm,
    needs_reboot: {
      summary: "Autoheal finished installing waiting updates. A restart completes them and makes the computer fast again.",
      findings: [bad("slow.pending_updates", "Updates were waiting to finish")],
      actions: [act("finish_update", "Finished installing the updates")],
    },
    failed: {
      summary: "The disk is full of your own files (photos, videos, documents). Autoheal never deletes your files, so it couldn't make enough room.",
      findings: [bad("slow.disk_full", "The disk is almost full"), ok("slow.temp", "There are no temporary files left to delete")],
      steps: ["Ask someone you trust to copy old photos and videos to a USB stick, then delete them from this computer."],
    },
  },
  audio: {
    fixed: {
      summary: "Your call app was using the laptop's built-in microphone instead of your headset. Autoheal switched it to the headset.",
      findings: [resolved("audio.default_mic", "The wrong microphone was selected · headset chosen")],
      actions: [act("set_default_mic", "Made your headset the microphone for calls")],
    },
    not_your_fault: {
      summary: "Your headset's own mute switch is on, so the computer gets no sound from its microphone.",
      findings: [ok("audio.mic_found", "Your headset is connected"), bad("audio.hw_muted", "The headset is muted by its own switch")],
      steps: ["Look for a small switch or button with a microphone symbol on the headset cable or ear cup.", "Press it once, then come back here and press “Check again”."],
    },
    needs_user: {
      summary: "Another program is holding on to your microphone, so your call app can't use it.",
      findings: [bad("audio.mic_busy", "Another program is using the microphone")],
      need: { kind: "confirm_close_app", prompt: "“Skype” is holding on to the microphone. Close Skype? Anything not saved in it will be lost." },
      yes: "Autoheal closed Skype. Your call app can use the microphone again.",
      no: "Autoheal left Skype open. Your call app may not hear you while Skype holds the microphone.",
    },
    needs_reboot: {
      summary: "Autoheal reinstalled the sound driver (the small program that runs your speakers and microphone). A restart finishes the repair.",
      findings: [bad("audio.driver_broken", "The sound driver had stopped working")],
      actions: [act("reinstall_driver", "Reinstalled the sound driver")],
    },
    failed: {
      summary: "The computer can't find any microphone. If you use a headset, it may be broken or not plugged in properly.",
      findings: [bad("audio.no_mic", "No microphone found"), ok("audio.speakers", "The speakers work")],
      steps: ["Unplug the headset and plug it back in firmly.", "If it has a USB plug, try a different USB socket."],
    },
  },
  printer: {
    fixed: {
      summary: "An old document was stuck in the print queue and blocking everything else. Autoheal cleared it and printing works again.",
      findings: [resolved("print.queue", "A document was stuck in the print queue · removed")],
      actions: [act("clear_print_queue", "Cleared the stuck print queue")],
    },
    not_your_fault: {
      summary: "The printer says it's out of paper.",
      findings: [ok("print.found", "Your printer is connected"), ok("print.queue", "The print queue is fine"), bad("print.no_paper", "The printer is out of paper")],
      steps: ["Put paper in the printer's tray.", "Press “Check again”. Your document will print by itself."],
    },
    // A kind the GUI doesn't know: shown as a plain text question.
    needs_user: {
      summary: "The printer wants a PIN before it will connect to this computer.",
      findings: [bad("print.pairing", "The printer is waiting for a PIN")],
      need: { kind: "printer_pin", prompt: "Type the 4-digit PIN shown on the printer's screen." },
      yes: "The printer is connected again and ready to print.",
    },
    needs_reboot: {
      summary: "Autoheal reinstalled the printer driver (the small program that runs your printer). A restart finishes the repair.",
      findings: [bad("print.driver_broken", "The printer driver had stopped working")],
      actions: [act("reinstall_driver", "Reinstalled the printer driver")],
    },
    failed: {
      summary: "Autoheal can't reach the printer. It may be switched off, or not connected to your WiFi.",
      findings: [bad("print.unreachable", "The printer doesn't answer"), ok("print.driver", "The printer driver is fine")],
      steps: ["Check that the printer is switched on and its screen is lit.", "Switch the printer off and on again, wait a minute, then try again."],
    },
  },
  pointer: {
    fixed: {
      summary: "The touchpad was turned off in Windows Settings, so the pointer didn't move. Autoheal turned it back on.",
      findings: [ok("pointer.touchpad", "The touchpad hardware is switched on"), resolved("pointer.setting_on", "The touchpad was off in Settings · turned back on")],
      actions: [act("turn_on_touchpad", "Turned the touchpad back on")],
    },
    not_your_fault: {
      summary: "The touchpad is fine. Your wireless mouse isn't talking to the computer, most likely because its batteries are flat.",
      findings: [ok("pointer.touchpad", "The touchpad is switched on and working"), bad("pointer.mouse_silent", "The wireless mouse isn't responding")],
      steps: ["Put new batteries in the mouse, or charge it.", "Check that its small USB receiver is plugged in firmly."],
    },
    needs_user: {
      summary: "The touchpad turns itself off while a mouse is connected, and a mouse (or its small USB receiver) is plugged in.",
      findings: [ok("pointer.touchpad", "The touchpad is switched on"), bad("pointer.off_with_mouse", "A plugged-in mouse switches the touchpad off")],
      steps: ["Unplug the mouse or its small USB receiver, then try the touchpad.", "To use both: press the Windows key, type “touchpad”, press Enter, open “Touchpad” and tick “Leave touchpad on when a mouse is connected”."],
    },
    needs_reboot: {
      summary: "Autoheal turned the touchpad's driver (the small program that runs it) back on. A restart finishes the repair.",
      findings: [bad("pointer.touchpad_driver_problem", "The touchpad's driver had stopped working")],
      actions: [act("enable_touchpad_driver", "Turned the touchpad driver back on")],
    },
    failed: {
      summary: "Windows can't find the touchpad. It may be switched off in the computer's setup screen (BIOS), which Autoheal can't change.",
      findings: [bad("pointer.no_touchpad", "Windows can't find the touchpad")],
      actions: [act("scan_for_touchpad", "Asked Windows to look for the touchpad again")],
      steps: ["On a laptop, look for a key with a touchpad picture (often F5, F6 or F9) and press it, alone or together with the Fn key.", "If the touchpad still does nothing, ask the shop or the computer maker's support to switch it back on in the setup screen (BIOS)."],
    },
  },
  bluetooth: {
    fixed: {
      summary: "Bluetooth was switched off, so your headphones couldn't connect. Autoheal switched it back on.",
      findings: [ok("bluetooth.adapter", "The Bluetooth hardware is working."), ok("bluetooth.service", "The Bluetooth service is running."), resolved("bluetooth.on", "Bluetooth was switched off · switched back on")],
      actions: [act("bluetooth_on", "Switched Bluetooth back on.")],
    },
    not_your_fault: {
      summary: "Bluetooth on this computer works. Your headphones aren't answering, most likely because their battery is flat or they're connected to your phone.",
      findings: [ok("bluetooth.on", "Bluetooth is switched on"), bad("bluetooth.device_silent", "The headphones don't answer")],
      steps: ["Charge the headphones, or switch them off and on again.", "Turn off Bluetooth on your phone for a moment, so the headphones connect to the computer instead."],
    },
    needs_user: {
      summary: "Bluetooth is switched off with a key or switch on the computer.",
      findings: [bad("bluetooth.radio_hw_off", "Bluetooth is off by a key or switch")],
      steps: ["Look for a key with an airplane or wireless picture and press it, alone or together with the Fn key.", "Some laptops have a small wireless switch on the side or front: slide it on."],
    },
    needs_reboot: {
      summary: "Autoheal turned the Bluetooth driver (the small program that runs it) back on. A restart finishes the repair.",
      findings: [bad("bluetooth.driver_problem", "The Bluetooth driver had stopped working")],
      actions: [act("enable_bluetooth_driver", "Turned the Bluetooth driver back on")],
    },
    failed: {
      summary: "Windows can't find any Bluetooth hardware. Not every computer has Bluetooth, or it may be switched off in the computer's setup screen (BIOS).",
      findings: [bad("bluetooth.no_adapter", "Windows can't find any Bluetooth hardware")],
      actions: [act("scan_for_bluetooth", "Asked Windows to look for the Bluetooth hardware again")],
      steps: ["On a desktop computer, a small USB Bluetooth adapter adds Bluetooth.", "On a laptop, look for a key with an airplane or wireless picture and press it, alone or together with the Fn key."],
    },
  },
  freeform: {
    fixed: {
      summary: "The computer's clock was a day behind, so secure websites and email refused to connect. Autoheal set the correct time.",
      findings: [resolved("time.ok", "The clock was wrong · set right")],
      actions: [act("sync_time", "Set the correct date and time")],
    },
    not_your_fault: {
      summary: "Your computer and internet are fine. The email service itself is having problems right now, for everyone.",
      findings: [ok("net.internet", "The internet works", "upstream"), bad("upstream.service_down", "The email service isn't answering", "upstream")],
      steps: ["Wait an hour and try again.", "You can check the email company's website on your phone for news about the outage."],
    },
    needs_user: {
      summary: "The email app's saved settings are damaged.",
      findings: [bad("mail.profile_corrupt", "The email app's settings are damaged")],
      need: { kind: "confirm_data_loss", prompt: "To fix email, Autoheal needs to reset the email app. Emails not yet sent will be lost; everything else stays. Go ahead?" },
      yes: "Autoheal reset the email app. Your emails are back.",
      no: "Autoheal left the email app as it is. Email may keep failing until it's reset.",
    },
    needs_reboot: {
      summary: "Autoheal repaired a system file the email app needs. A restart finishes the repair.",
      findings: [bad("sys.file_damaged", "A system file was damaged")],
      actions: [act("repair_system_files", "Repaired the damaged system file")],
    },
    failed: {
      summary: "Autoheal couldn't figure out what's wrong. Here's everything it checked; a report will help whoever looks at it next.",
      findings: [ok("net.internet", "The internet works", "upstream"), ok("time.ok", "The date and time are right"), ok("mail.server", "The mail server answers", "upstream"), bad("mail.unknown", "The email app still won't open")],
      actions: [act("reset_mail_cache", "Tried clearing the email app's temporary files", "rolled_back")],
    },
  },
};

const statusOf: Record<Kind, Status> = {
  fixed: "fixed", still_down: "failed", healthy: "healthy", not_your_fault: "not_your_fault", needs_user: "needs_user",
  confirm_empty_recycle_bin: "needs_user", confirm_close_app: "needs_user", needs_reboot: "needs_reboot", failed: "failed",
};
// Categories the mock has no story for (the ones only background checks flag: camera, display, …).
const other: Content = {
  summary: "Autoheal found what was wrong and fixed it.",
  findings: [bad("problem", "Found the problem")],
  actions: [act("fix", "Fixed it")],
};

function result(s: Scenario, p: RunParams): Result {
  if (s === "service_down") throw new Error("mock: service not reachable");
  const r: Result = { run_id: runId(), category: p.category, status: "failed", summary: "", root_cause: null, findings: [], actions: [], needs_user: null, steps_for_user: [] };
  if (s === "agent_offline")
    return { ...r, summary: "Understanding a problem in your own words needs the internet, and this computer is offline. Go back and pick one of the big buttons instead, or try again once you're connected." };
  if (s === "agent_failed" && p.category === "freeform") return { ...battery, run_id: r.run_id };
  if (s === "agent_healthy") return { ...soundOk, run_id: r.run_id };
  if (s === "chat_phone" && p.category === "freeform") return phoneSteps();
  if (p.category === "computer") return { ...computerSteps(), run_id: r.run_id };
  if (p.escalate && p.run_id && !p.answer) return stillBroken(past.find((x) => x.run_id === p.run_id) ?? r);
  if (s === "bt_disconnected") return { ...btDisconnected, run_id: r.run_id };
  if (s === "deliberate" && p.category === "pointer")
    return { ...r, status: "healthy", ...pointerTip[lang.current === "de" ? "de" : "en"], findings: [bad("pointer.speed_extreme", "The pointer speed is set all the way to slow or fast.")] };
  if ((s === "phone_busy" || s === "phone_unreadable" || s === "raw_error") && p.category === "freeform") return { ...phoneStory(s), run_id: r.run_id };
  if (s === "bt_off" && (p.category === "bluetooth" || p.assist || p.answer?.confirm_ui)) return { ...btOff(p), run_id: r.run_id };
  if (p.category === "freeform" && /firefox/i.test(p.text ?? "")) return { ...firefox(p.answer?.confirm_action), run_id: r.run_id };
  if (s === "space_full" && (p.category === "freeform" || p.answer?.choose_trash)) return { ...spaceStory(p.answer?.choose_trash), run_id: r.run_id };
  if ((s === "printer_choose" || s === "printer_off") && p.category === "printer") return { ...printerStory(s, p.answer?.choose_printer), run_id: r.run_id };
  if (s === "chat_followup" && p.category === "freeform") return { ...(said(p.conversation_id) ? meetAllow : meetCamera), run_id: r.run_id };
  const kind: Kind = s === "agent_long" || s === "agent_failed" ? "failed" : /^(flagged|spawned|chat|bt|space)_/.test(s) || s === "deliberate" ? "fixed" : (s as Kind);
  if (kind === "healthy")
    return { ...r, status: "healthy", ...(healthy[lang.current === "de" ? "de" : "en"]), findings: [ok("all", "Everything Autoheal knows how to check is working")] };
  const c = content[p.category as Known]?.[kind] ?? (slowConfirm as Partial<Record<Kind, Content>>)[kind] ?? other;
  const base = { ...r, findings: c.findings, actions: c.actions ?? [], steps_for_user: c.steps ?? [], root_cause: c.findings.find((f) => !f.ok)?.id ?? null };
  const [k, v] = Object.entries(p.answer ?? {})[0] ?? [];
  if (!k) return { ...base, status: statusOf[kind], summary: c.summary, needs_user: statusOf[kind] === "needs_user" ? c.need! : null };
  // Answered: confirm_* "no" skips the risky fix (what the engine should do), anything else completes it.
  if (k.startsWith("confirm_") && v !== "yes")
    return { ...base, status: "failed", summary: c.no ?? "Autoheal left it as it is.", actions: [...base.actions, act(k.replace("confirm_", ""), "Skipped, as you asked", "skipped")] };
  return { ...base, status: "fixed", findings: c.after ?? c.findings.filter((f) => f.ok), summary: c.yes ?? "Done. Autoheal finished the repair.", actions: [...base.actions, act(k.replace("confirm_", ""), c.yes ?? "Finished the repair")] };
}

// The texts of rules/printer.toml (printer.choose, printer.off) and win/printer.rs, as the service sends them.
const OLD = "HP LaserJet 1020";
const NEW = "Canon PIXMA TS5350";
const printerTexts = {
  en: {
    ready: (n: string) => `The printer "${n}" is ready.`,
    queue: "Nothing is stuck in the print queue.",
    spooler: "The printing service is running.",
    choose: `The printer is ready. Documents go to "${OLD}".`,
    chooseAsk: "Which printer do you want to use? Autoheal also stops Windows from changing it by itself.",
    off: `The printer "${OLD}" is switched off or can't be reached, so documents can't get to it.`,
    offAsk: `"${OLD}" is switched off or can't be reached. Which printer do you want to use instead?`,
    fixed: "Documents now go to the printer you chose.",
    chosen: `Documents went to "${OLD}" · the printer you chose is the default now`,
    offChosen: `The printer "${OLD}" is switched off · another printer chosen`,
    made: (n: string) => `Made "${n}" the default printer, so documents go to it.`,
    goes: (n: string) => `Documents go to "${n}".`,
    healthy: "The printer is ready to print",
    tips: ["If nothing prints, check that the printer is switched on.", "Make sure the printer has paper and ink."],
  },
  it: {
    ready: (n: string) => `La stampante "${n}" è pronta.`,
    queue: "Nessun documento è bloccato nella coda di stampa.",
    spooler: "Il servizio di stampa è attivo.",
    choose: `La stampante è pronta. I documenti vanno a "${OLD}".`,
    chooseAsk: "Quale stampante vuoi usare? Autoheal impedisce anche a Windows di cambiarla da solo.",
    off: `La stampante "${OLD}" è spenta o non raggiungibile, quindi i documenti non le arrivano.`,
    offAsk: `"${OLD}" è spenta o non raggiungibile. Quale stampante vuoi usare al suo posto?`,
    fixed: "Ora i documenti vanno alla stampante che hai scelto.",
    chosen: `I documenti andavano a "${OLD}" · ora la predefinita è la stampante che hai scelto`,
    offChosen: `La stampante "${OLD}" è spenta · scelta un'altra stampante`,
    made: (n: string) => `Ho reso "${n}" la stampante predefinita, così i documenti vanno lì.`,
    goes: (n: string) => `I documenti vanno a "${n}".`,
    healthy: "La stampante è pronta a stampare",
    tips: ["Se non viene stampato nulla, controlla che la stampante sia accesa.", "Controlla che la stampante abbia carta e inchiostro."],
  },
};
function printerStory(s: "printer_choose" | "printer_off", chosen?: string): Omit<Result, "run_id"> {
  const x = printerTexts[lang.current === "it" ? "it" : "en"];
  const off = s === "printer_off";
  const base = { category: "printer", tips: [], steps_for_user: [] as string[] };
  const head = [ok("printer.spooler", x.spooler)];
  // Two real printers and the default works: healthy, with "Use a different printer" (evidence.choices).
  if (!off && chosen === undefined) {
    const def: Finding = { ...ok("printer.default", x.goes(OLD)), evidence: { choices: [OLD, NEW] } };
    return { ...base, status: "healthy", root_cause: null, actions: [], needs_user: null, summary: x.healthy, tips: x.tips, findings: [...head, ok("printer.ready", x.ready(OLD)), ok("printer.queue", x.queue), def] };
  }
  if (!chosen) {
    const options = off ? [NEW] : [OLD, NEW];
    return {
      ...base, status: "needs_user", root_cause: off ? "printer.off" : "printer.choose", actions: [],
      summary: off ? x.off : x.choose,
      findings: off ? [...head, bad("printer.off", x.off)] : [...head, ok("printer.ready", x.ready(OLD)), ok("printer.queue", x.queue), bad("printer.choose", x.choose)],
      needs_user: { kind: "choose_printer", prompt: off ? x.offAsk : x.chooseAsk, options },
    };
  }
  return {
    ...base, status: "fixed", root_cause: off ? "printer.off" : "printer.choose", needs_user: null, summary: x.fixed,
    findings: [...head, resolved(off ? "printer.off" : "printer.choose", off ? x.offChosen : x.chosen), ok("printer.ready", x.ready(chosen)), ok("printer.queue", x.queue)],
    actions: [act("choose_default_printer", x.made(chosen))],
  };
}

// The texts of rules/macos/pointer.toml (pointer.bt_disconnected), as the service sends them.
const btDisconnected: Result = {
  run_id: "", category: "pointer", status: "needs_user", root_cause: "pointer.bt_disconnected", needs_user: null, actions: [], os_limit: true,
  summary: "The Bluetooth mouse or trackpad \"DIERYA-M1\" is paired with this Mac but not connected.",
  findings: [ok("pointer.trackpad", "The built-in trackpad works"), bad("pointer.bt_disconnected", "DIERYA-M1 is paired but not connected")],
  steps_for_user: [
    "Switch \"DIERYA-M1\" off and on again (the switch is on its underside) and make sure it is charged.",
    "Click the {ui:control_center} Control Center icon in the menu bar, click {ui:bluetooth} Bluetooth and click \"DIERYA-M1\" to connect it.",
  ],
};

// The texts of crates/agent phone_android.rs `not_read`, as the service sends them (English and German).
const phoneTexts = {
  en: {
    busy: "Another program on this computer is using the phone (Android tools). Close it, then check again.",
    unreadable: "Autoheal could not read the phone.",
    step: "Unplug the phone, plug it in again and unlock it, then try again.",
  },
  de: {
    busy: "Ein anderes Programm auf diesem Computer verwendet das Telefon (Android-Tools). Schließen Sie es und prüfen Sie dann erneut.",
    unreadable: "Autoheal konnte das Telefon nicht auslesen.",
    step: "Ziehen Sie das Telefon ab, schließen Sie es wieder an und entsperren Sie es, dann versuchen Sie es erneut.",
  },
};
function phoneStory(s: "phone_busy" | "phone_unreadable" | "raw_error"): Omit<Result, "run_id"> {
  const x = phoneTexts[lang.current === "de" ? "de" : "en"];
  const raw = "USB Error: Access denied (insufficient permissions)";
  const base = { category: "phone", status: "needs_user" as Status, actions: [], needs_user: null, steps_for_user: [] as string[] };
  if (s === "phone_busy") return { ...base, root_cause: "phone.busy", summary: x.busy, findings: [bad("phone.busy", x.busy)] };
  if (s === "phone_unreadable")
    return { ...base, root_cause: "phone.unreadable", summary: x.unreadable, findings: [{ ...bad("phone.unreadable", x.unreadable), evidence: { error: raw } }], steps_for_user: [x.step] };
  return { ...base, status: "failed", root_cause: "phone.unreadable", summary: raw, findings: [bad("phone.unreadable", raw)] };
}

// The phones' Steps from the link sheet (LinkCheck.svelte): rules/ios/phone.toml and rules/android/apps.toml
// computer.deeper, as the phone apps send them (English and German).
const computerTexts = {
  en: {
    ios: ["On your Mac, Autoheal checks battery wear and crashes. Read only.", "Install Autoheal on your Mac: autoheal.app", "Plug in the iPhone, unlock it, tap Trust if asked.", "Open Autoheal on the Mac, choose the iPhone."],
    android: ["On your Mac or PC, Autoheal checks battery health and app crashes. Read only.", "Install Autoheal on your Mac or PC: autoheal.app", "{ui:settings} Settings, About phone: tap Build number 7 times.", "Developer options: switch on USB debugging.", "Plug in the phone, tap Allow.", "Open Autoheal on the computer, choose the phone."],
  },
  de: {
    ios: ["Auf Ihrem Mac prüft Autoheal Batterieabnutzung und Abstürze. Nur lesend.", "Installieren Sie Autoheal auf dem Mac: autoheal.app", "Schließen Sie das iPhone an, entsperren Sie es, tippen Sie bei Nachfrage auf Vertrauen.", "Öffnen Sie Autoheal auf dem Mac, wählen Sie das iPhone."],
    android: ["Auf Mac oder PC prüft Autoheal Akkuzustand und App-Abstürze. Nur lesend.", "Installieren Sie Autoheal auf Mac oder PC: autoheal.app", "{ui:settings} Einstellungen, Über das Telefon: Tippen Sie 7-mal auf Build-Nummer.", "Entwickleroptionen: Schalten Sie USB-Debugging ein.", "Schließen Sie das Telefon an, tippen Sie auf Zulassen.", "Öffnen Sie Autoheal am Computer, wählen Sie das Telefon."],
  },
};
function computerSteps(): Omit<Result, "run_id"> {
  const ipad = "ipad" in document.documentElement.dataset; // rules/ios fill in {device}: "iPad" there
  const [summary, ...steps] = computerTexts[lang.current === "de" ? "de" : "en"][document.documentElement.dataset.os === "ios" ? "ios" : "android"].map((s) => (ipad ? s.replaceAll("iPhone", "iPad") : s));
  return { category: "computer", status: "needs_user", summary, root_cause: null, findings: [], actions: [], needs_user: null, steps_for_user: steps };
}

// The texts of rules/macos/bluetooth.toml (bluetooth.off) and ui::bluetooth_offer / bluetooth_answer, as the service
// sends them (English and German).
const btTexts = {
  en: {
    off: "Bluetooth is switched off, so headphones, mice and keyboards can't connect.",
    step: "Click the {ui:control_center} Control Center icon in the menu bar (two small switches), then click {ui:bluetooth} Bluetooth and switch it on.",
    ask: "Bluetooth is switched off. Switch it on?",
    on: "Switched Bluetooth on.",
  },
  de: {
    off: "Bluetooth ist ausgeschaltet, daher können sich Kopfhörer, Mäuse und Tastaturen nicht verbinden.",
    step: "Klicken Sie in der Menüleiste auf das {ui:control_center} Kontrollzentrum (zwei kleine Schalter), dann auf {ui:bluetooth} „Bluetooth“, und schalten Sie es ein.",
    ask: "Bluetooth ist ausgeschaltet. Einschalten?",
    on: "Ich habe Bluetooth eingeschaltet.",
  },
};
function btOff(p: RunParams): Omit<Result, "run_id"> {
  const x = btTexts[lang.current === "de" ? "de" : "en"];
  const base = { category: "bluetooth", root_cause: "bluetooth.off", actions: [] as Action[], steps_for_user: [] as string[], needs_user: null };
  const off = [ok("bluetooth.adapter", "The Bluetooth hardware is working."), bad("bluetooth.off", x.off)];
  if (p.answer?.confirm_ui === "yes")
    return { ...base, status: "fixed", summary: x.on, findings: [resolved("bluetooth.off", x.on)], actions: [act("ui", x.on)] };
  if (p.answer?.confirm_ui) return { ...base, status: "needs_user", summary: x.off, findings: off, steps_for_user: [x.step], steps_reason: "user_choice" };
  if (p.assist) return { ...base, status: "needs_user", summary: x.ask, findings: off, needs_user: { kind: "confirm_ui", prompt: x.ask }, details: x.off };
  return { ...base, status: "needs_user", summary: x.off, findings: off, steps_for_user: [x.step], assist: true };
}

// Ask Autoheal, any scenario, a message naming Firefox (Linux snap): a fix offered as one line (confirm_action), the
// why only in `details` (History, the report). Yes: reinstalled; no: left as it is.
/** "Copy first": the folder the system's picker returns in the browser preview. */
export const pickedFolder = () => (document.documentElement.dataset.os === "windows" ? "D:\\Backup" : "/Volumes/Backup");

// The texts of crates/agent/src/space.rs as the service sends them (English and German).
const spaceTexts = (bin: "Trash" | "Recycle Bin") => ({
  en: {
    ask: `Only 4 GB free of 256 GB. Move some of these to the ${bin}?`,
    moved: (what: string, n: number) => (n === 1 ? `Moved ${what} to the ${bin}.` : `Moved ${n} files (${what}) to the ${bin}.`),
    hint: `Empty the ${bin} to free the space.`,
    copied: (what: string, n: number, to: string) => (n === 1 ? `Copied ${what} to ${to}. Move the original to the ${bin}?` : `Copied ${n} files (${what}) to ${to}. Move the originals to the ${bin}?`),
    kept: "Autoheal left your files as they are.",
  },
  de: {
    ask: "Nur 4 GB von 256 GB frei. Einige davon in den Papierkorb verschieben?",
    moved: (what: string, n: number) => (n === 1 ? `${what} in den Papierkorb verschoben.` : `${n} Dateien (${what}) in den Papierkorb verschoben.`),
    hint: "Leeren Sie den Papierkorb, um den Platz freizugeben.",
    copied: (what: string, n: number, to: string) => (n === 1 ? `${what} nach ${to} kopiert. Das Original in den Papierkorb verschieben?` : `${n} Dateien (${what}) nach ${to} kopiert. Die Originale in den Papierkorb verschieben?`),
    kept: "Autoheal hat Ihre Dateien unverändert gelassen.",
  },
});

function spaceStory(answer?: string): Omit<Result, "run_id"> {
  const win = document.documentElement.dataset.os === "windows";
  const l = lang.current === "de" ? "de" : "en";
  const tx = spaceTexts(win ? "Recycle Bin" : "Trash")[l];
  const home = win ? "C:\\Users\\Anna" : "/Users/anna";
  const dir = (d: string) => (win ? `${home}\\${d}` : `${home}/${d}`);
  const files = [
    { id: "f1", name: "IMG_4021.MOV", from: dir(win ? "Videos" : "Movies"), size: 12_455_000_000, when: "2026-08-14T17:02:00Z", video: true },
    { id: "f2", name: "Wedding raw.mp4", from: dir("Documents"), size: 6_120_000_000, when: "2025-06-21T12:30:00Z", video: true },
    { id: "f3", name: "Ubuntu 24.04.iso", from: dir("Downloads"), size: 6_200_000_000, when: "2026-03-02T09:10:00Z", video: false },
    { id: "f4", name: "Holiday 2024.zip", from: dir("Desktop"), size: 2_310_000_000, when: "2024-09-01T08:00:00Z", video: false },
  ];
  const destinations = win
    ? [{ name: "USB (E:)", path: "E:\\", kind: "drive" as const }]
    : [{ name: "USB Stick", path: "/Volumes/USB Stick", kind: "drive" as const }, { name: "iCloud Drive", path: `${home}/Library/Mobile Documents/com~apple~CloudDocs`, kind: "icloud" as const }];
  const gb = (b: number) => `${(b / 2 ** 30).toFixed(b < 10 * 2 ** 30 ? 1 : 0)} GB`;
  const base = { category: "slow", root_cause: "slow.disk_full", findings: [], actions: [], steps_for_user: [], language: l };
  const [act0, rest = ""] = answer ? [answer.split(":")[0], answer.slice(answer.indexOf(":") + 1)] : [];
  const ids = rest.split("|")[0].split(",");
  const picked = files.filter((f) => ids.includes(f.id));
  const size = picked.reduce((n, f) => n + f.size, 0);
  const what = picked.length === 1 ? picked[0].name : gb(size);
  if (!answer) return { ...base, status: "needs_user", summary: tx.ask, needs_user: { kind: "choose_trash", prompt: tx.ask, files, free: 4 * 2 ** 30, size: 256 * 2 ** 30, destinations } };
  if (answer === "keep") return { ...base, status: "healthy", summary: tx.kept, needs_user: null };
  if (act0 === "copy") {
    const to = rest.slice(rest.indexOf("|") + 1);
    const q = tx.copied(what, picked.length, destinations.find((d) => d.path === to)?.name ?? to.split(/[\\/]/).filter(Boolean).pop() ?? to);
    return { ...base, status: "needs_user", summary: q, needs_user: { kind: "choose_trash", prompt: q, files: picked, copied: true } };
  }
  const done = tx.moved(what, picked.length);
  return { ...base, status: "fixed", summary: done, tips: [tx.hint], needs_user: null, actions: [act("trash_files", done)] };
}

function firefox(answer?: string): Omit<Result, "run_id"> {
  const base = { category: "freeform", root_cause: "app.snap_launch_denied", steps_for_user: [], needs_user: null };
  const broken = bad("app.snap_launch_denied", "Firefox stops as soon as it starts");
  if (answer === undefined) {
    const prompt = "Firefox is damaged. Reinstall it? About 1 minute, needs the internet.";
    return {
      ...base, status: "needs_user", summary: prompt, findings: [broken], actions: [],
      needs_user: { kind: "confirm_action", prompt },
      details: "Firefox can't start because the helper that launches snap apps lost a security permission, so every launch stops at once. Reinstalling Firefox repairs it. Your bookmarks and passwords are kept. It can be undone.",
    };
  }
  if (answer !== "yes")
    return { ...base, status: "failed", summary: "Autoheal left Firefox as it is.", findings: [broken], actions: [act("reinstall_firefox", "Skipped, as you asked", "skipped")] };
  return {
    ...base, status: "fixed", summary: "Firefox works again.",
    findings: [resolved("app.snap_launch_denied", "Firefox stopped as soon as it started · reinstalled")],
    actions: [act("reinstall_firefox", "Reinstalled Firefox")],
    details: "Firefox couldn't start because the helper that launches snap apps had lost a security permission. Autoheal reinstalled Firefox, which repaired it. Your bookmarks and passwords were kept. You can undo it in History.",
  };
}

// The user asked Ask Autoheal why the battery runs down; the assistant found nothing it could change.
const battery: Result = {
  run_id: "", category: "freeform", status: "failed", root_cause: null, needs_user: null,
  summary: "Nothing on this computer is draining the battery: no program keeps it busy and the power settings are normal. The battery itself holds less charge than when it was new, which is normal wear after a few years.",
  findings: [ok("power.plan", "The power settings are normal"), ok("power.apps", "No program keeps the computer busy"), bad("battery.wear", "The battery holds less charge than when it was new")],
  actions: [],
  steps_for_user: ["Lower the screen brightness a little; it uses the most power.", "If the battery runs out within an hour, a shop can replace it."],
};

// The phones' assistant: a summary and at most 4 short steps (crates/android chat.rs), in English or Russian.
const phoneSteps = (): Result => ({
  run_id: runId(), category: "freeform", status: "needs_user", root_cause: null, needs_user: null, findings: [], actions: [],
  ...(lang.current === "ru"
    ? { summary: "Похоже, телефон не видит вашу сеть Wi-Fi. Попробуйте так:", steps_for_user: ["Откройте Настройки, затем Wi-Fi.", "Выключите Wi-Fi и через 10 секунд включите снова.", "Выберите свою сеть и введите пароль.", "Если не помогло, перезагрузите роутер."] }
    : { summary: "It looks like the phone can't see your Wi-Fi network. Try this:", steps_for_user: ["Open Settings, then Wi-Fi.", "Turn Wi-Fi off, wait 10 seconds, turn it on.", "Pick your network and type its password.", "If that didn't help, restart your router."] }),
});

// The assistant's healthy answer, as the service sends it: its steps come as tips (crates/agent `healthy_tips`).
const soundOk: Result = {
  run_id: "", category: "audio", status: "healthy", root_cause: null, needs_user: null, actions: [], steps_for_user: [],
  summary: "Your sound works: the speakers are on, the volume is at 60% and nothing is muted. Zoom may be using a different speaker than this computer.",
  findings: [ok("audio.speakers", "The speakers are on and not muted"), ok("audio.volume", "The volume is at 60%")],
  tips: [
    "In Zoom, click the arrow next to the microphone button and choose your speakers under “Select a speaker”.",
    "Leave the call and join it again.",
    "If there is still no sound, restart the computer.",
  ],
};

// The reported conversation: the camera works, so Meet itself isn't showing video; then "I already pressed block".
const cameraOk = [ok("camera.device", "A camera is connected and switched on"), ok("camera.privacy", "Apps are allowed to use the camera")];
const meetCamera: Result = {
  run_id: "", category: "camera", status: "needs_user", root_cause: "meet.camera_off", needs_user: null,
  summary: "Your camera works and Windows lets apps use it, so Google Meet itself isn't showing your video.",
  findings: cameraOk,
  actions: [],
  steps_for_user: ["In the call, click the camera button at the bottom so it isn't crossed out.", "If Meet asks to use the camera, choose Allow."],
};
const meetAllow: Result = {
  run_id: "", category: "camera", status: "needs_user", root_cause: "browser.site_camera_blocked", needs_user: null,
  summary: "Pressing Block told your browser to keep Google Meet away from the camera. Allow it again for that website:",
  findings: [],
  actions: [],
  steps_for_user: [
    "Click the small icon just left of meet.google.com in the address bar.",
    "Next to Camera, choose Allow.",
    "Reload the page and turn the camera on in the call.",
  ],
};
// Conversations the mock service has seen (it keeps no more than the real one: that they exist).
const convos = new Set<string>();
const said = (id?: string) => !!id && convos.has(id);

/** "Still not working": the assistant starts from what that run checked and looks beyond it. */
function stillBroken(prior: Result): Result {
  const passed = prior.findings.every((f) => f.ok);
  return {
    run_id: runId(), category: prior.category, status: "needs_user", root_cause: "browser.site_blocked", needs_user: null,
    summary: passed
      ? "Everything Autoheal checked before still works, so it looked at the app you're using: your browser was keeping this website from using the camera and microphone."
      : "Autoheal started from what it found before and looked further: your browser was keeping this website from using the camera and microphone.",
    findings: prior.findings,
    actions: [],
    steps_for_user: ["Click the small icon just left of the website's address.", "Next to Camera and Microphone, choose Allow.", "Reload the page."],
  };
}

const past: Result[] = demo ? [] : [
  { ...battery, run_id: runId(2 * 36e5) },
  { ...result("fixed", { category: "printer" }), run_id: runId(3 * 864e5) },
  { ...result("not_your_fault", { category: "internet" }), run_id: runId(9 * 864e5) },
  // History labels: a run the user stopped, and a fix undone later.
  { ...result("failed", { category: "audio" }), stopped: true, summary: "You stopped the repair. Autoheal put back everything it had changed.", run_id: runId(10 * 864e5) },
  (() => {
    const r = result("fixed", { category: "bluetooth" });
    return { ...r, actions: r.actions.map((a) => ({ ...a, status: "rolled_back" as const })), run_id: runId(11 * 864e5) };
  })(),
];

const flag = (category: string, root_cause: string, title: string, summary: string, maybe_deliberate = false): Flag =>
  ({ category, root_cause, title, summary, ...(maybe_deliberate && { maybe_deliberate }) });
// Only what the service really raises in the background: never a state that may be the user's choice (muted, blocked
// permissions, a device or the touchpad switched off, keyboard helpers; issue #53), except the opt-in ones.
const known: Record<string, Flag> = {
  internet: flag("internet", "internet.down", "The internet isn't working", "WiFi is switched off", true),
  slow: flag("slow", "slow.disk_full", "The disk is almost full", "The disk is almost full."),
  audio: flag("audio", "audio.service_stopped", "The sound service is off", "The Windows sound service is switched off, so the computer can't play or record any sound."),
  printer: flag("printer", "printer.offline", "The printer is offline", "The printer is offline."),
  pointer: flag("pointer", "pointer.touchpad_driver_problem", "The touchpad's driver isn't working", "The touchpad's driver has stopped working, so the pointer doesn't move."),
  bluetooth: flag("bluetooth", "bluetooth.off", "Bluetooth is switched off", "Bluetooth was switched off.", true),
  camera: flag("camera", "camera.driver_problem", "Your camera's driver isn't working", "The camera's driver isn't working, so apps can't use the camera."),
  display: flag("display", "display.too_dark", "The screen is very dark", "Brightness is set to 0%.", true),
  driver: flag("driver", "driver.error", "A device has a driver problem", "The fingerprint reader reports an error."),
  driver2: flag("driver", "driver.recent_broken", "A device stopped working after a driver update", "A device stopped working after its driver was updated recently."),
  battery: flag("battery", "battery.not_charging", "The battery isn't charging", "The laptop is plugged in, but the battery isn't charging."),
};
const scenarioFlags = (s: Scenario): string[] =>
  s === "flagged_two" ? ["internet", "audio"]
  : s === "spawned_camera" ? ["camera"]
  : s === "bt_off" ? ["bluetooth"]
  : s === "spawned_three" || s === "flagged_clearing" ? ["internet", "camera", "display", "printer", "battery"]
  : s === "spawned_more" ? ["camera", "display", "audio", "driver", "driver2", "battery"]
  : s.startsWith("flagged_") ? [s.slice(8)]
  : [];

// The mock service's flag set: rebuilt when the scenario changes, cleared by a fixed run like the real one.
let flags: Flag[] = [];
let flagsFor = "";
let emit: (e: ServiceEvent) => void = () => {};
let clearing: ReturnType<typeof setInterval> | undefined;
export const setEmitter = (fn: typeof emit) => (emit = fn);

// `?categories=internet,slow`: a service that reports its supported categories (left out: an older service).
const categories = q.get("categories")?.split(",");

export async function status(): Promise<ServiceStatus> {
  if (settings.scenario === "service_down") throw new Error("mock: service not reachable");
  if (flagsFor !== settings.scenario) {
    flagsFor = settings.scenario;
    flags = demo ? [...noticed] : scenarioFlags(settings.scenario).map((k) => known[k]);
    hiddenNow = [];
    clearInterval(clearing);
    if (settings.scenario === "flagged_clearing")
      clearing = setInterval(() => {
        const f = flags.pop();
        if (f) emit({ event: "cleared", category: f.category, root_cause: f.root_cause });
        else clearInterval(clearing);
      }, Number(q.get("clearMs") ?? 3000));
  }
  // The website demo shows only the rows it has a scripted fix for (lib/Demo.svelte fills them before the first call).
  const cats = demo ? [...scripted.keys()] : categories;
  const assistant = settings.assistant;
  const limit = assistant === "paused" && { summary: "Ask Autoheal is paused for about 7 hours. The checks and fixes in the list still work." };
  return { online: settings.online, flagged: flags.filter(shown), ...(cats && { categories: cats }), ...(assistant && { assistant }), ...(limit && { limit }), account: settings.account };
}

let polls = 0;
export async function signIn() {
  await wait(300);
  polls = 0;
  return { flow: "mock", url: "https://api.autoheal.app/signin?flow=mock" };
}
/** Pending twice, then done (or expired with `?signin=expired`). */
export async function signInPoll(): Promise<{ status: "pending" | "done" | "expired" }> {
  if (++polls <= 2) return { status: "pending" };
  if (q.get("signin") === "expired") return { status: "expired" };
  Object.assign(settings, { account: { ...ada }, assistant: undefined, online: true });
  return { status: "done" };
}
export async function signOut(): Promise<{ ok: true }> {
  await wait(300);
  Object.assign(settings, { account: null, assistant: "sign_in_required", online: false });
  return { ok: true };
}
export const deleteAccount = signOut;

// The baseline (issue #53) is the truth; `dismissed` is its keep entries, as the service still sends it.
const mockPrefs: Prefs = { auto_brightness: false, share_chats: true, warn_bluetooth: false, baseline: [] };
const baseline = () => mockPrefs.baseline!;
/** The service's per-user preferences (in memory here). */
export async function prefs(set?: Partial<Prefs>) {
  if (settings.scenario === "service_down") throw new Error("mock: service not reachable");
  Object.assign(mockPrefs, set);
  const dismissed = baseline().filter((c) => c.decision === "keep").map(({ category, root_cause, title }) => ({ category, root_cause, title }));
  return { ...mockPrefs, baseline: [...baseline()], dismissed };
}

// Like the service: a possible problem is kept for good, a true one (and internet.down) hidden until it clears.
const key = (f: { category: string; root_cause: string }) => `${f.category}/${f.root_cause}`;
let hiddenNow: string[] = [];
// Bluetooth switched off (service `quick::OPT_IN`) only for a user who asked for it (the website demo shows it anyway).
const optedOut = (f: Flag) => !demo && f.category === "bluetooth" && !!f.maybe_deliberate && !mockPrefs.warn_bluetooth;
const shown = (f: Flag) => !hiddenNow.includes(key(f)) && !baseline().some((c) => c.decision !== "fixed" && key(c) === key(f)) && !optedOut(f);
/** One baseline entry per state: a new answer replaces the old one. */
function record(f: { category: string; root_cause: string; title: string }, decision: Choice["decision"]) {
  mockPrefs.baseline = [...baseline().filter((c) => key(c) !== key(f)), { category: f.category, root_cause: f.root_cause, title: f.title, decision, at: Math.floor(Date.now() / 1000) }];
}
export async function dismiss(f: { category: string; root_cause: string }, again: boolean) {
  const k = key(f);
  if (again) {
    mockPrefs.baseline = baseline().filter((c) => key(c) !== k);
    hiddenNow = hiddenNow.filter((h) => h !== k);
    return prefs();
  }
  const up = flags.find((x) => key(x) === k);
  if (!up) throw new Error("That problem isn't showing any more.");
  if (up.maybe_deliberate && up.root_cause !== "internet.down") record(up, "keep");
  else hiddenNow.push(k);
  return prefs();
}
/** The first scan's "On purpose?" answers and Settings' "Ask again" (reset: forgotten, asked at the next scan). */
export async function choose(f: { category: string; root_cause: string }, decision: "keep" | "fixed" | "reset") {
  const k = key(f);
  if (decision === "reset") mockPrefs.baseline = baseline().filter((c) => key(c) !== k);
  else record({ ...f, title: baseline().find((c) => key(c) === k)?.title ?? flags.find((x) => key(x) === k)?.title ?? f.root_cause }, decision);
  return prefs();
}

/** Website demo: the service notices `f` (so its row's × works like the real one). */
export function raise(f: Flag) {
  if (!flags.some((x) => key(x) === key(f))) flags.push(f);
}

/** Dev panel: the service notices one more problem (cycles through the spawned examples); null when hidden from this user. */
export function newFlag(): Flag | null {
  const f = ["camera", "display", "driver", "driver2", "battery"].map((k) => known[k]).find((f) => !flags.includes(f)) ?? known.camera;
  if (!flags.includes(f)) flags.push(f);
  return shown(f) ? f : null;
}

/** The Wi-Fi speed check (the internet check with the `speed` answer) on a crowded 2.4 GHz WiFi whose router also
 *  sends a 5 GHz one; each measurement a little different, as real ones are. */
function speedResult(): Result {
  const down = Math.round(38 + Math.random() * 8);
  const wifi = { signal: 72, channel: 6, band: "2.4", nearby: [] };
  const seen = { crowd: 7, crowded: true, faster: { band: "5", channel: 36, signal: 62, same_name: false, name: "Home-5G" } };
  return {
    run_id: runId(), category: "internet", status: "healthy", summary: "Your internet works", root_cause: null, actions: [], needs_user: null, steps_for_user: [],
    findings: [
      ...wifiOk, ok("internet.ok", "The internet works over WiFi.", "upstream"),
      { id: "router.info", layer: "upstream", ok: true, summary: "The router was identified.", evidence: { wifi, seen } },
      { id: "wlan.use_5ghz", layer: "association", ok: false, summary: "This computer uses the router's 2.4 GHz WiFi, and its faster 5 GHz WiFi reaches here too.", evidence: { wifi, seen, name: "Home-5G" } },
      { id: "speed.result", layer: "upstream", ok: true, summary: `Download ${down} Mbps, latency 21 ms.`, evidence: { down_mbps: down, latency_ms: 21, bytes: 21_100_000, server: "speed.cloudflare.com" } },
    ],
    tips: [
      "This computer uses the router's 2.4 GHz WiFi, which is slower and shared with the neighbours' networks. The router also sends a 5 GHz WiFi, \"Home-5G\", and it reaches here well.",
      "Connect to \"Home-5G\" in the WiFi list; its password is usually the same. Near the router it is much faster.",
      "Far from the router, 2.4 GHz reaches further: if \"Home-5G\" drops there, go back to the other network.",
    ],
  };
}

let current = 0;
export const cancel = () => current++;

export async function run(p: RunParams, onProgress: (p: Progress) => void): Promise<Result> {
  const me = ++current;
  if (demo && chatScripts.length && p.conversation_id && !p.escalate) return chatRun(p, onProgress, me);
  const long = settings.scenario === "agent_long";
  const script = scripted.get(p.category);
  const list = script ? script.steps : p.answer ? ["Finishing the repair", "Checking that it worked"]
    : p.escalate ? ["Starting from what Autoheal already checked", "Looking at the apps and the browser", "Writing up what to do"]
    : said(p.conversation_id) ? ["Reading your reply", "Looking at what Autoheal already found"]
    : long ? agentSteps : (steps[p.category as Known] ?? ["Looking at the problem", "Fixing it", "Checking that it worked"]);
  for (const [i, step] of list.entries()) {
    onProgress(long ? { step } : { step, pct: Math.round((i / list.length) * 100) });
    await wait(settings.stepMs * (long ? 2.5 : 1));
    await settings.gate?.();
    if (me !== current) throw new Error("cancelled");
  }
  const r = script ? { ...script.result, run_id: runId() } : p.answer?.speed ? speedResult() : result(settings.scenario, p);
  if (p.conversation_id) convos.add(p.conversation_id);
  past.unshift(r);
  if (r.status === "fixed" || r.status === "healthy") {
    flags = flags.filter((f) => f.category !== r.category);
    hiddenNow = hiddenNow.filter((k) => !k.startsWith(r.category + "/"));
  }
  return r;
}

/** Website demo: a scripted conversation. The typed words pick the story (a visitor's own words by keywords, else
 *  "pick one"); in the same conversation a yes runs its fix, a no leaves it. */
async function chatRun(p: RunParams, onProgress: (p: Progress) => void, me: number): Promise<Result> {
  const l = (lang.current in demoRecover ? lang.current : "en") as DemoLang;
  const [k, v] = Object.entries(p.answer ?? {})[0] ?? [];
  const conv = p.conversation_id!;
  const story = k === "choose_demo" ? chatScripts.find((s) => s.ask === v)
    : k ? chatOf.get(conv)
    : pickStory(chatScripts, p.text ?? "");
  if (story) chatOf.set(conv, story);
  const offering = !k || k === "choose_demo";
  const list = !story ? [] : offering ? story.steps : v === "yes" ? story.fixSteps : [];
  for (const [i, step] of list.entries()) {
    onProgress({ step });
    if (i === 0 && !offering && story?.ui) await settings.ui?.(story.ui);
    await wait(settings.stepMs);
    await settings.gate?.();
    if (me !== current) throw new Error("cancelled");
  }
  const base = { run_id: runId(), category: story?.category ?? "freeform", root_cause: null, findings: [], actions: [], needs_user: null, steps_for_user: [] };
  const r: Result = !story
    ? { ...base, status: "needs_user", summary: pickOne(l)[0], needs_user: { kind: "choose_demo", prompt: pickOne(l)[1], options: chatScripts.map((s) => s.ask) } }
    : offering
      ? { ...base, status: "needs_user", summary: story.offer, needs_user: { kind: "confirm_action", prompt: story.offer, ...(story.finds && { finds: story.finds }) } }
      : v === "yes"
        ? { ...base, status: "fixed", summary: story.done, actions: [story.noUndo ? { fix: "ui", status: "applied", summary: story.change } : act("demo_fix", story.change)] }
        : story.manual
          ? { ...base, status: "needs_user", summary: story.manual[0], steps_for_user: story.manual.slice(1) }
          : { ...base, status: "failed", summary: declined(l), actions: [act("demo_fix", declined(l), "skipped")] };
  past.unshift(r);
  return r;
}

export async function rollback(id: string): Promise<Result> {
  await wait(settings.stepMs * 2);
  const r = past.find((x) => x.run_id === id)!;
  r.actions = r.actions.map((a) => (a.status === "applied" ? { ...a, status: "rolled_back" } : a));
  return { ...r };
}

export const history = async () => past;
export async function reportProblem(about: import("./api").ReportAbout, comment: string, send: boolean): Promise<Record<string, unknown>> {
  await wait(300);
  if (send) return { id: 1 };
  const runs = past.filter((r) => about.runIds.includes(r.run_id));
  return { conv: about.conversationId ?? null, comment, meta: { os: "macos", lang: "en-US", version: "0.0.0", build: null }, messages: about.messages ?? [], runs };
}

// `?firstscan=company`: the forum's company PC (issue #53). [root cause, ask (true) or policy (false), en, de]; the
// summary of a possibly deliberate or policy-set finding is its rule's title, as the service sends it.
const company: [string, boolean, string, string][] = [
  ["audio.mic_volume_low", true, "Your microphone volume is at 0", "Die Lautstärke Ihres Mikrofons steht auf 0"],
  ["audio.speaker_muted", true, "Your speakers are muted", "Ihre Lautsprecher sind stummgeschaltet"],
  ["bluetooth.service_stopped", true, "The Bluetooth service is switched off", "Der Bluetooth-Dienst ist ausgeschaltet"],
  ["camera.privacy_policy", false, "Your organisation blocks apps from using the camera", "Ihre Organisation sperrt die Kamera für Apps"],
  ["audio.mic_privacy_policy", false, "Your organisation blocks apps from using the microphone", "Ihre Organisation sperrt das Mikrofon für Apps"],
  ["camera.browser_camera_policy", false, "Microsoft Edge isn't allowed to use the camera", "Microsoft Edge darf die Kamera nicht verwenden"],
  ["audio.browser_mic_policy", false, "Microsoft Edge isn't allowed to use the microphone", "Microsoft Edge darf das Mikrofon nicht verwenden"],
];

/** `?firstscan`: the first scan (once per page load) finds the disk almost full and Bluetooth off (a possible
 *  problem); `?firstscan=company` the company PC above plus the full disk. Without it the scan already ran. Like the
 *  service, it records every asked state as kept and every policy-set one as "policy". */
let scanned = !q.has("firstscan");
export async function firstScan(): Promise<Result | null> {
  if (scanned) return null;
  scanned = true;
  await wait(settings.stepMs * 4);
  const de = lang.current === "de";
  const findings: Finding[] = q.get("firstscan") === "company"
    ? [
        ...company.map(([id, ask, en, deText]) => ({ id, layer: "local", ok: false, summary: de ? deText : en, evidence: { category: id.split(".")[0], maybe_deliberate: true, ...(!ask && { policy: true }) } })),
        { id: known.slow.root_cause, layer: "local", ok: false, summary: de ? "Der Datenträger ist fast voll" : known.slow.title, evidence: { category: "slow", maybe_deliberate: false } },
      ]
    : [known.slow, known.bluetooth].map((f) => ({ id: f.root_cause, layer: "local", ok: false, summary: f.summary, evidence: { category: f.category, maybe_deliberate: !!f.maybe_deliberate } }));
  for (const f of findings) {
    const e = f.evidence as { category: string; maybe_deliberate: boolean; policy?: boolean };
    if (e.maybe_deliberate) record({ category: e.category, root_cause: f.id, title: f.summary }, e.policy ? "policy" : "keep");
  }
  const r: Result = {
    run_id: `${Date.now()}-scan`, category: "first_scan", status: "failed", summary: `Autoheal checked your computer and found ${findings.length} things.`, root_cause: null,
    findings, actions: [], needs_user: null, steps_for_user: [],
  };
  past.unshift(r);
  return r;
}

// Recover a deleted file. A query containing "budget" finds copies, "thesis" a deleted folder; anything else finds
// none (website demo: any part of a name, the names in the page's language). Empty states: `?disk=hdd|unknown` (default ssd), `?onedrive=1|business`, `?gdrive=1`, `?dropbox=1`,
// `?fh=on|off|unreachable` (also whether File History shows up as an earlier copy). macOS (`?os=macos`): `?fda=0` (no Full
// Disk Access; its guide draws System Preferences with `?a11y_macos=12`), `?tm=on|off|unreachable`, `?icloud=1`.
const hoursAgo = (h: number) => new Date(Date.now() - h * 36e5).toISOString().slice(0, 19) + "Z";
const words = () => demoRecover[demo && lang.current in demoRecover ? (lang.current as keyof typeof demoRecover) : "en"];
const found = (n = words().names): Found[] => [
  { id: "rb-1", name: n.budget, from: "C:\\Users\\Anna\\Documents", source: "recycle_bin", when: hoursAgo(3), kind: "file", size: 48_310 },
  { id: "rp-1", name: n.budget, from: "C:\\Users\\Anna\\Documents", source: "restore_point", when: hoursAgo(27), kind: "file", size: 46_902 },
  { id: "fh-1", name: n.draft, from: "C:\\Users\\Anna\\Desktop", source: "file_history", when: hoursAgo(75), kind: "file", size: 1_288_490 },
  { id: "rp-2", name: n.notes, from: "C:\\Users\\Anna\\Documents\\Home", source: "restore_point", when: hoursAgo(24 * 9), kind: "file", size: 15_222 },
  { id: "rp-3", name: n.thesis, from: "C:\\Users\\Anna\\Documents", source: "restore_point", when: hoursAgo(27), kind: "folder", files: 23, size: 18_406_112 },
];
const missing = (n = words().names): Found[] => [
  found(n)[4],
  { id: "rp-4", name: n.tax, from: "C:\\Users\\Anna\\Documents", source: "restore_point", when: hoursAgo(27), kind: "file", size: 220_118 },
  { id: "rp-5", name: n.photos, from: "C:\\Users\\Anna\\Documents", source: "restore_point", when: hoursAgo(27), kind: "folder", files: 1, size: 3_104_220 },
];

export async function recoverSearch(query: string, folder?: RecoverFolder): Promise<RecoverSearch> {
  const me = ++current;
  await wait(1500);
  if (me !== current) throw new Error("cancelled");
  const od = q.get("onedrive");
  const fh = q.get("fh");
  const hits = found().filter((f) => demo ? f.name.toLowerCase().includes(query.trim().toLowerCase())
    : (/budget/i.test(query) && f.kind === "file") || (/thesis/i.test(query) && f.kind === "folder"));
  return {
    results: hits.filter((f) => !folder || f.from.toLowerCase().includes(folder)),
    disk: (["hdd", "unknown"].includes(q.get("disk") ?? "") ? q.get("disk") : "ssd") as RecoverSearch["disk"],
    drive: "C:",
    onedrive: !!od,
    onedrive_business: od === "business",
    google_drive: q.has("gdrive"),
    dropbox: q.has("dropbox"),
    file_history: fh === "on" || fh === "unreachable" ? fh : "off",
    restore_points: 3,
    truncated: q.has("truncated"),
    ...mac(),
  };
}
/** The macOS-only fields, from the page's query (absent unless asked for). */
const mac = () => ({
  ...(q.has("fda") && { full_disk_access: q.get("fda") !== "0" }),
  ...(q.has("tm") && { time_machine: q.get("tm") as RecoverSearch["time_machine"] }),
  ...(q.has("icloud") && { icloud: true }),
});

export async function recoverPoints(_folder?: RecoverFolder): Promise<RecoverPoints> {
  await wait(400);
  const fh = q.get("fh");
  const points: RecoverPoint[] = [{ source: "restore_point", when: hoursAgo(27) }, { source: "restore_point", when: hoursAgo(24 * 9) }];
  if (fh === "on") points.push({ source: "file_history" });
  return { points, file_history: fh === "on" || fh === "unreachable" ? fh : "off", ...mac() };
}

/** Documents in the newer restore point lacks a few items; anything else has nothing missing. */
export async function recoverMissing(folder: RecoverFolder | undefined, point: RecoverPoint): Promise<{ results: Found[]; truncated: boolean }> {
  const me = ++current;
  await wait(1500);
  if (me !== current) throw new Error("cancelled");
  const newest = point.source === "restore_point" && point.when! > hoursAgo(48);
  return { results: newest && (!folder || folder === "documents") ? missing() : [], truncated: false };
}

/** The thesis folder lists its first items, a notes file its first lines; anything else only its name and details. */
export async function recoverPreview(id: string): Promise<import("./api").RecoverPreview> {
  await wait(300);
  if (id === TAXES_ID) return { kind: "folder", items: heldItems((lang.current in demoRecover ? lang.current : "en") as DemoLang), more: 10 };
  const f = [...found(), ...missing()].find((x) => x.id === id);
  if (f?.kind === "folder") return { kind: "folder", items: [{ name: "Chapters", folder: true }, { name: "Figures", folder: true }, { name: "Thesis.docx", folder: false }, { name: "Sources.bib", folder: false }], more: (f.files ?? 4) - 2 };
  if (f && /notes|budget/i.test(f.name)) return { kind: "text", text: "Rent 950\nPower 64\nInternet 29" };
  return { kind: "none" };
}

/** Copies to the Desktop and records it like the service: a "recover" run History lists and Undo removes. A
 *  folder counts its files up; a cancel stops it (the service removes the partial copy). */
export async function recoverRestore(id: string, onProgress: (p: Progress) => void): Promise<{ path: string; run_id: string }> {
  const me = ++current;
  const f = [...found(), ...missing()].find((x) => x.id === id);
  if (!f) throw new Error("That file is no longer in the list. Search again.");
  if (f.kind === "folder") {
    const total = f.files ?? 0;
    for (let n = 0; n <= total; n += Math.max(1, Math.ceil(total / 8))) {
      onProgress({ step: words().copiedOf(n, total), pct: total ? Math.round((n / total) * 100) : 100 });
      await wait(400);
      if (me !== current) throw new Error("cancelled");
    }
  } else await wait(700);
  const run_id = runId();
  const summary = words().copied(f.name);
  past.unshift({ run_id, category: "recover", status: "fixed", summary, root_cause: null, findings: [], actions: [act("recover_copy", summary)], needs_user: null, steps_for_user: [] });
  return { path: `C:\\Users\\Anna\\Desktop\\Recovered by Autoheal\\${f.name}`, run_id };
}

export function backgroundFix(): Result {
  const r = result("fixed", { category: "internet" });
  past.unshift(r);
  return r;
}

// The phone check (PhoneCheck.svelte): `?phone=wait` never finds a phone, `?phone=seen` finds a locked iPhone, else
// nothing twice and then a phone is read. `?link=ios|android`: a phone asks for a check a moment after the window opens
// (`&expire=1`: it already gave up, so the view closes at its first report; `&gaveup=1`: it gives up 6 s (or `=N` s) later, so the
// service's next poll closes the view).
let phoneCalls = 0;
export async function phoneCheck(): Promise<PhoneResult> {
  await wait(500);
  const n = phoneCalls++;
  const mode = q.get("phone");
  const f = (id: string, ok: boolean, summary: string): Finding => ({ id, layer: "local", ok, summary });
  const base = { run_id: `mock-phone-${n}`, category: "phone", actions: [], needs_user: null, steps_for_user: [] };
  if (mode === "wait" || (mode !== "seen" && n < 2)) {
    const s = "No phone is plugged into this Mac.";
    return { ...base, status: "needs_user", phone: "none", summary: s, root_cause: "phone.none", findings: [f("phone.none", false, s)] };
  }
  if (mode === "seen") {
    const s = "The iPhone doesn't answer this Mac.";
    return { ...base, status: "needs_user", phone: "seen", summary: s, root_cause: "phone.no_answer", findings: [f("phone.no_answer", false, s)] };
  }
  return {
    ...base, status: "needs_user", phone: "read", root_cause: "phone.battery_worn",
    summary: "The iPhone's battery is worn: 76% of its original capacity.",
    findings: [f("phone.battery_worn", false, "Battery: 76% of its original capacity, 812 charge cycles."), f("phone.storage", true, "Storage: 41% used."), f("phone.panics", true, "No restarts from crashes in the last 30 days.")],
    steps_for_user: ["Ask Apple or an authorized repair shop about a new battery."],
  };
}
export async function linkReport(r: { id: string; state: string }): Promise<{ ok?: true; error?: string }> {
  console.info("link_report", r);
  await wait(100);
  return q.get("expire") ? { error: "closed" } : { ok: true };
}
const link = q.get("link");
if (link) setTimeout(() => emit({ event: "phone_link", id: "mockmockmockmock0001", platform: link === "android" ? "android" : "ios", model: link === "android" ? "Pixel 8" : "iPhone 15" }), 800);
if (link && q.get("gaveup")) setTimeout(() => emit({ event: "phone_link_closed", id: "mockmockmockmock0001" }), 800 + 1000 * (Number(q.get("gaveup")) || 6));

// The phone's side (LinkCheck.svelte): no computer ever opens it, or `?linkstate=opened|failed|...` at once.
export const linkStart = async () => ({ id: "mockmockmockmock0002", expires_in: 600 });
export const linkState = async () => ({ state: q.get("linkstate") ?? "pending" });
export async function linkCancel(id: string) {
  console.info("link_cancel", id);
  return { ok: true };
}
