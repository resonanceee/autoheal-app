//! The apps Autoheal may operate in milestone 1, and the pages of them it may open: Windows Settings (`ms-settings:`
//! pages), Control Panel applets (canonical names) and Device Manager; macOS System Settings
//! (`x-apple.systempreferences:` panes). Anything else is refused. Pages about passwords, accounts, privacy and
//! security are refused too, and a window showing one is never read (`page_allowed`): those are the user's.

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
}

impl App {
    /// The name the agent and the model use.
    pub fn name(self) -> &'static str {
        match self {
            App::WinSettings => "settings",
            App::WinControlPanel => "control_panel",
            App::WinDeviceManager => "device_manager",
            App::MacSystemSettings => "system_settings",
        }
    }

    /// What the user calls it (the question and the report).
    pub fn label(self) -> &'static str {
        match self {
            App::WinSettings => "Settings",
            App::WinControlPanel => "Control Panel",
            App::WinDeviceManager => "Device Manager",
            App::MacSystemSettings => "System Settings",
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
        ],
        "macos" => &[App::MacSystemSettings],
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
}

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
    let ok = match app {
        App::WinSettings => page.is_empty() || SETTINGS_PAGE.is_match(&page),
        App::WinControlPanel => page.is_empty() || APPLET.is_match(&page),
        App::WinDeviceManager => page.is_empty(),
        App::MacSystemSettings => page.is_empty() || PANE.is_match(&page),
    };
    if !ok {
        return Err(format!(
            "\"{page}\" is not a page of {} Autoheal can open.",
            app.label()
        ));
    }
    if DENIED_PAGE.is_match(&page) {
        return Err(format!(
            "Autoheal does not operate {page}: passwords, accounts, privacy and security are the user's."
        ));
    }
    Ok(Target { app, page })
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
