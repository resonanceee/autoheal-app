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

impl Target {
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
        }
    }

    /// A browser target's URL: the site, or the browser's settings page for that kind of permission; None for
    /// Safari's settings (a window, opened from its menu) and for the other apps.
    pub fn url(&self) -> Option<String> {
        if let Some(s) = self.page.strip_prefix("site:") {
            return Some(format!("https://{s}"));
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
