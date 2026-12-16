//! The apps Autoheal may operate, and the pages of them it may open: Windows Settings (`ms-settings:` pages), Control
//! Panel applets (canonical names) and Device Manager; macOS System Settings (`x-apple.systempreferences:` panes); and
//! the browsers Safari, Chrome, Edge and Firefox: their own settings pages (site permissions) and the one website the
//! user named (`site:discord.com/app`), for that web app's own settings. Anything else is refused. Pages about
//! passwords, accounts, privacy and security are refused too, and a window showing one is never read
//! (`page_allowed`, `browser_page_allowed`): those are the user's. One exception: macOS Internet Accounts
//! (`INTERNET_ACCOUNTS`), where every change asks the user first and nothing is typed.
//!
//! In a browser, controls that send, post, buy, delete or sign in or out are never operated (`denied_control`), and
//! nothing is typed into a web page (only the browser's own settings search box takes words: `search_field`).
//!
//! Any other installed app the user's request is about (`App::Other`, `other_target`), by its name: never a password
//! manager, keychain or credential store, a bank, wallet, payment or trading app, a terminal, shell or system tool that
//! runs or deletes anything, security software, a remote-access app, a file manager, or another browser
//! (`refused_app`). Its window is read like a web page (`outline::web`: conversations dropped, fields hidden) and its
//! title stays out of the outline; buying and paying are never pressed (`purchase`); sending, deleting, signing in or
//! out, installing and the like ask the user first, by name (`sensitive`); nothing is typed but into a search box.

use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    /// Windows Settings (SystemSettings.exe).
    WinSettings,
    /// A Control Panel applet (control.exe; the applet's own host process).
    WinControlPanel,
    /// Device Manager (devmgmt.msc in mmc.exe).
    WinDeviceManager,
    /// macOS System Settings / System Preferences (com.apple.systempreferences).
    MacSystemSettings,
    /// The browsers (`browser`): their settings, and the one website the user named.
    Safari,
    Chrome,
    Edge,
    Firefox,
    /// Any other installed app the user's request is about: `Target::page` is its name as the user calls it, which the
    /// OS layer looks up (macOS: an installed .app by its name or localized name; Windows: the Start menu's app).
    Other,
}

impl App {
    /// The name the agent and the model use.
    pub fn name(self) -> &'static str {
        match self {
            App::WinSettings => "settings",
            App::WinControlPanel => "control_panel",
            App::WinDeviceManager => "device_manager",
            App::MacSystemSettings => "system_settings",
            App::Safari => "safari",
            App::Chrome => "chrome",
            App::Edge => "edge",
            App::Firefox => "firefox",
            App::Other => "app",
        }
    }

    /// A web browser: its windows are read and operated under the browser rules (`browser_page_allowed`,
    /// `denied_control`, a yes before every change).
    pub fn browser(self) -> bool {
        matches!(self, App::Safari | App::Chrome | App::Edge | App::Firefox)
    }

    /// What the user calls it (the question and the report).
    pub fn label(self) -> &'static str {
        match self {
            App::WinSettings => "Settings",
            App::WinControlPanel => "Control Panel",
            App::WinDeviceManager => "Device Manager",
            App::MacSystemSettings => "System Settings",
            App::Safari => "Safari",
            App::Chrome => "Chrome",
            App::Edge => "Edge",
            App::Firefox => "Firefox",
            App::Other => "the app",
        }
    }
}

/// The apps of `os` ("windows", "macos", "linux").
pub fn apps(os: &str) -> &'static [App] {
    match os {
        "windows" => &[
            App::WinSettings,
            App::WinControlPanel,
            App::WinDeviceManager,
            App::Chrome,
            App::Edge,
            App::Firefox,
        ],
        "macos" => &[App::MacSystemSettings, App::Safari, App::Chrome, App::Edge, App::Firefox],
        _ => &[],
    }
}

/// An allowed app and the page of it to open ("" = its start page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub app: App,
    pub page: String,
}

/// How the GUI opens a target: a URI for the shell, or a program in System32 with its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    Uri(String),
    System32(&'static str, Vec<String>),
    /// A browser, at a URL (its settings page or the site), or None: Safari's Settings window (its app menu).
    Browser(App, Option<String>),
    /// Any other installed app, by its name (`App::Other`): the OS layer looks it up and refuses `refused_app`s.
    App(String),
}

/// The settings pages of a browser the model may open: site permissions by kind ("" = all of them).
pub const BROWSER_PAGES: &[&str] = &["", "camera", "microphone", "notifications", "popups", "location"];

/// A website the user named, as `site:<host>[/path]`: https only, no query, no credentials, no port.
static SITE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}(/[A-Za-z0-9._~/@-]{0,100})?$").expect("valid"));

static SETTINGS_PAGE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("valid"));
static APPLET: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^Microsoft\.[A-Za-z]{2,60}$").expect("valid"));
static PANE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^com\.apple\.[A-Za-z0-9.-]{1,80}(\?[A-Za-z0-9_]{1,60})?$").expect("valid")
});
/// Pages and applets that are the user's alone: sign-in, accounts, passwords, privacy and security, family, recovery.
static DENIED_PAGE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)sign-?in|signinoptions|yourinfo|account|otheruser|family|workplace|password|credential|userAccounts|parental|bitlocker|recovery|reset|developers|windowsdefender|security|privacy|touch-?id|appleid|icloud|wallet|users|login|screentime|backup")
        .expect("valid")
});

/// macOS Internet Accounts: the one accounts page Autoheal opens, to switch off what an account brings to this Mac
/// (an account deleted on its server leaves its calendar behind: owner's beta Mac 0.8.2, 2026-12-11) or delete the
/// account. There every change asks the user first and nothing is typed (`Target::confirms`, `driver::accounts_check`).
pub const INTERNET_ACCOUNTS: &str = "com.apple.Internet-Accounts-Settings.extension";

/// Internet Accounts' pane ids: macOS 13 to 26 (Sequoia 15 included), and the id of macOS 12 and before, which later
/// System Settings still open.
pub fn internet_accounts_pane(page: &str) -> bool {
    [INTERNET_ACCOUNTS, "com.apple.preferences.internetaccounts"].contains(&page)
}

/// Internet Accounts' own name (its window title and sidebar item) in every language Autoheal speaks.
static INTERNET_ACCOUNTS_NAME: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)internet ?accounts|internet-accounts|account internet|internetaccounts|уч[её]тные записи интернета").expect("valid")
});

/// Checks the app and page the model names (`os`: "windows", "macos", "linux").
pub fn target(os: &str, app: &str, page: Option<&str>) -> Result<Target, String> {
    let page = page.map(str::trim).unwrap_or("");
    if app == App::Other.name() {
        return other_target(os, page);
    }
    let page = page
        .strip_prefix("ms-settings:")
        .or_else(|| page.strip_prefix("x-apple.systempreferences:"))
        .unwrap_or(page)
        .to_string();
    let Some(app) = apps(os).iter().copied().find(|a| a.name() == app) else {
        let names: Vec<&str> = apps(os).iter().map(|a| a.name()).collect();
        return Err(if names.is_empty() {
            "Operating apps is not supported on this system yet.".into()
        } else {
            format!("Only these apps may be operated: {}.", names.join(", "))
        });
    };
    if app.browser() {
        return browser_target(app, &page);
    }
    let ok = match app {
        App::WinSettings => page.is_empty() || SETTINGS_PAGE.is_match(&page),
        App::WinControlPanel => page.is_empty() || APPLET.is_match(&page),
        App::WinDeviceManager => page.is_empty(),
        App::MacSystemSettings => page.is_empty() || PANE.is_match(&page),
        _ => false,
    };
    if !ok {
        return Err(format!(
            "\"{page}\" is not a page of {} Autoheal can open.",
            app.label()
        ));
    }
    if DENIED_PAGE.is_match(&page) && !(app == App::MacSystemSettings && internet_accounts_pane(&page)) {
        return Err(format!(
            "Autoheal does not operate {page}: passwords, accounts, privacy and security are the user's."
        ));
    }
    Ok(Target { app, page })
}

/// A browser's page: one of `BROWSER_PAGES`, or a site (`site:discord.com/app`, also given as an https URL).
fn browser_target(app: App, page: &str) -> Result<Target, String> {
    // The home router's own admin page (issue #41): its private address only, http allowed (routers rarely have https).
    if let Some(r) = page.strip_prefix("router:").or_else(|| page.strip_prefix("http://")).filter(|r| private_ip(r.split('/').next().unwrap_or(""))) {
        let r = r.trim_end_matches('/');
        if !ROUTER_PATH.is_match(r) {
            return Err(format!("\"{r}\" is not a router page Autoheal can open (router:<the gateway's address>/<path>)."));
        }
        return Ok(Target { app, page: format!("router:{r}") });
    }
    let site = page.strip_prefix("site:").or_else(|| page.strip_prefix("https://")).map(|s| s.trim_end_matches('/'));
    let page = match site {
        Some(s) => {
            let s = s.split_once('/').map_or(s.to_ascii_lowercase(), |(h, p)| format!("{}/{p}", h.to_ascii_lowercase()));
            if !SITE.is_match(&s) {
                return Err(format!("\"{s}\" is not a website Autoheal can open (a host name like discord.com, https only)."));
            }
            format!("site:{s}")
        }
        None if BROWSER_PAGES.contains(&page) => page.to_string(),
        None => return Err(format!("\"{page}\" is not a page of {} Autoheal can open: one of {}, or site:<the website the user named>.", app.label(), BROWSER_PAGES[1..].join(", "))),
    };
    Ok(Target { app, page })
}

/// A router page's address and path: an IPv4 address, then an optional path of URL-safe characters.
static ROUTER_PATH: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^\d{1,3}(\.\d{1,3}){3}(:\d{2,5})?(/[A-Za-z0-9._~/#?=&%-]{0,120})?$").expect("valid"));

/// A private IPv4 address (RFC 1918), where home routers answer; never a public host.
pub fn private_ip(host: &str) -> bool {
    let host = host.split(':').next().unwrap_or("");
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.is_private(),
        Err(_) => false,
    }
}

/// The router address of a router page (`router:192.168.0.1/wifi` -> 192.168.0.1).
pub fn router_host(page: &str) -> Option<&str> {
    page.strip_prefix("router:").map(|s| s.split(['/', ':']).next().unwrap_or(s))
}

/// Buttons on a router page Autoheal never presses: resetting or updating the router, its admin login and the
/// provider's settings are the user's (issue #41: restart, Wi-Fi channel and Wi-Fi password only).
pub fn router_denied(label: &str) -> bool {
    static DENIED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)factory|reset|firmware|upgrade|update|admin|port ?forward|dmz|dns|provider|isp|telephon|voip|sip|backup|restore|delete|remove",
            r"|fabbrica|ripristin|aggiorn|amministrat|inoltro|telefon|elimina|rimuovi",
            r"|werks|zurücksetz|aktualisier|weiterleitung|telefonie|sicherung|wiederherstell|lösch|entfern",
            r"|сброс|заводск|прошивк|обновлен|администрат|переадрес|телефон|удал",
        ))
        .expect("valid")
    });
    DENIED.is_match(label)
}

/// A router page's restart button: a change asked first (the internet drops for a few minutes).
pub fn router_restart(label: &str) -> bool {
    static R: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)restart|reboot|riavvi|neustart|neu starten|перезагру|перезапуск").expect("valid"));
    R.is_match(label)
}

/// A Refresh button (the router log reader may press it).
pub fn refresh(label: &str) -> bool {
    static R: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^\W*(refresh|reload|aggiorna|ricarica|aktualisieren|neu laden|обновить)\W*$").expect("valid"));
    R.is_match(label)
}

/// What the read-only router log reader never presses, even as a link: clearing the log, saving, logging out,
/// restarting, resetting or updating the router, starting a test.
pub fn read_only_denied(label: &str) -> bool {
    static R: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)clear|empty|erase|cancella|svuota|elimina|löschen|leeren|entfernen|очист|удал|sav|speicher|salva|сохран|apply|übernehmen|applica|применить|logout|log out|abmelden|esci|выход|start|avvia|ping|traceroute|factory|reset|firmware|upgrade|werks|zurücksetz|ripristin|fabbrica|сброс|прошивк").expect("valid")
    });
    (router_restart(label) || R.is_match(label)) && !refresh(label)
}

/// A router login page's button that logs in.
pub fn router_login_button(label: &str) -> bool {
    static R: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)^\W*(log ?in|sign ?in|ok|submit|continue|accedi|entra|anmelden|einloggen|weiter|войти|вход|продолжить)\W*$").expect("valid"));
    R.is_match(label)
}

/// The host of a site page (`site:discord.com/app` -> discord.com).
pub fn site_host(page: &str) -> Option<&str> {
    page.strip_prefix("site:").map(|s| s.split('/').next().unwrap_or(s))
}

/// The registrable part of a host, roughly: its last two labels (`web.whatsapp.com` -> whatsapp.com).
// shortcut: two labels, so `bbc.co.uk` gives `co.uk`; a public suffix list if a named site ever lives under one.
fn registrable(host: &str) -> String {
    let l: Vec<&str> = host.split('.').collect();
    l[l.len().saturating_sub(2)..].join(".")
}

/// The user's words name `host`: one of its labels (not www, app, web, the top-level domain) as a whole word, or the
/// host itself ("Discord im Browser" names discord.com, "Google Meet" names meet.google.com).
pub fn site_named(host: &str, said: &str) -> bool {
    let said = said.to_lowercase();
    let word = |w: &str| {
        said.match_indices(w).any(|(i, m)| {
            let before = said[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
            let after = said[i + m.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
            before && after
        })
    };
    let labels: Vec<&str> = host.split('.').collect();
    word(host) || labels[..labels.len().saturating_sub(1)].iter().any(|l| l.len() >= 3 && !["www", "app", "web", "com", "net", "org"].contains(l) && word(l))
}

/// Whether a browser at `url` is still where `t` sent it: the site's host (or one of its registrable domain), or the
/// browser's own settings for a settings page. Anything else is another site: not read, not operated.
pub fn on_target(url: &str, t: &Target) -> bool {
    let url = url.trim();
    // A router page: any page of that address, over http or https (a login redirects within it).
    if let Some(r) = router_host(&t.page) {
        let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")).unwrap_or("");
        return rest.split(['/', '?', '#', ':']).next() == Some(r);
    }
    match site_host(&t.page) {
        Some(site) => {
            let Some(rest) = url.strip_prefix("https://") else { return false };
            let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
            let host = host.rsplit_once('@').map_or(host.as_str(), |(_, h)| h).split(':').next().unwrap_or("").to_string();
            host == site || host.ends_with(&format!(".{}", registrable(site))) || host == registrable(site)
        }
        None => SETTINGS_URL.is_match(url),
    }
}

/// The browsers' own settings pages (Safari's are a window, with no URL).
static SETTINGS_URL: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)^((chrome|edge)://settings(/|$|\?|#)|about:preferences($|#|\?))").expect("valid"));

/// Browser settings pages that are the user's alone: passwords, autofill and payment, profiles, sync and accounts,
/// clearing data and resetting.
static DENIED_URL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(chrome|edge)://settings/(passwords|passkeys|autofill|payments|addresses|people|syncSetup|sync|manageProfile|profiles|personalinfo|wallet|signin|accounts?|clearBrowserData|resetProfileSettings|reset|importData)|^about:(logins|preferences#sync)|password|wallet")
        .expect("valid")
});

/// Selected tabs or rows of a web app that show payment, billing or passwords: not read.
static DENIED_WEB: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)password|passkey|payment|billing|subscription|wallet|gift inventory|credit card",
        r"|pagament|fatturazion|abbonament|portafoglio|carta di credito",
        r"|passwort|zahlung|abrechnung|abonnement|geldbörse|kreditkarte",
        r"|пароль|оплат|платеж|платёж|подписк|кошел|кредитн",
    ))
    .expect("valid")
});

/// Whether a browser window may be read. `url`: the page's address (None: Safari's Settings window, judged like a
/// settings app by its title and selected pane); `web`: a website's page (the site the user named), whose selected tab
/// must not be about payment, billing or passwords.
pub fn browser_page_allowed(url: Option<&str>, title: &str, selected: &[&str]) -> bool {
    match url {
        None => page_allowed(title, selected) && !selected.iter().any(|s| SAFARI_DENIED.is_match(s)) && !SAFARI_DENIED.is_match(title),
        Some(u) if DENIED_URL.is_match(u) => false,
        Some(u) if SETTINGS_URL.is_match(u) => true,
        Some(_) => !selected.iter().any(|s| DENIED_WEB.is_match(s)),
    }
}

/// Safari's Settings panes that are the user's besides `DENIED_SCREEN`'s: AutoFill and Profiles.
static SAFARI_DENIED: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)autofill|auto-fill|profil|automatisch ausfüllen|compilazione automatica|автозаполнен|профил").expect("valid"));

/// Controls a browser page never gets pressed for the user, in every language Autoheal speaks: sending, posting,
/// buying and paying, deleting, signing in or out, revealing hidden data, clearing data, resetting, calling, inviting,
/// reporting people. A word inside a longer label counts ("Send message", "Delete account").
static DENIED_CONTROL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(send|post|publish|share|tweet|reply|buy|purchase|order|checkout|check out|pay|subscribe|upgrade|donate|delete|deactivate|disable account|close account|log ?out|sign ?out|log ?in|sign ?in|sign ?up|register|reveal|show password|clear|reset|remove|report|invite|call|join|leave|unfriend|add friend|transfer|withdraw|install|download|sync|forget|erase|wipe|uninstall)\b",
        r"|\b(invia|inviare|pubblica|condividi|rispondi|acquista|compra|ordina|paga|abbonati|iscriviti|elimina|cancella|disattiva account|esci|disconnetti|accedi|registrati|rivela|mostra password|ripristina|rimuovi|segnala|invita|chiama|partecipa|unisciti|abbandona|installa|scarica|sincronizza)\b",
        r"|\b(senden|absenden|posten|veröffentlichen|teilen|antworten|kaufen|bestellen|bezahlen|abonnieren|löschen|deaktivieren sie (ihr|das) konto|abmelden|ausloggen|anmelden|einloggen|registrieren|aufdecken|passwort anzeigen|leeren|zurücksetzen|entfernen|melden|einladen|anrufen|beitreten|verlassen|installieren|herunterladen|synchronisieren)\b",
        r"|\b(отправить|опубликовать|поделиться|ответить|купить|заказать|оплатить|подписаться|удалить|деактивировать|выйти|войти|зарегистрироваться|показать пароль|очистить|сбросить|убрать|пожаловаться|пригласить|позвонить|присоединиться|покинуть|установить|скачать|синхронизировать)\b",
    ))
    .expect("valid")
});

/// A control a browser page may not have pressed (`DENIED_CONTROL`).
pub fn denied_control(label: &str) -> bool {
    DENIED_CONTROL.is_match(label)
}

/// A button whose press commits a choice (Allow, Block, Save, Done...): a change, asked first like a switch.
static COMMIT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)^\W*(allow|block|deny|ask|save|save changes|apply|ok|done|confirm|enable|disable|turn on|turn off|grant|accept|always allow",
        r"|consenti|blocca|nega|salva|applica|conferma|fatto|attiva|disattiva|accetta",
        r"|erlauben|zulassen|blockieren|ablehnen|speichern|übernehmen|bestätigen|fertig|aktivieren|deaktivieren|einschalten|ausschalten|akzeptieren",
        r"|разрешить|блокировать|запретить|сохранить|применить|подтвердить|готово|включить|выключить|принять)\W*$",
    ))
    .expect("valid")
});

/// A button that commits a choice (`COMMIT`).
pub fn commits(label: &str) -> bool {
    COMMIT.is_match(label)
}

/// The browser's own settings search box: the one field Autoheal types into in a browser.
pub fn search_field(label: &str) -> bool {
    static SEARCH: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)search|cerca|such|поиск|найти").expect("valid"));
    SEARCH.is_match(label)
}

/// The only privacy pages Autoheal operates: macOS Privacy & Security > Microphone or Camera (`device`: mic, camera),
/// and only through the driver's `grant` (one named app's switch, on, after the user's yes); never the model's `open`.
pub fn privacy_pane(device: &str) -> Option<Target> {
    let pane = match device {
        "mic" => "Privacy_Microphone",
        "camera" => "Privacy_Camera",
        _ => return None,
    };
    Some(Target { app: App::MacSystemSettings, page: format!("com.apple.preference.security?{pane}") })
}

/// macOS System Settings > Bluetooth, by the pane ids macOS has used (13+ first): the driver's `bluetooth_on` tries
/// them in order until one shows the power switch.
pub const BLUETOOTH_PANES: &[&str] = &["com.apple.BluetoothSettings", "com.apple.preferences.Bluetooth"];

/// An app's name as users write it: 1 to 60 characters, never a path, a URL, an option or shell characters.
pub fn valid_app_name(n: &str) -> bool {
    let n = n.trim();
    (1..=60).contains(&n.chars().count()) && !n.starts_with(['-', '.']) && !n.chars().any(|c| c.is_control() || "/\\:\"<>|*?[]`$%;&{}~".contains(c))
}

/// Any other installed app (`App::Other`) by the name the model gives: never one of the apps above under another name
/// (they keep their own rules), nor a `refused_app`.
fn other_target(os: &str, name: &str) -> Result<Target, String> {
    if !["windows", "macos"].contains(&os) {
        return Err("Operating apps is not supported on this system yet.".into());
    }
    let name = name.trim();
    if !valid_app_name(name) {
        return Err("Name one installed app as the user calls it (no paths, websites or commands).".into());
    }
    if let Some(a) = fixed_app(os, name) {
        return Err(format!("{name} is opened as app {} (its own rules).", a.name()));
    }
    if let Some(why) = refused_app(name) {
        return Err(why.into());
    }
    Ok(Target { app: App::Other, page: name.to_string() })
}

/// The settings apps and browsers above by the names users give them, in every language Autoheal speaks.
fn fixed_app(os: &str, name: &str) -> Option<App> {
    static FIXED: LazyLock<Vec<(regex::Regex, App)>> = LazyLock::new(|| {
        [
            (r"^(windows )?settings|^impostazioni|^einstellungen|^параметры|^настройки", App::WinSettings),
            (r"control panel|pannello di controllo|systemsteuerung|панель управления", App::WinControlPanel),
            (r"device manager|gestione dispositivi|geräte-manager|диспетчер устройств", App::WinDeviceManager),
            (r"system (settings|preferences)|impostazioni di sistema|preferenze di sistema|systemeinstellungen|системные (настройки|параметры)", App::MacSystemSettings),
            (r"^(settings|impostazioni|einstellungen|настройки)$", App::MacSystemSettings),
            (r"^safari$", App::Safari),
            (r"chrome$", App::Chrome),
            (r"^(microsoft )?edge$", App::Edge),
            (r"firefox$", App::Firefox),
        ]
        .into_iter()
        .map(|(r, a)| (regex::Regex::new(&format!("(?i){r}")).expect("valid"), a))
        .collect()
    });
    let n = name.trim();
    FIXED.iter().find(|(r, a)| r.is_match(n) && apps(os).contains(a)).map(|(_, a)| *a)
}

/// Apps Autoheal never operates, by name, bundle id (macOS) or program and app id (Windows), with the reason the
/// model gets: what they hold or do is the user's alone, or can't be undone.
pub fn refused_app(s: &str) -> Option<&'static str> {
    static REFUSED: LazyLock<Vec<(regex::Regex, &'static str)>> = LazyLock::new(|| {
        [
            (concat!(
                r"1password|bitwarden|lastpass|dashlane|keepass|keeper|nordpass|enpass|roboform|proton ?pass|passwor|passwört|kennw|парол",
                r"|keychain|portachiavi|schlüsselbund|связк\w* ключей|credential|credenzial|anmeldeinformation|учетн\w* данн|учётн\w* данн",
                r"|authenticator|\bauthy\b"),
             "Autoheal never operates password managers, keychains or credential stores: passwords are the user's."),
            (concat!(
                r"\bbank|\bbanca|\bbanco\b|sparkasse|volksbank|raiffeisen|unicredit|intesa|revolut|\bn26\b|paypal|venmo|cash app|\bwise\b|satispay|postepay|bancoposta",
                r"|wallet|portafoglio|geldbörse|кошел|сбер|тинькофф|т-банк|coinbase|binance|kraken|crypto|bitcoin|ledger live|trezor|exodus|metamask|electrum",
                r"|robinhood|etoro|trading|degiro|trade republic|\bpay\b|quicken|moneymoney|finanzguru"),
             "Autoheal never operates banking, payment, wallet or trading apps: money is the user's."),
            (concat!(
                r"terminal|\biterm|\bwarp\b|ghostty|alacritty|\bkitty\b|wezterm|\bhyper\b|powershell|\bpwsh|\bcmd\b|command prompt|prompt dei comandi|eingabeaufforderung|командн\w* строк",
                r"|\bbash\b|\bzsh\b|\bwsl\b|\bubuntu\b|mintty|putty|conhost|script editor|editor di script|skripteditor|редактор скриптов|automator|\bshortcuts\b|comandi rapidi|kurzbefehle|быстрые команды",
                r"|regedit|registry|registro di sistema|registrierungs|реестр|disk utility|utility disco|festplattendienstprogramm|дисков\w* утилит|disk management|gestione disco|datenträgerverwaltung|управление дисками",
                r"|task scheduler|utilità di pianificazione|aufgabenplanung|планировщик|group policy|gpedit|criteri di gruppo|gruppenrichtlinie|групповой политик|^services$|^servizi$|^dienste$|^службы$|\bmmc\b|installer|programma di installazione|installationsprogramm|установщик"),
             "Autoheal never operates terminals, shells or system tools that run commands, change disks or install software."),
            (concat!(
                r"defender|windows security|sicurezza di windows|windows-sicherheit|безопасность windows|sechealth|antivirus|anti-virus|антивирус|norton|mcafee|avast|\bavg\b|kaspersky|касперск",
                r"|bitdefender|\beset\b|malwarebytes|sophos|trend micro|avira|webroot|f-secure|g data|little snitch|\blulu\b|firewall|брандмауэр"),
             "Autoheal never operates security software: switching protection off is the user's decision."),
            (concat!(
                r"teamviewer|anydesk|rustdesk|remote desktop|desktop remoto|remotedesktop|удаленн\w* рабоч|удалённ\w* рабоч|quick assist|assistenza rapida|remotehilfe|быстр\w* помощ",
                r"|remote access|logmein|splashtop|\bvnc\b|parsec|screen sharing|condivisione schermo|bildschirmfreigabe|supremo|ultraviewer|screenconnect"),
             "Autoheal never operates remote-access apps: letting someone into this computer is the user's decision."),
            (concat!(
                r"task manager|gestione attività|task-manager|диспетчер задач|taskmgr|activity monitor|monitoraggio attività|aktivitätsanzeige|мониторинг системы",
                r"|file explorer|esplora file|datei-explorer|проводник|\bexplorer\b|^finder$|com\.apple\.finder|autoheal"),
             "Autoheal doesn't operate this app: close_app closes apps, and a file manager's windows are the user's files."),
            (r"\bbrave\b|\bopera\b|vivaldi|\barc\b|chromium|tor browser|duckduckgo|yandex|browser|navigator|safari|chrome|\bedge\b|firefox",
             "Websites open only in Safari, Chrome, Edge or Firefox, under the browser rules."),
        ]
        .into_iter()
        .map(|(r, why)| (regex::Regex::new(&format!("(?i){r}")).expect("valid"), why))
        .collect()
    });
    REFUSED.iter().find(|(r, _)| r.is_match(s)).map(|(_, why)| *why)
}

fn norm(s: &str) -> String {
    let s = s.trim().to_lowercase();
    s.strip_suffix(".exe").or(s.strip_suffix(".app")).unwrap_or(&s).trim().to_string()
}

/// The app whose names (`apps`: an id and the names it shows, localized ones too) fit `want` best: one named exactly
/// that, else one whose name starts with it, else one with it as a whole word ("teams" is Microsoft Teams); the
/// shortest name wins a tie (Spotify over "Spotify Uninstaller"). None: no installed app has that name.
pub fn best_app<'a>(apps: &'a [(String, Vec<String>)], want: &str) -> Option<&'a str> {
    let w = norm(want);
    if w.is_empty() {
        return None;
    }
    let word = regex::Regex::new(&format!(r"(^|\W){}($|\W)", regex::escape(&w))).ok()?;
    let rank = |n: &str| {
        let n = norm(n);
        if n == w { Some(0) } else if n.starts_with(&w) { Some(1) } else if word.is_match(&n) { Some(2) } else { None }
    };
    apps.iter()
        .filter_map(|(id, names)| names.iter().filter_map(|n| rank(n).map(|r| (r, n.chars().count()))).min().map(|k| (k, id.as_str())))
        .min_by_key(|(k, _)| *k)
        .map(|(_, id)| id)
}

/// Words of an app's name that say which app it is (not "Microsoft", "app", "for"...), folded.
fn name_words(name: &str) -> Vec<String> {
    const GENERIC: &[&str] = &["app", "apps", "the", "for", "and", "microsoft", "apple", "google", "desktop", "mac", "macos", "windows", "pro", "beta", "work", "school", "free", "lite"];
    crate::outline::fold(name).split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3 && !GENERIC.contains(w)).map(String::from).collect()
}

/// The user's words name the app `name` ("App Store", "Microsoft Teams"): one of its words that says which app it is,
/// as a whole word, or the whole name ("Teams" names Microsoft Teams; "the app" names nothing).
pub fn app_named(name: &str, said: &str) -> bool {
    let said = crate::outline::fold(said);
    let has = |w: &str| {
        said.match_indices(w).any(|(i, m)| {
            let before = said[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
            let after = said[i + m.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
            before && after
        })
    };
    let whole = crate::outline::fold(name);
    (!whole.is_empty() && has(&whole)) || name_words(name).iter().any(|w| has(w))
}

/// Whether a Windows top-level window is the app `name` opened as (`App::Other`): its program's name (`exe`, lowercase)
/// or its title says that app. Never a browser, the shell, a system host or a refused app's window.
pub fn window_of(name: &str, exe: &str, title: &str) -> bool {
    const NEVER: &[&str] = &["explorer.exe", "chrome.exe", "msedge.exe", "firefox.exe", "systemsettings.exe", "mmc.exe", "control.exe", "rundll32.exe", "taskmgr.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "windowsterminal.exe", "conhost.exe", "shellexperiencehost.exe", "searchhost.exe", "startmenuexperiencehost.exe", "textinputhost.exe", "lockapp.exe", "consent.exe"];
    if exe.is_empty() || NEVER.contains(&exe) || refused_app(exe).is_some() {
        return false;
    }
    let stem = norm(exe);
    let words = name_words(name);
    let in_exe = words.iter().any(|w| stem.split(|c: char| !c.is_alphanumeric()).any(|s| s == w));
    // The title says which app only when the program doesn't: then a refused app's title is refused. The program's own
    // window titled after a document is its window whatever the document is called (the Windows re-run:
    // Notepad restored "autoheal-report-….txt - Notepad", never found, and a second Notepad window started).
    let by_title = app_named(name, title) && refused_app(title).is_none();
    // A frame host shows any packaged app: only its title says which.
    if exe == "applicationframehost.exe" { by_title } else { in_exe || by_title }
}

/// Buttons of an app that buy or pay: never pressed (a price, Buy, Subscribe...), in every language Autoheal speaks.
static PURCHASE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(buy|purchase|pay|checkout|check out|order|subscribe|upgrade|donate|free trial|start trial|in-app)\b|[$€£₽]\s?\d|\d\s?[$€£₽]",
        r"|\b(acquista|compra|paga|ordina|abbonati|prova gratuita)\b|\b(kaufen|bestellen|bezahlen|abonnieren|jetzt kaufen|kostenlos testen)\b|купить|оплатить|заказать|подписаться|пробн\w* период",
    ))
    .expect("valid")
});

/// A control of an app (`App::Other`) that buys or pays: never pressed.
pub fn purchase(label: &str) -> bool {
    PURCHASE.is_match(label)
}

/// A control of an app (`App::Other`) whose press can't be taken back or reaches others: sending, posting, deleting,
/// signing in or out, installing or removing, calling, clearing, resetting (`DENIED_CONTROL`'s words, App Store's Get).
/// Asked first, by name.
pub fn sensitive(label: &str) -> bool {
    static MORE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^\W*(get|ottieni|laden|загрузить)\W*$|\b(move to (the )?(trash|bin)|discard|archive|block|sposta nel cestino|archivia|blocca|in den papierkorb|archivieren|blockieren|в корзину|архивировать|заблокировать)\b").expect("valid")
    });
    DENIED_CONTROL.is_match(label) || MORE.is_match(label)
}

/// Whether a window of an app (`App::Other`) may be read: not about passwords, accounts, privacy or security
/// (`page_allowed`), and its selected page not about payment, billing or passwords.
pub fn other_page_allowed(title: &str, selected: &[&str]) -> bool {
    page_allowed(title, selected) && !selected.iter().any(|s| DENIED_WEB.is_match(s))
}

impl Target {
    /// What the user calls the target: an app's own name for `App::Other`.
    pub fn label(&self) -> &str {
        if self.app == App::Other { &self.page } else { self.app.label() }
    }

    /// Every change on it asks the user first (`needs_confirm`): a browser, and macOS Internet Accounts.
    pub fn confirms(&self) -> bool {
        self.app.browser() || (self.app == App::MacSystemSettings && internet_accounts_pane(&self.page))
    }

    pub fn launch(&self) -> Launch {
        match self.app {
            App::WinSettings => Launch::Uri(format!("ms-settings:{}", self.page)),
            App::WinControlPanel if self.page.is_empty() => Launch::System32("control.exe", vec![]),
            App::WinControlPanel => {
                Launch::System32("control.exe", vec!["/name".into(), self.page.clone()])
            }
            App::WinDeviceManager => Launch::System32("mmc.exe", vec!["devmgmt.msc".into()]),
            App::MacSystemSettings if self.page.is_empty() => {
                Launch::Uri("x-apple.systempreferences:".into())
            }
            App::MacSystemSettings => {
                Launch::Uri(format!("x-apple.systempreferences:{}", self.page))
            }
            App::Safari | App::Chrome | App::Edge | App::Firefox => Launch::Browser(self.app, self.url()),
            App::Other => Launch::App(self.page.clone()),
        }
    }

    /// A browser target's URL: the site, or the browser's settings page for that kind of permission; None for
    /// Safari's settings (a window, opened from its menu) and for the other apps.
    pub fn url(&self) -> Option<String> {
        if let Some(s) = self.page.strip_prefix("site:") {
            return Some(format!("https://{s}"));
        }
        if let Some(r) = self.page.strip_prefix("router:") {
            return Some(format!("http://{r}"));
        }
        let kind = if self.page.is_empty() { String::new() } else { format!("/{}", self.page) };
        match self.app {
            App::Chrome => Some(format!("chrome://settings/content{kind}")),
            App::Edge => Some(format!("edge://settings/content{kind}")),
            App::Firefox => Some("about:preferences#privacy".into()),
            _ => None,
        }
    }
}

/// Window titles and selected pages that are the user's alone, in every language Autoheal speaks.
static DENIED_SCREEN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)password|passkey|sign-in options|accounts?\b|privacy|security|touch id|face id|apple (id|account)|icloud|family|users & groups|login password",
        r"|password|accesso|account|privacy|sicurezza|famiglia|utenti e gruppi",
        r"|kennw|passw|anmeld|konto|konten|datenschutz|sicherheit|famil|benutzer",
        r"|пароль|учетн|учётн|конфиденциальн|безопасн|семейн|пользовател",
    ))
    .expect("valid")
});

/// Whether a window may be read: `title` and the names of its selected page/sidebar items say it is not about
/// passwords, accounts, privacy or security.
pub fn page_allowed(title: &str, selected: &[&str]) -> bool {
    !DENIED_SCREEN.is_match(title) && !selected.iter().any(|s| DENIED_SCREEN.is_match(s))
}

/// The words of macOS's authorization prompt in every language Autoheal speaks, as Apple's own strings say them
/// (macOS 26's Security, SecurityAgent, coreautha and LocalAuthenticationUI tables): the title ("… is trying to unlock
/// system settings.", the older "… wants to make changes."), the line under it ("Touch ID or enter your password to
/// allow this.", "Enter your password…", "Enter an administrator's name and password…"), and Use Password…. Never
/// the sidebar's "Touch ID & Password".
static AUTH_TEXT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)is trying to unlock|wants to make changes|password to allow this|^use password\s*(…|\.\.\.)?$",
        r"|sta tentando di sbloccare|vuole apportare (delle )?modifiche|password( di| da)?( amministratore)? per consentire l.azione|^usa password\s*(…|\.\.\.)?$",
        r"|versucht, .{0,80}zu entsperren|möchte änderungen vornehmen|passwort ein, um dies zu erlauben|^passwort verwenden\s*(…|\.\.\.)?$",
        r"|пытается снять защиту|хочет внести изменения|чтобы разрешить это действие|^использовать пароль\s*(…|\.\.\.)?$",
    ))
    .expect("valid")
});

/// The button that answers an authorization prompt's password field (Apple's "Unlock" and "Modify Settings"; German
/// has two words for Unlock).
static UNLOCK: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(unlock|modify settings|sblocca|modifica impostazioni|schutz aufheben|entsperren|einstellung verändern|снять защиту|изменить настройки)$").expect("valid")
});

/// `tree` shows an authorization prompt (macOS asking for Touch ID or the user's password to allow a change, as a
/// sheet of the app's window on macOS 26): never read or operated, it is the user's to approve (owner's Mac 0.8.4: the
/// Wi-Fi Details' OK brought one up and the model pressed its buttons). Its words are one sign; the wording never has
/// to match: a sheet or dialog that names Touch ID (never translated), or a password field with an Unlock button,
/// is one too (and `mac::auth_window` sees the prompt's own window, whatever it says).
pub fn auth_prompt(tree: &crate::outline::Node) -> bool {
    fn dialog(n: &crate::outline::Node) -> bool {
        matches!(n.hint.as_str(), "AXSheet" | "AXDialog" | "AXSystemDialog")
    }
    fn walk(n: &crate::outline::Node, in_dialog: bool, secret: &mut bool, unlock: &mut bool) -> bool {
        let in_dialog = in_dialog || dialog(n);
        *secret |= n.secret;
        *unlock |= n.role == crate::outline::Role::Button && UNLOCK.is_match(n.name.trim());
        let says = |t: &str| AUTH_TEXT.is_match(t.trim()) || (in_dialog && t.to_lowercase().contains("touch id"));
        says(&n.name) || n.value.as_deref().is_some_and(says) || n.children.iter().any(|c| walk(c, in_dialog, secret, unlock))
    }
    let (mut secret, mut unlock) = (false, false);
    walk(tree, false, &mut secret, &mut unlock) || (secret && unlock)
}

/// `page_allowed` for a window opened as `t`: on Internet Accounts its own name doesn't count (an account's page about
/// passwords, iCloud or the Apple Account still does).
pub fn page_allowed_on(t: Option<&Target>, title: &str, selected: &[&str]) -> bool {
    if !t.is_some_and(Target::confirms) || t.is_some_and(|t| t.app.browser()) {
        return page_allowed(title, selected);
    }
    let bare = |s: &str| INTERNET_ACCOUNTS_NAME.replace_all(s, "").into_owned();
    let sel: Vec<String> = selected.iter().map(|s| bare(s)).collect();
    page_allowed(&bare(title), &sel.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Internet Accounts' own name ("Internet Accounts", "Account Internet"): a window title that names no account.
pub fn internet_accounts_name(s: &str) -> bool {
    INTERNET_ACCOUNTS_NAME.is_match(s)
}

/// Controls of Internet Accounts never pressed: adding an account, signing in or out, passwords.
static ACCOUNT_DENIED: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(add (other )?account|sign ?in|log ?in|sign ?out|log ?out|password|passkey|reset)\b",
        r"|\b(aggiungi (altro )?account|accedi|esci|password|reimposta)\b",
        r"|\b(account hinzufügen|accounts? hinzufügen|anmelden|abmelden|passwort|zurücksetzen)\b",
        r"|добавить уч|войти|выйти|пароль|сбросить",
    ))
    .expect("valid")
});

/// A control Internet Accounts may not have pressed (`ACCOUNT_DENIED`).
pub fn account_denied(label: &str) -> bool {
    ACCOUNT_DENIED.is_match(label)
}

/// A button that deletes or removes (Delete Account…): a change, asked first.
pub fn deletes(label: &str) -> bool {
    static DELETE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(delete|remove|elimina|rimuovi|löschen|entfernen)\b|удалить").expect("valid")
    });
    DELETE.is_match(label)
}

/// Controls that undo the user's own setup, never part of a fix (issue #58: a takeover of Teams pressed its Sign out):
/// (kind, the control's label, the user's words asking for exactly that), in the languages Autoheal speaks. The first
/// kind that matches a label is its kind, so "Delete account" is an account's removal, not a plain delete.
// shortcut: labels seen in apps and settings and close variants; add a row when an app names one otherwise.
static DESTRUCTIVE: LazyLock<Vec<(&str, regex::Regex, regex::Regex)>> = LazyLock::new(|| {
    [
        (
            "remove_account",
            r"\b(delete|remove|close|deactivate) (this |your |my |the )?account\b|\b(elimina|rimuovi|chiudi|disattiva) (l'|l’|il tuo |questo |il )?account\b|\b(konto|account) (löschen|entfernen|schließen|deaktivieren)\b|\b(удалить|убрать) (аккаунт|учетную запись|учётную запись)",
            r"(delete|remove|close|deactivate|get rid of).{0,30}account|(elimin|rimuov|cancell|chiud|togli).{0,30}account|(konto|account).{0,30}(lösch|entfern|schließ)|(lösch|entfern).{0,30}(konto|account)|(удал|убер|убра).{0,30}(аккаунт|учетн|учётн)",
        ),
        (
            "switch_account",
            r"\b(switch|change) (account|accounts|user)\b|\bcambia (account|utente)\b|\b(konto|account|benutzer) wechseln\b|\b(сменить|переключить) (аккаунт|учетную запись|учётную запись|пользователя)",
            r"(switch|change).{0,20}(account|user)|cambia.{0,20}(account|utente)|(konto|account|benutzer).{0,20}wechs|wechs.{0,20}(konto|account|benutzer)|(смен|переключ).{0,30}(аккаунт|учетн|учётн|пользоват)",
        ),
        (
            "sign_out",
            r"\b(sign|log)[ -]?(out|off)\b|^\W*esci\W*$|\besci (da|dall)|\bdisconnetti (l'|l’|il tuo |questo )?account\b|\b(abmelden|ausloggen|abmeldung)\b|\bвыйти\b|^\W*выход\W*$|\bвыход из\b",
            r"(sign|log)(ging)?[ -]?(me )?(out|off)|logout|\besci (da|dall)|\buscire (da|dall)|disconnett\w* .{0,20}account|disconnettimi|abmeld|auslogg|выйти из|выход из (аккаунт|учетн|учётн|систем|профил)|разлогин",
        ),
        (
            "factory_reset",
            r"\bfactory\b|\berase all\b|\bfabbrica\b|\bwerkseinstellung|\bзаводск",
            r"factory|erase all|fabbrica|werkseinstell|заводск",
        ),
        (
            "reset",
            r"^\W*reset( now| all)?\W*$|\breset (this |the )?(pc|computer|mac|device|app|settings|all settings|everything)\b|^\W*reimposta( ora| tutto)?\W*$|\breimposta (il |questo |l'|l’|le )?(pc|computer|mac|dispositivo|app|impostazioni)\b|^\W*(jetzt )?zurücksetzen\W*$|\b(diesen pc|pc|computer|mac|gerät|app|einstellungen|alle einstellungen|alles) zurücksetzen\b|^\W*сбросить\W*$|^\W*сброс\W*$|\bсбросить (настройки|все|всё|приложение|компьютер|пк|этот компьютер)\b",
            r"reset|reimpost|zurücksetz|сброс|сбрасыв",
        ),
        ("uninstall", r"\buninstall|\bdisinstall|\bdeinstall", r"uninstall|remove.{0,20}app|disinstall|deinstall|(удал|снес).{0,20}(приложен|программ)"),
        (
            "forget_all",
            r"\b(forget|unpair) all\b|\bremove all devices\b|\bdimentica tutt|\brimuovi tutti i dispositivi\b|\balle (geräte )?(vergessen|entfernen|entkoppeln)\b|\bзабыть все\b",
            r"forget|unpair|dimentic|disaccoppi|vergess|entkoppl|забы|отвяз|(удал).{0,20}устройств",
        ),
        ("delete", r"\b(delete|erase|wipe)\b|\belimina\b|\blösche?n?\b|\b(удалить|стереть)\b", r"delete|erase|wipe|remove|get rid of|elimin|cancell|rimuov|lösch|entfern|удал|стер"),
    ]
    .into_iter()
    .map(|(k, l, w)| (k, regex::Regex::new(&format!("(?i){l}")).expect("valid"), regex::Regex::new(&format!("(?i){w}")).expect("valid")))
    .collect()
});

/// The kind of destructive action (`DESTRUCTIVE`) a control's label is, if any. `other`: in another app, where a plain
/// "Disconnetti" is Teams' Italian Sign out (in Settings it disconnects a Bluetooth device: no account involved).
pub fn destructive(label: &str, other: bool) -> Option<&'static str> {
    if other && label.trim().trim_end_matches(['…', '.']).eq_ignore_ascii_case("disconnetti") {
        return Some("sign_out");
    }
    DESTRUCTIVE.iter().find(|(_, l, _)| l.is_match(label)).map(|(k, _, _)| *k)
}

/// The destructive kinds the user's own words (`said`) ask for: only those may be pressed, and still after the yes.
pub fn asked_destructive(said: &str) -> Vec<&'static str> {
    DESTRUCTIVE.iter().filter(|(_, _, w)| w.is_match(said)).map(|(k, _, _)| *k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// macOS's authorization prompt (macOS 26's sheet in System Settings, en/it; the older password dialog) is
    /// recognized; Settings' own "Touch ID & Password" and a Wi-Fi password field with Join are not it.
    #[test]
    fn auth_prompts() {
        use crate::outline::{Node, Role};
        let n = |role: Role, name: &str| Node { role, name: name.into(), ..Node::default() };
        let w = |c: Vec<Node>| Node { role: Role::Window, name: "Wi-Fi".into(), children: c, ..Node::default() };
        let sheet = |c: Vec<Node>| Node { role: Role::Container, hint: "AXSheet".into(), children: c, ..Node::default() };
        // Apple's own strings (macOS 26 tables), en/it/de/ru, with the app's name filled in.
        for texts in [
            vec![n(Role::Text, "Network is trying to unlock system settings."), n(Role::Text, "Touch ID or enter your password to allow this."), n(Role::Button, "Use Password…"), n(Role::Button, "Cancel")],
            vec![n(Role::Text, "Rete sta tentando di sbloccare le impostazioni di sistema.")],
            vec![n(Role::Text, "Usa Touch ID o inserisci la password per consentire l’azione.")],
            vec![n(Role::Text, "Inserisci un nome e una password di amministratore per consentire l’azione.")],
            vec![n(Role::Button, "Usa password…")],
            vec![n(Role::Text, "„Netzwerk“ versucht, die Systemeinstellungen zu entsperren.")],
            vec![n(Role::Text, "Gib dein Passwort ein, um dies zu erlauben.")],
            vec![n(Role::Button, "Passwort verwenden\u{a0}…")],
            vec![n(Role::Text, "Приложение «Сеть» пытается снять защиту с системных настроек.")],
            vec![n(Role::Text, "Чтобы разрешить это действие, используйте Touch ID или введите пароль.")],
            vec![n(Role::Button, "Использовать пароль…")],
            vec![n(Role::Button, "Use Password…")],
            vec![n(Role::Text, "System Settings wants to make changes.")],
            vec![n(Role::Text, "„Systemeinstellungen“ möchte Änderungen vornehmen.")],
            vec![n(Role::TextField, "User Name"), Node { secret: true, ..n(Role::TextField, "Password") }, n(Role::Button, "Unlock")],
            vec![Node { secret: true, ..n(Role::TextField, "Пароль") }, n(Role::Button, "Снять защиту")],
            vec![Node { secret: true, ..n(Role::TextField, "Passwort") }, n(Role::Button, "Schutz aufheben")],
            // Words Autoheal has no table for: a sheet that names Touch ID is the prompt all the same.
            vec![sheet(vec![n(Role::Text, "Réseau essaie de déverrouiller Réglages Système."), n(Role::Text, "Touch ID ou saisissez votre mot de passe.")])],
        ] {
            assert!(auth_prompt(&w(texts.clone())), "{:?}", texts.iter().map(|t| &t.name).collect::<Vec<_>>());
        }
        assert!(!auth_prompt(&w(vec![n(Role::ListItem, "Touch ID & Password"), n(Role::Toggle, "Low Data Mode")])));
        assert!(!auth_prompt(&w(vec![n(Role::Text, "Use Touch ID to unlock your Mac"), n(Role::Toggle, "Use Touch ID for purchases")])), "the Touch ID page itself");
        assert!(!auth_prompt(&w(vec![Node { secret: true, ..n(Role::TextField, "Password") }, n(Role::Button, "Join")])));
        assert!(!auth_prompt(&w(vec![sheet(vec![n(Role::Toggle, "Low Data Mode"), n(Role::Button, "OK")])])), "the Details sheet");
    }

    #[test]
    fn allowlist() {
        let t = target("windows", "settings", Some("colors")).unwrap();
        assert_eq!(t.launch(), Launch::Uri("ms-settings:colors".into()));
        assert_eq!(
            target(
                "windows",
                "settings",
                Some("ms-settings:personalization-colors")
            )
            .unwrap()
            .page,
            "personalization-colors"
        );
        assert_eq!(
            target("windows", "settings", None).unwrap().launch(),
            Launch::Uri("ms-settings:".into())
        );
        assert_eq!(
            target("windows", "control_panel", Some("Microsoft.Sound"))
                .unwrap()
                .launch(),
            Launch::System32(
                "control.exe",
                vec!["/name".into(), "Microsoft.Sound".into()]
            )
        );
        assert_eq!(
            target("windows", "device_manager", None).unwrap().launch(),
            Launch::System32("mmc.exe", vec!["devmgmt.msc".into()])
        );
        assert_eq!(
            target(
                "macos",
                "system_settings",
                Some("com.apple.Appearance-Settings.extension")
            )
            .unwrap()
            .launch(),
            Launch::Uri("x-apple.systempreferences:com.apple.Appearance-Settings.extension".into())
        );
        // Anything else is refused: other apps, other OSes, pages that could run something, the user's own pages.
        for (os, app, page) in [
            ("windows", "notepad", None),
            ("windows", "system_settings", None),
            ("macos", "settings", None),
            ("linux", "settings", None),
            ("windows", "settings", Some("colors & calc")),
            ("windows", "settings", Some("signinoptions")),
            ("windows", "settings", Some("emailandaccounts")),
            ("windows", "settings", Some("privacy-webcam")),
            ("windows", "settings", Some("windowsdefender")),
            ("windows", "control_panel", Some("Microsoft.UserAccounts")),
            (
                "windows",
                "control_panel",
                Some("Microsoft.CredentialManager"),
            ),
            ("windows", "control_panel", Some("..\\cmd.exe")),
            ("windows", "control_panel", Some("Microsoft.Sound /page x")),
            ("windows", "device_manager", Some("x")),
            (
                "macos",
                "system_settings",
                Some("com.apple.preference.security?Privacy_Accessibility"),
            ),
            (
                "macos",
                "system_settings",
                Some("com.apple.settings.PrivacySecurity.extension"),
            ),
            (
                "macos",
                "system_settings",
                Some("com.apple.Users-Groups-Settings.extension"),
            ),
            (
                "macos",
                "system_settings",
                Some("file:///Applications/Calculator.app"),
            ),
            (
                "macos",
                "system_settings",
                Some("com.apple.x;open -a Terminal"),
            ),
        ] {
            assert!(target(os, app, page).is_err(), "{os} {app} {page:?}");
        }
    }

    /// Browsers: their settings pages by kind, and one website as `site:`; nothing else, no other scheme.
    #[test]
    fn router_targets() {
        let t = target("windows", "chrome", Some("router:192.168.0.1/wifi")).unwrap();
        assert_eq!((t.page.as_str(), t.url().as_deref()), ("router:192.168.0.1/wifi", Some("http://192.168.0.1/wifi")));
        assert_eq!(target("macos", "safari", Some("http://10.0.0.138")).unwrap().page, "router:10.0.0.138");
        assert!(target("macos", "safari", Some("router:8.8.8.8")).is_err(), "a public address is no router");
        assert!(target("macos", "safari", Some("router:example.com")).is_err());
        assert!(on_target("http://192.168.0.1/login.html?x=1", &t) && on_target("https://192.168.0.1:8443/", &t));
        assert!(!on_target("http://192.168.0.10/", &t) && !on_target("https://example.com/192.168.0.1", &t));
        assert_eq!(router_host("router:192.168.0.1/wifi"), Some("192.168.0.1"));
        assert!(router_denied("Factory reset") && router_denied("Werkseinstellungen") && router_denied("Firmware-Update"));
        assert!(!router_denied("Restart") && !router_denied("Neustart") && !router_denied("Channel") && !router_denied("Apply"));
    }

    #[test]
    fn browser_targets() {
        let t = target("windows", "chrome", Some("camera")).unwrap();
        assert_eq!(t.launch(), Launch::Browser(App::Chrome, Some("chrome://settings/content/camera".into())));
        assert_eq!(target("windows", "edge", None).unwrap().url().as_deref(), Some("edge://settings/content"));
        assert_eq!(target("macos", "firefox", Some("microphone")).unwrap().url().as_deref(), Some("about:preferences#privacy"));
        assert_eq!(target("macos", "safari", Some("")).unwrap().launch(), Launch::Browser(App::Safari, None));
        let d = target("macos", "safari", Some("site:Discord.com/app")).unwrap();
        assert_eq!((d.page.as_str(), d.url().as_deref()), ("site:discord.com/app", Some("https://discord.com/app")));
        assert_eq!(target("windows", "chrome", Some("https://meet.google.com/")).unwrap().page, "site:meet.google.com");
        for (os, app, page) in [
            ("windows", "safari", None),
            ("linux", "chrome", None),
            ("windows", "chrome", Some("passwords")),
            ("windows", "chrome", Some("chrome://settings/passwords")),
            ("windows", "chrome", Some("site:javascript:alert(1)")),
            ("windows", "chrome", Some("site:discord.com?x=1")),
            ("windows", "chrome", Some("site:user:pw@discord.com")),
            ("windows", "chrome", Some("site:discord.com:8080")),
            ("windows", "edge", Some("site:-flag.com")),
            ("macos", "safari", Some("file:///etc/passwd")),
            ("macos", "safari", Some("site:localhost")),
            ("macos", "safari", Some("site:discord.com/a b")),
        ] {
            assert!(target(os, app, page).is_err(), "{os} {app} {page:?}");
        }
    }

    #[test]
    fn sites_the_user_named() {
        assert!(site_named("discord.com", "macos erlaubt discord die Kamera nicht"));
        assert!(site_named("meet.google.com", "nobody sees me in Google Meet"));
        assert!(site_named("web.whatsapp.com", "WhatsApp web has no sound"));
        assert!(site_named("teams.microsoft.com", "la videocamera non va su Teams"));
        assert!(!site_named("discordapp.com", "my camera"));
        assert!(!site_named("evil.com", "discord doesn't hear me"));
        assert!(!site_named("app.com", "the app doesn't work"), "www, app, web and the domain ending name nothing");
        assert!(!site_named("discord.com", "discordia"), "whole words only");
        let t = target("macos", "safari", Some("site:discord.com/app")).unwrap();
        for (url, ok) in [
            ("https://discord.com/channels/@me", true),
            ("https://canary.discord.com/app", true),
            ("http://discord.com/app", false),
            ("https://discord.com.evil.io/", false),
            ("https://evil.io/?u=https://discord.com", false),
            ("https://user@evil.io/", false),
            ("https://support.google.com/", false),
        ] {
            assert_eq!(on_target(url, &t), ok, "{url}");
        }
        let s = target("windows", "chrome", Some("camera")).unwrap();
        assert!(on_target("chrome://settings/content/camera", &s) && on_target("edge://settings/content", &s));
        assert!(!on_target("chrome://history", &s) && !on_target("https://discord.com", &s));
    }

    /// Browser pages that are the user's: passwords, payment, profiles, sync, clearing data; Safari's panes by title.
    #[test]
    fn browser_pages_of_the_user_are_not_read() {
        assert!(browser_page_allowed(Some("chrome://settings/content/camera"), "Settings", &[]));
        assert!(browser_page_allowed(Some("edge://settings/content/siteDetails?site=https://meet.google.com"), "Settings", &["Privacy and security"]), "site permissions sit under privacy");
        assert!(browser_page_allowed(Some("https://discord.com/channels/@me"), "Discord", &["Voice & Video", "My Account"]));
        assert!(browser_page_allowed(None, "Websites", &[]));
        for (url, title, sel) in [
            (Some("chrome://settings/passwords"), "Settings", ""),
            (Some("chrome://settings/payments"), "Settings", ""),
            (Some("edge://settings/profiles"), "Settings", ""),
            (Some("chrome://settings/clearBrowserData"), "Settings", ""),
            (Some("about:logins"), "Passwords", ""),
            (Some("about:preferences#sync"), "Settings", ""),
            (Some("https://discord.com/channels/@me"), "Discord", "Billing"),
            (Some("https://discord.com/channels/@me"), "Discord", "Abonnements"),
            (None, "Passwörter", ""),
            (None, "Automatisch ausfüllen", ""),
            (None, "AutoFill", ""),
            (None, "Datenschutz", ""),
            (None, "Profile", ""),
        ] {
            assert!(!browser_page_allowed(url, title, &[sel]), "{url:?} {title} {sel}");
        }
    }

    /// Never pressed in a browser, in every language: sending, posting, buying, deleting, signing in or out...; a
    /// choice like Allow or Block is a change asked first, not refused.
    #[test]
    fn denied_and_commit_controls() {
        for l in ["Send", "Send message", "Post", "Buy Nitro", "Subscribe", "Delete Account", "Log Out", "Sign in", "Reveal", "Clear browsing data", "Reset permissions", "Remove", "Join Voice", "Start a call", "Invia", "Elimina account", "Esci", "Senden", "Konto löschen", "Abmelden", "Zurücksetzen", "Entfernen", "Отправить", "Удалить аккаунт", "Выйти", "Купить"] {
            assert!(denied_control(l), "{l}");
        }
        for l in ["Camera", "Voice & Video", "Allow", "Block", "Erlauben", "Blockieren", "Test Video", "User Settings", "Websites", "Kamera", "Pop-Up-Fenster", "Notifications", "Mitteilungen", "Downloads", "Calls"] {
            assert!(!denied_control(l), "{l}");
        }
        for l in ["Allow", "Block", "Save changes", "Done", "Consenti", "Erlauben", "Speichern", "Разрешить"] {
            assert!(commits(l), "{l}");
        }
        for l in ["User Settings", "Voice & Video", "Camera", "Back", "Allow notifications from sites"] {
            assert!(!commits(l), "{l}");
        }
        assert!(search_field("Search settings") && search_field("Einstellungen durchsuchen") && search_field("Поиск настроек"));
        assert!(!search_field("Message #general"));
    }

    /// Issue #58: signing out, switching or removing accounts, deleting, resetting, uninstalling and forgetting every
    /// device are destructive in en/it/de/ru, by kind; look-alikes (Reset zoom, Sign-in options, Disconnect) are not;
    /// the user's own words unlock only the kind they ask for.
    #[test]
    fn destructive_controls() {
        for (l, k) in [
            ("Sign out", "sign_out"), ("Log Out", "sign_out"), ("Logout", "sign_out"), ("Log off", "sign_out"), ("Sign-out", "sign_out"),
            ("Esci", "sign_out"), ("Esci dall'account", "sign_out"), ("Abmelden", "sign_out"), ("Выйти", "sign_out"), ("Выйти из аккаунта", "sign_out"), ("Выход", "sign_out"),
            ("Switch account", "switch_account"), ("Cambia account", "switch_account"), ("Konto wechseln", "switch_account"), ("Сменить аккаунт", "switch_account"),
            ("Delete account", "remove_account"), ("Remove account", "remove_account"), ("Elimina account", "remove_account"), ("Rimuovi account", "remove_account"),
            ("Konto entfernen", "remove_account"), ("Konto löschen", "remove_account"), ("Удалить аккаунт", "remove_account"), ("Удалить учётную запись", "remove_account"),
            ("Delete", "delete"), ("Delete all chats", "delete"), ("Erase", "delete"), ("Elimina", "delete"), ("Löschen", "delete"), ("Удалить", "delete"),
            ("Reset", "reset"), ("Reset this PC", "reset"), ("Reset app", "reset"), ("Reset settings", "reset"), ("Reimposta", "reset"), ("Reimposta il PC", "reset"),
            ("Zurücksetzen", "reset"), ("Diesen PC zurücksetzen", "reset"), ("Сбросить", "reset"), ("Сбросить настройки", "reset"),
            ("Factory reset", "factory_reset"), ("Erase All Content and Settings…", "factory_reset"), ("Ripristina dati di fabbrica", "factory_reset"), ("Auf Werkseinstellungen zurücksetzen", "factory_reset"), ("Сброс до заводских настроек", "factory_reset"),
            ("Uninstall", "uninstall"), ("Disinstalla", "uninstall"), ("Deinstallieren", "uninstall"),
            ("Forget all devices", "forget_all"), ("Unpair all", "forget_all"), ("Dimentica tutti i dispositivi", "forget_all"), ("Alle Geräte entfernen", "forget_all"), ("Забыть все", "forget_all"),
        ] {
            assert_eq!(destructive(l, false), Some(k), "{l}");
        }
        for l in [
            "Reset zoom", "Reset to default", "Zoom zurücksetzen", "Сбросить масштаб", "Sign-in options", "Sign in", "Accedi", "Anmeldeoptionen", "Войти", "Disconnect",
            "Disconnetti", "Settings and more", "Play sound for incoming calls and notifications", "Notifications and activity", "Remove device", "Rimuovi dispositivo",
            "Gerät entfernen", "Forget This Device…", "Restore defaults", "Ripristina", "Clear cache", "Log in", "Catalog", "Blog", "Exit",
        ] {
            assert_eq!(destructive(l, false), None, "{l}");
        }
        assert_eq!(destructive("Disconnetti", true), Some("sign_out"));
        assert_eq!(destructive("Esci da schermo intero", false), Some("sign_out"), "a full-screen Esci is refused too: harmless");
        assert!(asked_destructive("Teams makes a sound for every chat message, turn that off").is_empty());
        assert!(asked_destructive("Teams fa un suono a ogni messaggio in chat, disattivalo").is_empty());
        assert!(asked_destructive("Teams macht bei jeder Nachricht einen Ton, schalten Sie das aus").is_empty());
        assert!(asked_destructive("Teams пищит при каждом сообщении в чате, выключи это").is_empty());
        assert!(asked_destructive("non ho accesso a internet, il wifi si disconnette").is_empty());
        assert!(asked_destructive("нет выхода в интернет").is_empty());
        assert_eq!(asked_destructive("sign me out of Teams"), ["sign_out"]);
        assert_eq!(asked_destructive("esci da Teams"), ["sign_out"]);
        assert_eq!(asked_destructive("Bitte melden Sie mich in Teams ab"), Vec::<&str>::new(), "a split verb is not read: no unlock");
        assert_eq!(asked_destructive("Teams abmelden"), ["sign_out"]);
        assert_eq!(asked_destructive("выйди... выйти из Teams"), ["sign_out"]);
        let a = asked_destructive("delete my Skype account");
        assert!(a.contains(&"remove_account") && a.contains(&"delete") && !a.contains(&"sign_out"), "{a:?}");
        assert_eq!(asked_destructive("reset Teams"), ["reset"]);
    }

    /// macOS Internet Accounts (owner's beta Mac 0.8.2): the one accounts page opened, every change on it asked first;
    /// its own name doesn't deny its window, an account's password, iCloud or Apple Account page still does; adding an
    /// account, signing in or out and passwords are never pressed there, Delete Account is a change.
    #[test]
    fn internet_accounts() {
        let t = target("macos", "system_settings", Some(INTERNET_ACCOUNTS)).unwrap();
        assert!(t.confirms() && !target("macos", "system_settings", Some("com.apple.Appearance-Settings.extension")).unwrap().confirms());
        assert!(target("macos", "system_settings", Some("com.apple.Users-Groups-Settings.extension")).is_err());
        for (title, sel) in [("Internet Accounts", "Internet Accounts"), ("Account Internet", "Account Internet"), ("Internetaccounts", ""), ("Учётные записи интернета", ""), ("example", "Internet Accounts"), ("Google", "")] {
            assert!(page_allowed_on(Some(&t), title, &[sel]), "{title} {sel}");
        }
        for title in ["iCloud", "Apple Account", "Password", "Passwörter"] {
            assert!(!page_allowed_on(Some(&t), title, &["Internet Accounts"]), "{title}");
        }
        for l in ["Add Account…", "Add Other Account…", "Sign In…", "Sign Out", "Password", "Aggiungi account…", "Accedi", "Account hinzufügen…", "Anmelden", "Добавить учётную запись", "Войти"] {
            assert!(account_denied(l), "{l}");
        }
        for l in ["Calendars", "Calendari", "Mail", "Delete Account…", "Elimina account…", "Account löschen…", "Удалить учётную запись…", "example"] {
            assert!(!account_denied(l), "{l}");
        }
        assert!(deletes("Delete Account…") && deletes("Elimina account…") && deletes("Account löschen…") && deletes("Удалить учётную запись…") && !deletes("Calendars"));
    }

    #[test]
    fn screens_of_the_user_are_not_read() {
        assert!(page_allowed("Settings", &["Personalization"]));
        assert!(page_allowed("Appearance", &[]));
        for (title, sel) in [
            ("Settings", "Accounts"),
            ("Privacy & Security", ""),
            ("Impostazioni", "Account"),
            ("Einstellungen", "Konten"),
            ("Параметры", "Учётные записи"),
            ("Datenschutz & Sicherheit", ""),
            ("Touch ID & Password", ""),
        ] {
            assert!(!page_allowed(title, &[sel]), "{title} {sel}");
        }
    }

    /// Any other app the request is about, by its name; the classes never operated, in every language Autoheal speaks,
    /// by name, bundle id or program; the settings apps and browsers keep their own rules.
    #[test]
    fn any_app_and_the_refused_ones() {
        for (os, name) in [("macos", "App Store"), ("windows", "Discord"), ("windows", "Microsoft Teams (work or school)"), ("macos", "Mail"), ("macos", "Rechner"), ("windows", "Spotify")] {
            let t = target(os, "app", Some(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((t.app, t.page.as_str(), t.label(), t.launch()), (App::Other, name, name, Launch::App(name.into())));
            assert!(!t.confirms());
        }
        for (name, class) in [
            ("1Password 7", "password"), ("Bitwarden", "password"), ("KeePassXC", "password"), ("Passwords", "password"), ("Passwörter", "password"), ("Пароли", "password"),
            ("Keychain Access", "password"), ("Accesso Portachiavi", "password"), ("Schlüsselbundverwaltung", "password"), ("com.apple.keychainaccess", "password"), ("Credential Manager", "password"), ("Microsoft Authenticator", "password"),
            ("PayPal", "money"), ("Revolut", "money"), ("Intesa Sanpaolo Mobile", "money"), ("Sparkasse", "money"), ("Ledger Live", "money"), ("Wallet", "money"), ("Сбербанк Онлайн", "money"),
            ("Terminal", "shell"), ("com.apple.Terminal", "shell"), ("iTerm", "shell"), ("Windows PowerShell", "shell"), ("Prompt dei comandi", "shell"), ("Eingabeaufforderung", "shell"), ("Registry Editor", "shell"), ("regedit.exe", "shell"), ("Disk Utility", "shell"), ("Festplattendienstprogramm", "shell"), ("Script Editor", "shell"), ("Shortcuts", "shell"), ("Ubuntu", "shell"), ("Installer", "shell"),
            ("Windows Security", "security"), ("Sicurezza di Windows", "security"), ("Norton 360", "security"), ("Malwarebytes", "security"), ("Kaspersky", "security"), ("Little Snitch", "security"), ("msmpeng.exe Defender", "security"),
            ("TeamViewer", "remote"), ("AnyDesk", "remote"), ("Remote Desktop Connection", "remote"), ("Quick Assist", "remote"), ("Assistenza rapida", "remote"),
            ("Task Manager", "system"), ("Activity Monitor", "system"), ("Monitoraggio Attività", "system"), ("Finder", "system"), ("File Explorer", "system"), ("Autoheal", "system"),
            ("Brave Browser", "browser"), ("Opera", "browser"), ("Vivaldi", "browser"), ("Arc", "browser"),
        ] {
            let why = refused_app(name).unwrap_or_else(|| panic!("{name} ({class}) is not refused"));
            assert!(target("macos", "app", Some(name)).is_err() && target("windows", "app", Some(name)).is_err(), "{name}");
            let word = match class { "password" => "password", "money" => "money", "shell" => "terminals", "security" => "security", "remote" => "remote", "system" => "close_app", _ => "browser rules" };
            assert!(why.contains(word), "{name}: {why}");
        }
        for name in ["App Store", "Discord", "Microsoft Teams", "Spotify", "Zoom", "Mail", "Outlook", "Slack", "Steam", "VLC", "Notes", "Photos", "Calendar", "Microsoft Store", "OneDrive", "Dropbox", "Signal", "WhatsApp", "Telegram"] {
            assert_eq!(refused_app(name), None, "{name}");
        }
        // The settings apps and browsers by their names: their own app, never another app's rules.
        for (os, name, app) in [("macos", "System Settings", "system_settings"), ("macos", "Impostazioni di Sistema", "system_settings"), ("macos", "Settings", "system_settings"), ("windows", "Settings", "settings"), ("windows", "Pannello di controllo", "control_panel"), ("windows", "Google Chrome", "chrome"), ("macos", "Safari", "safari"), ("windows", "Microsoft Edge", "edge")] {
            let e = target(os, "app", Some(name)).unwrap_err();
            assert!(e.contains(&format!("app {app}")), "{name}: {e}");
        }
        assert!(target("windows", "app", Some("Safari")).is_err(), "no Safari on Windows, and never as another app");
        for bad in ["", "../x", "/Applications/Calculator.app", "a;b", "-a", "x".repeat(61).as_str(), "C:\\Windows\\cmd.exe"] {
            assert!(target("macos", "app", Some(bad)).is_err(), "{bad}");
        }
        assert!(target("linux", "app", Some("Discord")).is_err());
    }

    /// The user's words name the app: a word of its name that says which app, or the whole name; never "the app".
    #[test]
    fn apps_the_user_named() {
        assert!(app_named("App Store", "puoi controllarmi perche non funziona l´app store"));
        assert!(app_named("Microsoft Teams", "turn off the Teams notification sounds"));
        assert!(app_named("Microsoft Teams", "ich möchte, dass teams leiser ist"));
        assert!(app_named("Discord", "Discord пищит при каждом сообщении"));
        assert!(!app_named("Discord", "discordia"));
        assert!(!app_named("App Store", "the app doesn't work"));
        assert!(!app_named("Microsoft Teams", "microsoft word is slow"));
        assert!(!app_named("1Password", "my password"));
    }

    /// A Windows window is the app's by its program or title, never a browser's, the shell's or a refused app's.
    #[test]
    fn windows_of_an_app() {
        for (name, exe, title) in [("Discord", "discord.exe", "#general - Discord"), ("Microsoft Teams", "ms-teams.exe", "Chat | Microsoft Teams"), ("Microsoft Store", "applicationframehost.exe", "Microsoft Store"), ("Spotify", "spotify.exe", "Spotify Premium"), ("Notepad", "notepad.exe", "autoheal-report-2026-01-01T00-00-00Z-0000.txt - Notepad"), ("Notepad", "notepad.exe", "file explorer tips.txt - Notepad")] {
            assert!(window_of(name, exe, title), "{name} {exe} {title}");
        }
        for (name, exe, title) in [("Discord", "msedge.exe", "Discord | Login"), ("Discord", "explorer.exe", "Discord"), ("Discord", "applicationframehost.exe", "Calculator"), ("Spotify", "notepad.exe", "Untitled - Notepad"), ("Discord", "keepassxc.exe", "Discord - KeePassXC"), ("Discord", "", "Discord"), ("KeePass", "applicationframehost.exe", "KeePass")] {
            assert!(!window_of(name, exe, title), "{name} {exe} {title}");
        }
    }

    /// In another app: buying is never pressed; sending, deleting, signing in or out, installing ask first; its own
    /// switches, pages and updates are neither.
    #[test]
    fn any_app_controls() {
        for l in ["Buy", "Get Nitro $9.99", "4,99 €", "Subscribe", "Upgrade to Premium", "Acquista", "Jetzt kaufen", "Купить", "Free Trial"] {
            assert!(purchase(l), "{l}");
        }
        for l in ["Send", "Delete Message", "Log Out", "Sign in", "Uninstall", "Install", "GET", "Download", "Move to Trash", "Elimina", "Esci", "Abmelden", "Löschen", "Удалить", "Отправить", "Archive", "Block"] {
            assert!(sensitive(l) && !purchase(l), "{l}");
        }
        for l in ["Update", "Update All", "Aggiorna tutto", "Alle aktualisieren", "Обновить все", "Notifications", "Message sounds", "Voice & Video", "Back", "Settings", "Updates", "Allow"] {
            assert!(!sensitive(l) && !purchase(l), "{l}");
        }
        assert!(other_page_allowed("Discord", &["Notifications"]));
        for sel in ["Billing", "Subscriptions", "My Account", "Privacy & Safety", "Passwords"] {
            assert!(!other_page_allowed("Discord", &[sel]), "{sel}");
        }
    }
}
