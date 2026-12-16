//! What Autoheal can do itself, on every OS and in every category: one registry of the typed tools that change
//! something (the privileged repairs included) and the engine fixes an answer most often hands to the user instead,
//! each with what it does and the words of steps it makes unnecessary. An answer that ends with steps says why
//! (`autoheal_core::STEPS_REASONS`); "no tool" (or an OS limit the OS doesn't really set) while a tool here covers the
//! steps is sent back once, then turned into the yes/no offer itself. Steps stay the exception: hands (physical), a
//! password only the user has (credentials), a preference that is theirs (user_choice), a real OS limit (os_forbids).

use crate::agent::Os::{self, Linux, MacOs, Windows};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// How the user's yes reaches the tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Called without `agreed` the tool only checks and asks itself (its own question ends the run).
    Asks,
    /// Autoheal asks this one-line question (`agent::ACTION_OFFER`); the yes calls the tool with its fixed args.
    Question(&'static str),
    /// A repair the model calls directly for a fault (its arguments come from what it found): never offered.
    Direct,
}

/// Where a tool's arguments come from when the code builds the offer itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Args {
    /// Always these (JSON).
    Fixed(&'static str),
    /// Only the model knows them (a printer, a website, a service).
    Model,
    /// The app named in the conversation, tried with each package manager (`reinstall_candidates`).
    App,
    /// The call app named in the conversation and the device its words name (`media_candidates`).
    Media,
}

#[derive(Debug)]
pub struct Cap {
    pub tool: &'static str,
    pub os: &'static [Os],
    /// The categories it belongs to (empty: any).
    pub categories: &'static [&'static str],
    pub does: &'static str,
    /// Words of steps (any language Autoheal speaks) this tool makes unnecessary.
    intent: &'static str,
    pub args: Args,
    pub offer: Offer,
}

const ALL: &[Os] = &[Windows, Linux, MacOs];

macro_rules! cap {
    ($tool:expr, $os:expr, $cats:expr, $does:expr, $intent:expr, $args:expr, $offer:expr) => {
        Cap { tool: $tool, os: $os, categories: $cats, does: $does, intent: $intent, args: $args, offer: $offer }
    };
}

/// The registry. Order matters within a match: the first one this machine has wins.
pub static CAPS: &[Cap] = &[
    cap!("reinstall_package", &[Linux, MacOs], &[], "reinstall an installed app or package whose files are damaged (apt, snap, flatpak; Homebrew on a Mac), after the user's yes",
        r"re-?install|install\w* .{0,30}again|reinstall|reinstalla|di nuovo|neu install|erneut install|переустанов|снова установ|snap (refresh|install|remove)|apt(-get)? install|terminal|terminale|terminal|терминал|command (that )?only you|(app|program|programm\w*|программ\w*) .{0,30}(damaged|danneggiat|beschädigt|поврежд)",
        Args::App, Offer::Asks),
    cap!("repair_package_system", &[Linux], &[], "finish interrupted installs and updates and repair broken package dependencies, after the user's yes",
        r"\bdpkg\b|broken (packages|dependencies)|interrupted (install|update)|software updater|unmet dependencies|pacchett\w* (rott|danneggiat|interrott)|defekte\w* paket|abgebrochene\w* (installation|aktualisierung)|сломанн\w* пакет|прерванн\w* (установк|обновлен)",
        Args::Fixed("{}"), Offer::Asks),
    cap!("restart_service", &[Linux], &[], "restart one stuck or failed system service, after the user's yes",
        r"restart (the )?([\w.-]+ )?service|riavvi\w* (il )?servizio|servizio .{0,30}riavvi|dienst .{0,30}neu (start|gestartet)|neu ?start\w* .{0,20}dienst|перезапуст\w* (служб|сервис)",
        Args::Model, Offer::Asks),
    cap!("repair_app", &[Windows], &[], "repair or reinstall an installed app with winget, after the user's yes",
        r"re-?install|repair (the )?(app|program)|install\w* .{0,30}again|reinstalla|ripar\w* (l'app|il programma)|neu install|erneut install|reparier|переустанов|восстанов\w* (приложени|программ)",
        Args::Model, Offer::Asks),
    cap!("system_file_repair", &[Windows], &[], "check and repair Windows system files (DISM, then sfc), after the user's yes",
        r"\bsfc\b|\bdism\b|system file checker|system files|file di sistema|systemdateien|системн\w* файл",
        Args::Fixed("{}"), Offer::Asks),
    cap!("choose_default_printer", &[Windows], &["printer"], "ask which installed printer documents go to and make it the default",
        r"default printer|stampante predefinita|standarddrucker|принтер по умолчанию|gestire la stampante|manage my default printer|standarddrucker verwalten",
        Args::Fixed("{}"), Offer::Asks),
    cap!("printer_default_mode", &[Windows], &["printer"], "change how the default printer is chosen (Windows manages it, a decoy, or one fixed printer)",
        r"default printer|stampante predefinita|standarddrucker|принтер по умолчанию",
        Args::Model, Offer::Asks),
    cap!("allow_site_media", &[Windows, MacOs], &["audio", "camera"], "remove a browser's block on a website's microphone or camera, or allow it",
        r"site settings|address bar|lock icon|camera icon|allow (the )?(site|website)|impostazioni (del )?sito|barra degli indirizzi|lucchetto|website.?einstellungen|adressleiste|schloss.?symbol|настройк\w* сайта|адресн\w* строк|значок замка",
        Args::Model, Offer::Asks),
    // Before the Windows privacy switches: it turns on those the named app needs, and allows the app itself.
    cap!("app_media_access", ALL, &["audio", "camera"], "let one app use the microphone or camera (macOS: it asks again after a restart; Windows: allowed directly), after the user's yes",
        r"(can't|cannot|can not|don't|doesn't) (hear|see) me|(isn't|is not|not) allowed to use the (microphone|mic|camera)|privacy (&|and) security.{0,40}(microphone|camera)|(microphone|camera).{0,40}(switch|turn)\w* on|permission.{0,40}(microphone|mic|camera)|(microphone|mic|camera).{0,30}(not working|doesn't work|black) in|camera\b.{0,10}black|non mi (sentono|sente|vedono|vede)|non (ha|è) .{0,20}permess\w*.{0,30}(microfono|fotocamera)|privacy e sicurezza.{0,40}(microfono|fotocamera)|(microfono|fotocamera).{0,30}non funziona in|fotocamera.{0,10}nera|(hören|hört|sehen|sieht) mich nicht|(darf|kann) .{0,30}(mikrofon|kamera) nicht|datenschutz (&|und) sicherheit.{0,40}(mikrofon|kamera)|(mikrofon|kamera).{0,30}funktioniert nicht in|kamera.{0,10}schwarz|(меня|мне) не (слышно|слышат|видно|видят)|нет доступа к (микрофону|камере)|конфиденциальность и безопасность.{0,40}(микрофон|камер)|(микрофон|камера).{0,30}не работает в|камер\w*.{0,10}черн",
        Args::Media, Offer::Asks),
    cap!("bluetooth_on", &[Windows, Linux], &["bluetooth"], "switch Bluetooth on when it is off in software",
        r"(turn|switch)( the)? bluetooth( back)? on|(turn|switch) on( the)? bluetooth|(attiva|accendi)\w*( il)? bluetooth|bluetooth .{0,20}(einschalten|aktivieren)|включи\w* bluetooth",
        Args::Fixed("{}"), Offer::Question("Bluetooth is switched off. Switch it on?")),
    cap!("camera_on", &[Windows], &["camera"], "switch the camera on (privacy switches and the device)",
        r"(turn|switch)( the)? camera( back)? on|(turn|switch) on( the)? camera|camera (access|privacy)|allow (apps|desktop apps) to (use|access) (the|your) camera|(attiva|consenti)\w* .{0,30}fotocamera|kamera.{0,30}(einschalten|zulassen|erlauben)|(включи|разреш)\w* .{0,30}камер",
        Args::Fixed("{}"), Offer::Question("The camera is switched off for apps. Switch it on?")),
    cap!("allow_microphone", &[Windows], &["audio"], "allow apps to use the microphone (Windows privacy switches)",
        r"microphone (access|privacy)|allow (apps|desktop apps)( to)? (use|access) (the|your) microphone|(consenti|attiva)\w* .{0,30}microfono|mikrofon.{0,30}(zulassen|erlauben|zugriff)|(разреш|доступ)\w* .{0,30}микрофон",
        Args::Fixed("{}"), Offer::Question("Apps aren't allowed to use the microphone. Allow them?")),
    cap!("fix_rotation", &[Windows], &["display"], "turn a sideways or upside down screen the right way up",
        r"rotat|sideways|upside down|orientation|ruota|orientamento|capovolt|drehen|ausrichtung|поверн|ориентац",
        Args::Fixed("{}"), Offer::Question("The screen is turned. Turn it the right way up?")),
    cap!("reset_accessibility_toggle", &[Windows], &["keyboard"], "switch off Sticky Keys, Filter Keys, Narrator, Magnifier or high contrast",
        r"sticky keys|filter keys|toggle keys|narrator|magnifier|high contrast|tasti permanenti|filtro tasti|assistente vocale|lente di ingrandimento|contrasto elevato|einrastfunktion|anschlagverzögerung|sprachausgabe|bildschirmlupe|залипани|фильтраци\w* ввода|экранн\w* (диктор|луп)",
        Args::Fixed("{}"), Offer::Question("A keyboard or screen helper is switched on. Switch it off?")),
    cap!("resync_clock", &[Windows, Linux], &[], "set the clock from the internet (automatic time on)",
        // A clock that is wrong or to be set, not one named as a place ("the WiFi icon near the clock", "vicino all'orologio").
        r"\bclock\b[^.]{0,40}\b(wrong|off|behind|ahead|incorrect)\b|\b(wrong|set|fix|correct|adjust|sync\w*)\b[^.]{0,20}\bclock\b|date and time|automatic time|set the time|orologio[^.]{0,40}(sbagliat|indietro|avanti)|(regola|imposta|correggi|sincronizza)\w*[^.]{0,20}orologio|data e ora|ora automatica|uhrzeit|datum und uhrzeit|\bчасы\b|дат\w* и врем",
        Args::Fixed("{}"), Offer::Question("The clock is wrong. Set it from the internet?")),
    cap!("reset_battery_driver", &[Windows], &["battery"], "restart the battery's driver",
        r"battery driver|driver della batteria|akkutreiber|драйвер аккумулятор",
        Args::Fixed("{}"), Offer::Question("The battery's driver is stuck. Restart it?")),
    cap!("fix_vpn_routes", &[Windows], &["internet"], "remove routes a VPN left behind",
        r"\bvpn\b",
        Args::Fixed("{}"), Offer::Question("A VPN left settings behind that block the internet. Remove them?")),
    cap!("fix_dns_over_https", &[Windows], &["internet"], "let encrypted name lookup fall back when its server doesn't answer",
        r"dns over https|\bdoh\b|secure dns|dns sicuro|sicheres dns|безопасн\w* dns",
        Args::Fixed("{}"), Offer::Question("Secure name lookup is stuck. Repair it?")),
    cap!("restart_camera_service", &[MacOs], &["camera"], "restart the Mac's camera services",
        r"restart (the )?camera|riavvi\w* .{0,20}fotocamera|kamera.{0,20}neu ?start|перезапуст\w* камер",
        Args::Fixed("{}"), Offer::Question("The camera services are stuck. Restart them?")),
    cap!("apply_fix:radio_on", ALL, &["internet"], "switch WiFi back on",
        r"(turn|switch)( the)? wi-?fi( back)? on|(turn|switch) on( the)? wi-?fi|(attiva|accendi)\w*( il)? wi-?fi|wlan .{0,20}(einschalten|aktivieren)|wi-?fi .{0,20}einschalten|включи\w* wi-?fi",
        Args::Fixed(r#"{"name":"radio_on"}"#), Offer::Question("WiFi is switched off. Switch it on?")),
    cap!("apply_fix:disable_proxy", ALL, &["internet"], "turn off a proxy that does not work (asks first)",
        r"\bproxy\b|прокси",
        Args::Fixed(r#"{"name":"disable_proxy"}"#), Offer::Asks),
    cap!("apply_fix:use_public_dns", ALL, &["internet"], "use public name lookup (DNS) servers when the network's don't answer",
        r"\bdns\b",
        Args::Fixed(r#"{"name":"use_public_dns"}"#), Offer::Question("Website names can't be looked up. Use public name servers?")),
    // Issue #45: "contact your provider" with no evidence, or a connection that comes and goes: watch it first.
    cap!("watch_connection", ALL, &["internet"], "watch the connection for up to an hour in the background and tell what drops (the Wi-Fi, the router, its internet line), after the user's yes",
        r"(contact|call|ask) (your|the) (internet )?(service )?provider|\bisp\b|comes and goes|on and off|intermittent|keeps (dropping|disconnecting|cutting out)|(chiama|contatta|rivolgersi al|rivolgiti al)\w* (il tuo |al tuo |il )?(gestore|operatore|provider)|va e viene|a intermittenza|(ihren|den|ihrem|dem) (internet)?anbieter|immer wieder ab|провайдер|то есть,? то нет",
        Args::Fixed("{}"), Offer::Asks),
    // Offered only by the rules, for a find the user saw (`recover`): no steps' words call for it.
    cap!("restore_deleted", ALL, &["recover"], "copy a deleted file or folder Autoheal found back to the Desktop, after the user's yes",
        r"\brestore_deleted\b", Args::Model, Offer::Asks),
    // Offered only as Autoheal's card (`space`), for files the user sees and picks: no steps' words call for it.
    cap!("trash_files", ALL, &[], "move files the user names to the Trash (Recycle Bin), after the user picks them on Autoheal's card; Undo puts them back",
        r"\btrash_files\b", Args::Model, Offer::Asks),
    cap!("close_app", ALL, &[], "close or force quit the stuck apps the user names, after the user's yes",
        r"force ?quit|force ?close|end task|task manager|activity monitor|(close|quit) (the )?(app|program|window)|(won't|doesn't|does not|can't) (close|quit)|not responding|forza (la )?chiusura|termina (l'attività|il processo)|gestione attività|non risponde|(chiudi|chiudere) (l'app|il programma)|sofort beenden|task beenden|aufgabe beenden|task-manager|reagiert nicht|(schließen|beenden) (sie )?(die app|das programm)|снять задачу|принудительно (закрыть|завершить)|диспетчер задач|не отвечает|(закрой|закрыть) (приложение|программу)",
        Args::Model, Offer::Asks),
    // Run at once for "open X" (`agent::open_request`, or the model); no steps' words call for it: "click Start, type..."
    // is also the way to Settings, which is ui's.
    cap!("open_app", ALL, &[], "open (start) an installed app the user names", r"\bopen_app\b", Args::Model, Offer::Direct),
    cap!("start_updates", ALL, &[], "start installing the updates this computer is missing (Windows Update, apt, Software Update), after the user's yes",
        r"windows update|software ?update|softwareaktualisierung|check(ing)? for updates|install\w* (the |all )?updates|updates? (installieren|suchen)|nach updates suchen|cerca\w* (gli )?aggiornamenti|installa\w* (gli )?aggiornamenti|aggiornamenti (di sistema|di windows|di macos)|установ\w* обновлени|обновлени\w* (windows|системы|macos)|\bapt(-get)? (update|upgrade)",
        Args::Fixed("{}"), Offer::Asks),
    cap!("hosts_remove_entry", &[Windows, Linux], &["internet"], "disable hosts-file lines that redirect a website", r"hosts file|file hosts|hosts-datei|файл hosts", Args::Model, Offer::Direct),
    cap!("firewall_disable_rule", &[Windows], &["internet"], "disable one firewall rule that blocks a program", r"firewall|брандмауэр", Args::Model, Offer::Direct),
    cap!("rollback_driver", &[Windows], &["driver"], "go back to a device's previous driver",
        r"roll ?back|previous driver|older driver|driver precedente|vorherige\w* treiber|treiber zurück|откат|предыдущ\w* драйвер", Args::Model, Offer::Direct),
    // Last: any typed tool above that covers the steps wins. Only in runs that offer it (`Config::ui_tool`); steps it
    // covers become the takeover offer (`ui::takeover_offer`), never for what it can't take over (`ui::takeable`).
    cap!("ui", &[Windows, MacOs], &[], "do what the steps say in an installed app or a setting (Settings, Control Panel, Device Manager; System Settings on a Mac, Internet Accounts included) the way the user would, after their yes",
        crate::ui::INTENT, Args::Model, Offer::Direct),
];

impl Cap {
    /// The tool name as the model calls it, and the fixed part of its arguments (`apply_fix:NAME` -> apply_fix {name}).
    pub fn call(&self) -> (&'static str, Value) {
        let args = match self.args {
            Args::Fixed(j) => serde_json::from_str(j).unwrap_or_else(|_| json!({})),
            _ => json!({}),
        };
        (self.tool.split(':').next().unwrap_or(self.tool), args)
    }

    pub fn matches(&self, text: &str) -> bool {
        static RES: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| CAPS.iter().map(|c| regex::Regex::new(&format!("(?i){}", c.intent)).expect("CAPS intents are valid")).collect());
        CAPS.iter().position(|c| std::ptr::eq(c, self)).is_some_and(|i| RES[i].is_match(text))
    }
}

/// The capability of `tool` (an `apply_fix` call names its fix) on `os`.
pub fn find(os: Os, tool: &str, args: &Value) -> Option<&'static Cap> {
    let key = if tool == "apply_fix" { format!("apply_fix:{}", args["name"].as_str().unwrap_or("")) } else { tool.to_string() };
    CAPS.iter().find(|c| c.tool == key && c.os.contains(&os))
}

/// The tool on this machine (`os`, the tools it offers: `can`) that does what `text` (an answer's summary and steps)
/// tells the user to do; those of `category` first.
pub fn covering(os: Os, category: &str, text: &str, can: &[String]) -> Option<&'static Cap> {
    let here = |c: &&Cap| c.os.contains(&os) && can.iter().any(|n| n == c.call().0) && c.matches(text) && (c.tool != "ui" || crate::ui::takeable(text));
    CAPS.iter().filter(here).find(|c| c.categories.contains(&category)).or_else(|| CAPS.iter().filter(here).find(|c| c.categories.is_empty() || c.categories.contains(&category)))
}

/// Apps users name, by their package name (the same on apt, snap and Homebrew for these).
// shortcut: a fixed list of common apps; the model names any other through reinstall_package itself.
const APPS: &[&str] = &["firefox", "chromium", "thunderbird", "libreoffice", "vlc", "gimp", "spotify", "slack", "zoom", "telegram-desktop", "discord", "inkscape", "audacity", "obs-studio", "signal-desktop", "code", "wget", "git"];

/// `reinstall_package` arguments to try for the apps `text` names: snap, then apt (Linux); Homebrew (Mac).
pub fn reinstall_candidates(os: Os, text: &str) -> Vec<Value> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '-')).collect();
    let managers: &[&str] = match os {
        Linux => &["snap", "apt", "flatpak"],
        MacOs => &["brew"],
        Windows => &[],
    };
    let mut out = vec![];
    for app in APPS.iter().filter(|a| words.contains(a)) {
        for m in managers {
            let name = if *m == "flatpak" { flatpak_id(app) } else { Some(app.to_string()) };
            if let Some(n) = name {
                out.push(json!({"manager": m, "name": n}));
            }
        }
    }
    out
}

/// Call apps users name when the other side can't hear or see them (`app_media_access`).
// shortcut: a fixed list of call apps; the model names any other app through app_media_access itself.
/// Apps that record (no call in them): their permission is checked and offered first all the same (issue #39).
const RECORDING_APPS: &[(&str, &str)] = &[("audacity", "Audacity"), ("garageband", "GarageBand"), ("obs", "OBS")];
pub(crate) const MEDIA_APPS: &[(&str, &str)] = &[("signal", "Signal"), ("zoom", "Zoom"), ("teams", "Teams"), ("skype", "Skype"), ("discord", "Discord"), ("slack", "Slack"), ("whatsapp", "WhatsApp"), ("telegram", "Telegram"), ("webex", "Webex"), ("facetime", "FaceTime"), ("viber", "Viber")];

/// `app_media_access` arguments for the call apps `text` names, with the device the user's own words name
/// (`media::Device::said`): never guessed from the model's or Autoheal's words, which echo whatever was offered.
pub fn media_candidates(text: &str, device: crate::media::Device) -> Vec<Value> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();
    MEDIA_APPS.iter().chain(RECORDING_APPS).filter(|(w, _)| words.contains(w)).map(|(_, app)| json!({"app": app, "device": device.arg()})).collect()
}

fn flatpak_id(app: &str) -> Option<String> {
    let id = match app {
        "firefox" => "org.mozilla.firefox",
        "thunderbird" => "org.mozilla.Thunderbird",
        "libreoffice" => "org.libreoffice.LibreOffice",
        "vlc" => "org.videolan.VLC",
        "gimp" => "org.gimp.GIMP",
        "spotify" => "com.spotify.Client",
        _ => return None,
    };
    Some(id.into())
}

/// Limits the OS really sets, by OS: privacy permissions and device software approval on a Mac (TCC: only the user
/// changes them), Safari's own settings; GNOME's active keyboard layout (it never re-reads it from outside the
/// session). What a rule marks `os_limit = true` says the same. Bluetooth power on a Mac is none: an app with the
/// Accessibility permission switches it in System Settings (`ui::bluetooth_offer`), so "macOS doesn't let apps" is false.
static OS_LIMITS: LazyLock<Vec<(Os, regex::Regex)>> = LazyLock::new(|| {
    [
        (MacOs, r"privacy|security|permission|riservatezza|sicurezza|permess|datenschutz|sicherheit|berechtigung|конфиденциальност|безопасност|разрешени"),
        (MacOs, r"extension|login items|estensioni|erweiterung|расширени"),
        (MacOs, r"safari"),
        (Linux, r"keyboard layout|input source|layout di tastiera|tastaturlayout|eingabequelle|раскладк"),
    ]
    .into_iter()
    .map(|(os, p)| (os, regex::Regex::new(&format!("(?i){p}")).expect("OS_LIMITS are valid")))
    .collect()
});

/// `text` names a limit `os` really sets.
pub fn real_os_limit(os: Os, text: &str) -> bool {
    OS_LIMITS.iter().any(|(o, r)| *o == os && r.is_match(text))
}

/// Steps only hands can do: plugs, keys, buttons, cables, charging, the router, paper.
static PHYSICAL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(plug|unplug|cable|charger|charg(e|ing)|batter(y|ies)|press|button|key|switch on the|turn on the|power (button|cord|outlet|switch)|outlet|socket|router|modem|usb|port|paper|toner|ink|lid|mouse|headphones?|earbuds?|replug|move closer|repair shop)\b",
        r"|\b(collega|scollega|cavo|caricatore|caric|batteri|premi|tasto|pulsante|interruttore|presa|router|carta|toner|inchiostro|mouse|cuffie|avvicinati)",
        r"|\b(steck|kabel|ladeger|lad(en|e)|akku|drück|taste|knopf|schalter|steckdose|router|papier|toner|maus|kopfhörer)",
        r"|(подключ|отключ|кабел|заряд|аккумулятор|батаре|нажм|кнопк|клавиш|розетк|роутер|бумаг|мыш|наушник)",
    ))
    .expect("PHYSICAL is valid")
});

/// Steps that need what only the user knows: a password, a PIN, their account.
static CREDENTIALS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)password|passcode|\bpin\b|account|sign in|log ?in|apple id|passwort|kennwort|anmeld|konto|parola d'accesso|accedi|пароль|учётн|учетн|войдите|вход").expect("CREDENTIALS is valid")
});

/// What only the user knows, without the word "account": a password, a PIN, signing in.
static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)password|passcode|\bpin\b|sign in|log ?in|apple id|passwort|kennwort|anmeld|parola d'accesso|accedi|пароль|войдите").expect("SECRET is valid")
});

/// Tools that do what a real OS limit seems to forbid, by a way round it.
const BEATS_OS_LIMIT: &[&str] = &["app_media_access"];

/// What the checks decided about an answer's steps.
pub struct StepsCheck {
    /// The reason that stands (`autoheal_core::STEPS_REASONS`).
    pub reason: &'static str,
    /// A tool here does what the steps (or a claim that Autoheal can't) say: offer it instead.
    pub offer: Option<&'static Cap>,
}

/// Checks the reason an answer gives for its steps against the registry: `reason` as the model sent it (`os_limit`:
/// its older flag for os_forbids); `preference`: the user asked to change how something behaves.
pub fn check_steps(os: Os, category: &str, reason: Option<&str>, os_limit: bool, preference: bool, text: &str, can: &[String]) -> StepsCheck {
    let cap = covering(os, category, text, can);
    let said = reason.and_then(|r| autoheal_core::STEPS_REASONS.iter().copied().find(|x| *x == r)).unwrap_or(if os_limit { "os_forbids" } else { "no_tool" });
    // Each reason holds only with its own evidence; otherwise the steps are there for want of a tool.
    let holds = match said {
        "physical" => PHYSICAL.is_match(text),
        // Steps in Internet Accounts name an account without needing its password (an account's calendar switched off).
        "credentials" if autoheal_a11y::allow::internet_accounts_name(text) => SECRET.is_match(text),
        "credentials" => CREDENTIALS.is_match(text),
        "user_choice" => preference,
        // What the OS really forbids (granting a Mac app its microphone) a tool may still get round (asking again).
        "os_forbids" => real_os_limit(os, text) && !cap.is_some_and(|c| BEATS_OS_LIMIT.contains(&c.tool)),
        _ => false,
    };
    let reason = if holds { said } else { "no_tool" };
    let claim = crate::claims::claims_limit(text);
    let offer = cap.filter(|_| reason == "no_tool" || (claim && reason == "user_choice"));
    StepsCheck { reason, offer }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(os: Os) -> Vec<String> {
        let tools = match os {
            Windows => crate::typed_tools(),
            Linux => crate::linux_tools(),
            MacOs => crate::macos_tools(),
        };
        tools.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect()
    }

    /// Every tool that changes something is registered for the OS that has it, and every registered tool exists there:
    /// the registry is the one list of what Autoheal can do.
    #[test]
    fn registry_covers_every_changing_tool_on_every_os() {
        const READ_ONLY: &[&str] = &["run_probes", "apply_fix", "battery_report", "antivirus_status", "browser_media_permissions", "printer_report", "check_updates", "check_uptodate", "find_deleted", "find_large_files", "wifi_speed", "watch_result"];
        for os in [Windows, Linux, MacOs] {
            let have = names(os);
            for n in have.iter().filter(|n| !READ_ONLY.contains(&n.as_str())) {
                assert!(CAPS.iter().any(|c| c.tool == n && c.os.contains(&os)), "{os:?}: {n} is not in the registry");
            }
            // `ui` is offered per run (the A/B flag and the GUI's bridge), not by the machine; `restore_deleted` only by
            // the rules, for a find the user saw (`recover`).
            for c in CAPS.iter().filter(|c| c.os.contains(&os) && c.tool != "ui" && c.tool != "restore_deleted") {
                assert!(have.iter().any(|n| n == c.call().0), "{os:?}: the registry lists {} which this OS lacks", c.tool);
                assert!(!c.does.is_empty());
                if let Offer::Question(q) = c.offer {
                    assert!(q.ends_with('?') && q.len() <= autoheal_core::SHORT_LINE, "{q}");
                    assert!(matches!(c.args, Args::Fixed(_)), "{}: a code-built question needs fixed arguments", c.tool);
                }
            }
        }
    }

    /// The table of cases: offer vs steps.
    #[test]
    fn offer_or_steps_by_case() {
        let case = |os: Os, cat: &str, reason: &str, pref: bool, text: &str| check_steps(os, cat, Some(reason), false, pref, text, &names(os));
        // Firefox (snap) won't start: "only you can run a reinstall" is no reason for steps.
        let ff = case(Linux, "internet", "no_tool", false, "Firefox won't open: the helper that starts it lost a permission. This repair needs a one-time reinstall command that only you can run; Autoheal isn't allowed to reinstall programs. Open a terminal and type the command.");
        assert_eq!((ff.reason, ff.offer.map(|c| c.tool)), ("no_tool", Some("reinstall_package")));
        // The Windows default printer: a "Windows doesn't let Autoheal" claim, even as the user's choice.
        let pr = case(Windows, "printer", "user_choice", true, "Windows non permette ad Autoheal di cambiare la stampante predefinita. Apri Impostazioni e scegli la stampante predefinita.");
        assert_eq!(pr.offer.map(|c| c.tool), Some("choose_default_printer"));
        // A stuck service on Linux.
        let sv = case(Linux, "printer", "no_tool", false, "The printing service has stopped. Restart the cups service, then print again.");
        assert_eq!(sv.offer.map(|c| c.tool), Some("restart_service"));
        // Claimed as an OS limit where the OS sets none: still an offer.
        let fake = case(Linux, "bluetooth", "os_forbids", false, "Ubuntu doesn't let apps switch Bluetooth on. Switch Bluetooth on in Settings.");
        assert_eq!((fake.reason, fake.offer.map(|c| c.tool)), ("no_tool", Some("bluetooth_on")));
        // Hands, a password and a real OS limit stay steps.
        for (os, cat, reason, text) in [
            (Windows, "battery", "physical", "The battery is almost empty. Plug the charger in and let it charge for an hour."),
            (Linux, "pointer", "physical", "The mouse is switched off. Switch on the mouse with the switch underneath it."),
            (Linux, "internet", "credentials", "This network needs its WiFi password. Type the WiFi password when the computer asks for it."),
        ] {
            let c = case(os, cat, reason, false, text);
            assert_eq!((c.reason, c.offer.map(|c| c.tool)), (reason, None), "{text}");
        }
        // A Mac app's microphone or camera: macOS forbids granting it, but Autoheal resets it so the app asks again.
        let zoom = case(MacOs, "camera", "os_forbids", false, "Zoom isn't allowed to use the camera. Open System Settings, Privacy & Security, Camera, and switch Zoom on.");
        assert_eq!((zoom.reason, zoom.offer.map(|c| c.tool)), ("no_tool", Some("app_media_access")));
        for (os, text) in [
            (MacOs, "Your Mac's microphone works. Only you can change Signal's permission: open System Settings, Privacy & Security, Microphone, and switch on Signal."),
            (MacOs, "Il microfono funziona. Solo tu puoi cambiare il permesso di Signal: apri Impostazioni di Sistema, Privacy e sicurezza, Microfono e attiva Signal."),
            (MacOs, "Das Mikrofon funktioniert. Öffnen Sie Systemeinstellungen, Datenschutz & Sicherheit, Mikrofon und schalten Sie Signal ein."),
            (MacOs, "Микрофон работает. Откройте Системные настройки, Конфиденциальность и безопасность, Микрофон и включите Signal."),
            (Windows, "Signal isn't allowed to use the microphone. Open Settings, Privacy, Microphone and switch Signal on."),
        ] {
            let c = check_steps(os, "audio", Some("os_forbids"), true, false, text, &names(os));
            assert_eq!(c.offer.map(|c| c.tool), Some("app_media_access"), "{text}");
        }
        use crate::media::Device;
        // Issue #13: the model's steps name the camera too; the device is the user's word, not theirs.
        let said = "people say they can't hear me on Signal {\"steps_for_user\": [\"Open Privacy & Security, Camera and Microphone\"]}";
        assert_eq!(media_candidates(said, Device::Mic), [json!({"app": "Signal", "device": "mic"})]);
        assert_eq!(media_candidates("la fotocamera è nera su Zoom", Device::Camera), [json!({"app": "Zoom", "device": "camera"})]);
        assert!(media_candidates("they can't hear me", Device::Mic).is_empty());
        // A reason without its evidence doesn't hold.
        assert_eq!(case(Windows, "printer", "physical", false, "Restart the printing service.").reason, "no_tool");
        assert_eq!(case(Windows, "printer", "user_choice", false, "Pick a printer.").reason, "no_tool", "user_choice only for a preference");
    }

    /// Steps through Settings go back to the model once as "use ui", only in runs that offer it; typed tools win.
    #[test]
    fn settings_steps_point_to_ui_when_offered() {
        let steps = "Open Settings, Personalization, Colors, and switch off Transparency effects.";
        let mut can = names(Windows);
        assert_eq!(check_steps(Windows, "display", Some("no_tool"), false, false, steps, &can).offer.map(|c| c.tool), None);
        can.push("ui".into());
        assert_eq!(check_steps(Windows, "display", Some("no_tool"), false, false, steps, &can).offer.map(|c| c.tool), Some("ui"));
        assert_eq!(check_steps(Windows, "bluetooth", Some("no_tool"), false, false, "Open Settings and turn on Bluetooth.", &can).offer.map(|c| c.tool), Some("bluetooth_on"));
        assert_eq!(check_steps(Windows, "camera", Some("no_tool"), false, false, "Open the site settings in your browser.", &can).offer.map(|c| c.tool), Some("allow_site_media"));
        let mut mac = names(MacOs);
        mac.push("ui".into());
        assert_eq!(check_steps(MacOs, "display", Some("no_tool"), false, false, "Apri Impostazioni di Sistema, Aspetto, e scegli Chiaro.", &mac).offer.map(|c| c.tool), Some("ui"));
        // Owner's beta Mac 0.8.2: Internet Accounts steps said "credentials" for an account whose Calendars only need
        // switching off; a password still is the user's.
        let ia = check_steps(MacOs, "freeform", Some("credentials"), false, false, "Apri Impostazioni di Sistema, poi Account Internet. Seleziona l'account example e togli Calendari.", &mac);
        assert_eq!((ia.reason, ia.offer.map(|c| c.tool)), ("no_tool", Some("ui")));
        assert_eq!(check_steps(MacOs, "freeform", Some("credentials"), false, false, "Apri Impostazioni di Sistema, Account Internet, e inserisci di nuovo la password dell'account.", &mac).reason, "credentials");
        // Privacy pages are never ui's (a typed tool may still cover them: app_media_access).
        assert_ne!(check_steps(MacOs, "camera", Some("os_forbids"), false, false, "Open System Settings, Privacy & Security, Camera, and switch Zoom on.", &mac).offer.map(|c| c.tool), Some("ui"));
    }

    /// Steps inside an app (owner's decision 2026-12-12) are ui's, in every language, while ui is offered; steps a
    /// takeover can't do (a web page, the menu bar or the clock, restarting, quitting, an app never operated) aren't.
    #[test]
    fn steps_in_an_app_point_to_ui() {
        let mut can = names(MacOs);
        can.push("ui".into());
        let ui = |text: &str| check_steps(MacOs, "freeform", Some("no_tool"), false, false, text, &can).offer.map(|c| c.tool);
        for text in [
            "Open the App Store and click Updates in the sidebar, then Update All.",
            "Apri App Store dal Dock o da Launchpad e prova ad aprire la scheda Aggiornamenti.",
            "Öffnen Sie Discord, klicken Sie auf Benutzereinstellungen und dann auf Benachrichtigungen.",
            "Откройте Teams, нажмите на три точки и выберите Настройки, затем Уведомления.",
            "In Microsoft Teams, click Settings and more, then Settings, and switch off Notification sounds.",
        ] {
            assert_eq!(ui(text), Some("ui"), "{text}");
        }
        for text in [
            "Open Gmail in your browser, click the gear, then See all settings, and create a filter.",
            "While on the Meet page, click the lock or camera icon at the left of the address bar, set Microphone and Camera to Allow, and reload the page.",
            "Click the WiFi icon near the clock and pick the network named Home-5G.",
            "Click the Apple menu in the menu bar and choose Restart.",
            "Open 1Password, click Settings, then Security, and switch off Lock on sleep.",
            "Open Terminal and click Settings, then Profiles.",
            "Quit Zed: click its menu and choose Quit.",
            "Plug the charger in.",
        ] {
            assert_ne!(ui(text), Some("ui"), "{text}");
        }
        assert_eq!(check_steps(MacOs, "freeform", Some("no_tool"), false, false, "Open the App Store and click Updates.", &names(MacOs)).offer.map(|c| c.tool), None, "no ui in the run: steps");
    }

    /// Steps that only name the clock as a place on the screen offer no clock fix (issue #35's gate: "Click the WiFi
    /// icon near the clock and pick Home-5G" became "The clock is wrong. Set it from the internet?").
    #[test]
    fn the_clock_as_a_place_is_no_clock_fault() {
        let clock = |text: &str| covering(Windows, "internet", text, &names(Windows)).is_some_and(|c| c.tool == "resync_clock");
        assert!(!clock("Click the WiFi icon near the clock and pick the network named Home-5G."));
        assert!(!clock("Clicca l'icona del WiFi vicino all'orologio e scegli Home-5G."));
        assert!(clock("Your clock is 2 hours behind, so secure websites fail."));
        assert!(clock("Set the clock from the internet."));
        assert!(clock("L'orologio è sbagliato di due ore."));
    }

    #[test]
    fn apps_named_become_reinstall_candidates() {
        assert_eq!(reinstall_candidates(Linux, "Firefox won't open")[..2], [json!({"manager": "snap", "name": "firefox"}), json!({"manager": "apt", "name": "firefox"})]);
        assert_eq!(reinstall_candidates(MacOs, "wget crashes"), [json!({"manager": "brew", "name": "wget"})]);
        assert!(reinstall_candidates(Linux, "my printer").is_empty());
        assert_eq!(find(Linux, "apply_fix", &json!({"name": "radio_on"})).map(|c| c.tool), Some("apply_fix:radio_on"));
        assert_eq!(CAPS.iter().find(|c| c.tool == "apply_fix:radio_on").unwrap().call(), ("apply_fix", json!({"name": "radio_on"})));
    }
}
