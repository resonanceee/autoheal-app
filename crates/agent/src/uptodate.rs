//! "Is my computer up to date?" (issue #51, phase 1): read-only, rules first. The machine reads the facts (the OS
//! version, BIOS/UEFI version and date with the board or model, the key drivers on Windows, Secure Boot and the TPM,
//! the maker's update tool when it is installed, fwupd on Linux); `judge` gives each item its verdict (ok, old,
//! unsupported, info, unknown) from the dated lifecycle tables below, and says where the update comes from. Nothing
//! here installs, flashes or changes anything.
//!
//! The BIOS item is information only, never a warning (Dr. Windows forum discussion, 16 Dec 2026): a BIOS update is
//! worth it only for a specific reason, so the line gives the version, its date and the maker's page that lists what
//! each version fixes, and never says to update. It is shown only when the user asks, never in a background scan.
//!
//! Like `updates`, this file is what every OS shares and tests run anywhere: the readers' parsers, the tables, the
//! rule and the answer. Reading the system is the machine's (win.rs, linux.rs, macos.rs; sim.rs from a scenario).

use crate::repair::Exec;
use crate::updates;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const TOOL: &str = "check_uptodate";
/// The answer's category (History's label: the app's `categories.uptodate`).
pub const CATEGORY: &str = "uptodate";

pub const OK: &str = "uptodate.ok";
pub const OLD: &str = "uptodate.old";
pub const UNSUPPORTED: &str = "uptodate.unsupported";
pub const UNKNOWN: &str = "uptodate.unknown";

/// What the machine read. Empty strings and None: not read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// windows, macos or linux.
    pub os: String,
    /// Windows: "Microsoft Windows 11 Pro"; macOS: "macOS"; Linux: os-release's ID (ubuntu, debian...).
    pub os_name: String,
    /// Windows: its DisplayVersion (24H2); macOS: 26.1; Linux: os-release's VERSION_ID (22.04, 12).
    pub version: String,
    /// Windows' build number (26100): what decides the feature version.
    pub build: Option<u64>,
    /// Windows' EditionID (Core, Professional, Enterprise, Education...).
    pub edition: String,
    /// Windows 10: an Extended Security Updates licence is active.
    pub esu: Option<bool>,
    pub maker: String,
    pub model: String,
    /// Lenovo keeps the model's name here (Win32_ComputerSystemProduct.Version: "ThinkPad T14 Gen 2i").
    pub model_name: String,
    pub board_maker: String,
    pub board: String,
    pub bios_version: String,
    /// YYYY-MM-DD.
    pub bios_date: String,
    /// A Mac's firmware version.
    pub firmware: String,
    pub drivers: Vec<Driver>,
    pub secure_boot: Option<bool>,
    /// "2.0", "1.2"; "" none present; None not read.
    pub tpm: Option<String>,
    /// The maker's update tools whose program is installed (`OEM_TOOLS`' names).
    pub oem_tools: Vec<String>,
    /// fwupd's firmware updates (device: version); None: no fwupd.
    pub fwupd: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Driver {
    /// display, network or audio.
    pub kind: String,
    pub name: String,
    pub provider: String,
    pub version: String,
    /// YYYY-MM-DD.
    pub date: String,
    pub inf: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Ok,
    /// Still supported, but not for long (`SOON_DAYS`), or a device on a basic Windows driver.
    Old,
    Unsupported,
    /// Facts only (the BIOS, drivers, Secure Boot): never a warning.
    Info,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Item {
    /// os, bios, firmware, driver, security.
    pub item: &'static str,
    pub verdict: Verdict,
    /// One or two plain sentences (English; the user's language on the way out).
    pub line: String,
    /// Where its update comes from, one sentence; empty: nothing to say.
    #[serde(rename = "where", skip_serializing_if = "String::is_empty")]
    pub source: String,
}

/// An OS version this close to its end of security updates is `Old`.
pub const SOON_DAYS: u64 = 90;

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// (month name, year) of a date that starts YYYY-MM.
fn month_year(date: &str) -> Option<(&'static str, String)> {
    let y = date.get(..4).filter(|y| y.parse::<u32>().is_ok_and(|y| y >= 1980))?;
    let m: usize = date.get(5..7)?.parse().ok()?;
    Some((*MONTHS.get(m.checked_sub(1)?)?, y.to_string()))
}

// ---- lifecycle tables ----
// Dates are the last day of security updates. Check them again when a new version ships.

/// Windows 10 (every edition but LTSC; 22H2, build 19045, the last version): end of support. Extended Security Updates
/// go on: for consumers until 12 October 2027 (https://www.microsoft.com/en-us/windows/end-of-support), for
/// businesses up to three years (https://learn.microsoft.com/en-us/windows/whats-new/extended-security-updates).
/// Source (checked 2026-12-16): https://learn.microsoft.com/en-us/lifecycle/products/windows-10-home-and-pro
const WIN10_END: &str = "2025-10-14";
const WIN10_ESU_CONSUMER_END: &str = "2027-10-12";

/// Windows 11 feature versions by their exact build: (build, version, Home and Pro end, Enterprise and Education end),
/// the last Patch Tuesday with security updates. A build not here (an Insider build) gets no verdict.
/// Sources (checked 2026-12-16): https://learn.microsoft.com/en-us/lifecycle/products/windows-11-home-and-pro ,
/// https://learn.microsoft.com/en-us/lifecycle/products/windows-11-enterprise-and-education , builds and dates:
/// https://learn.microsoft.com/en-us/windows/release-health/windows11-release-information
const WIN11: &[(u64, &str, &str, &str)] = &[
    (22000, "21H2", "2023-10-10", "2024-10-08"),
    (22621, "22H2", "2024-10-08", "2025-10-14"),
    (22631, "23H2", "2025-11-11", "2026-11-10"),
    (26100, "24H2", "2026-10-13", "2027-10-12"),
    (26200, "25H2", "2027-10-12", "2028-10-10"),
    (26300, "26H2", "2028-10-10", "2029-10-09"),
    // Only on devices that came with it (early 2026), not offered as an update.
    (28000, "26H1", "2028-03-14", "2029-03-13"),
];

/// macOS majors and names. Apple publishes no end dates; in practice it ships security updates for the newest macOS
/// and the two before it (14 December 2026: 27.3, Tahoe 26.7.4, Sequoia 15.8.4; Sonoma's last was 14.8.9 in August).
/// Source (checked 2026-12-16): https://support.apple.com/en-us/100100
// shortcut: a macOS newer than this table counts as the newest; add each new major when it ships.
const MACOS: &[(u32, &str)] = &[(11, "Big Sur"), (12, "Monterey"), (13, "Ventura"), (14, "Sonoma"), (15, "Sequoia"), (26, "Tahoe"), (27, "Golden Gate")];
/// How many majors before the newest still get security updates.
const MACOS_KEPT: usize = 2;

/// Ubuntu releases: (version, end of standard security updates, end of Ubuntu Pro/ESM; "" for interim releases).
/// Canonical gives months: the last day of that month here.
/// Sources (checked 2026-12-16): https://ubuntu.com/about/release-cycle ; interim releases no longer listed there:
/// https://documentation.ubuntu.com/release-notes/24.10/ (and 25.04, 25.10)
const UBUNTU: &[(&str, &str, &str)] = &[
    ("20.04", "2025-05-31", "2030-05-31"),
    ("22.04", "2027-05-31", "2032-05-31"),
    ("24.04", "2029-05-31", "2034-05-31"),
    ("24.10", "2025-07-31", ""),
    ("25.04", "2026-01-31", ""),
    ("25.10", "2026-07-31", ""),
    ("26.04", "2031-05-31", "2036-05-31"),
    ("26.10", "2027-07-31", ""),
];

/// Debian majors: (version, end of regular security support, end of LTS).
/// Sources (checked 2026-12-16): https://www.debian.org/releases/ , https://www.debian.org/releases/bookworm/ ,
/// https://wiki.debian.org/LTS
const DEBIAN: &[(&str, &str, &str)] = &[("10", "2022-09-10", "2024-06-30"), ("11", "2024-08-14", "2026-08-31"), ("12", "2026-07-11", "2028-06-30"), ("13", "2028-08-09", "2030-06-30")];

// ---- where updates come from ----

/// The makers' update tools, by a program each installs (an installed program, not a leftover registry entry):
/// (name, maker key, paths with wildcards).
pub const OEM_TOOLS: &[(&str, &str, &[&str])] = &[
    ("Lenovo Vantage", "lenovo", &[r"C:\Program Files\WindowsApps\E046963F.LenovoCompanion_*\*.exe", r"C:\Program Files\WindowsApps\E046963F.LenovoSettingsforEnterprise_*\*.exe"]),
    ("Lenovo System Update", "lenovo", &[r"C:\Program Files (x86)\Lenovo\System Update\tvsu.exe"]),
    ("Dell Command Update", "dell", &[r"C:\Program Files\Dell\CommandUpdate\dcu-cli.exe", r"C:\Program Files (x86)\Dell\CommandUpdate\dcu-cli.exe"]),
    ("Dell SupportAssist", "dell", &[r"C:\Program Files\Dell\SupportAssistAgent\bin\SupportAssist*.exe"]),
    ("HP Support Assistant", "hp", &[r"C:\Program Files (x86)\HP\HP Support Framework\HPSF.exe"]),
    ("MSI Center", "msi", &[r"C:\Program Files\WindowsApps\9426MICRO-STARINTERNATION.MSICenter_*\*.exe", r"C:\Program Files (x86)\MSI\MSI Center\*.exe"]),
    ("MyASUS", "asus", &[r"C:\Program Files\WindowsApps\B9ECED6F.ASUSPCAssistant_*\*.exe"]),
    ("Armoury Crate", "asus", &[r"C:\Program Files\WindowsApps\B9ECED6F.ArmouryCrate_*\*.exe"]),
];

/// Makers' support pages, where each BIOS version and what it fixes is listed: (key, name, page). The key is matched
/// in the system's or the board's maker.
const MAKERS: &[(&str, &str, &str)] = &[
    ("lenovo", "Lenovo", "https://pcsupport.lenovo.com"),
    ("dell", "Dell", "https://www.dell.com/support/home"),
    ("alienware", "Dell", "https://www.dell.com/support/home"),
    ("hp", "HP", "https://support.hp.com/drivers"),
    ("hewlett", "HP", "https://support.hp.com/drivers"),
    ("asus", "ASUS", "https://www.asus.com/support/download-center/"),
    ("micro-star", "MSI", "https://www.msi.com/support/download"),
    ("msi", "MSI", "https://www.msi.com/support/download"),
    ("gigabyte", "Gigabyte", "https://www.gigabyte.com/Support"),
    ("asrock", "ASRock", "https://www.asrock.com/support/index.asp"),
    ("acer", "Acer", "https://www.acer.com/support"),
    ("microsoft", "Microsoft", "https://www.microsoft.com/surface/support"),
];

/// Text a maker leaves in place of a name.
fn placeholder(s: &str) -> bool {
    let l = s.trim().to_lowercase();
    l.is_empty() || ["to be filled", "system product name", "system manufacturer", "default string", "o.e.m", "not applicable", "not specified", "none", "x.x", "base board product name"].iter().any(|p| l.contains(p))
}

/// (key, name, page) of the maker: the system's, else the board's.
fn maker(f: &Facts) -> Option<(&'static str, &'static str, &'static str)> {
    let find = |m: &str| {
        let l = m.to_lowercase();
        MAKERS.iter().copied().find(|(k, _, _)| if *k == "hp" || *k == "msi" { l.split(|c: char| !c.is_alphanumeric()).any(|w| w == *k) } else { l.contains(k) })
    };
    [&f.maker, &f.board_maker].into_iter().filter(|m| !placeholder(m)).find_map(|m| find(m))
}

/// The computer's model as its maker names it, or the board's for a self-built PC.
pub fn model(f: &Facts) -> String {
    let short = |m: &str| maker(f).map(|(_, n, _)| n.to_string()).unwrap_or_else(|| m.split_whitespace().next().unwrap_or("").to_string());
    // "Alienware x15" from Alienware stays as it is; "XPS 13 9310" from "Dell Inc." becomes "Dell XPS 13 9310".
    let named = |m: &str, name: &str| [short(m), m.split_whitespace().next().unwrap_or("").to_string()].iter().any(|p| !p.is_empty() && name.to_lowercase().starts_with(&p.to_lowercase()));
    let with = |m: &str, name: &str| if named(m, name) { name.trim().to_string() } else { format!("{} {}", short(m), name.trim()) };
    if f.maker.to_lowercase().contains("lenovo") && !placeholder(&f.model_name) {
        return with(&f.maker, &f.model_name);
    }
    if !placeholder(&f.maker) && !placeholder(&f.model) {
        return with(&f.maker, &f.model);
    }
    if !placeholder(&f.board) {
        let m = if placeholder(&f.board_maker) { "" } else { f.board_maker.as_str() };
        return if m.is_empty() { f.board.trim().to_string() } else { with(m, &f.board) };
    }
    String::new()
}

// ---- the rule ----

fn os_line(os: &str, end: &str, today: u64) -> Item {
    let Some((month, year)) = month_year(end) else { return unknown_os(os) };
    let left = updates::day(end).and_then(|d| d.checked_sub(today));
    let (verdict, line) = match left {
        None => (Verdict::Unsupported, format!("{os} no longer gets security updates: they ended in {month} {year}.")),
        Some(d) if d <= SOON_DAYS => (Verdict::Old, format!("{os} gets security updates only until {month} {year}.")),
        Some(_) => (Verdict::Ok, format!("{os} gets security updates until {month} {year}.")),
    };
    Item { item: "os", verdict, line, source: String::new() }
}

fn unknown_os(os: &str) -> Item {
    Item { item: "os", verdict: Verdict::Unknown, line: format!("Autoheal has no end date for {os}."), source: String::new() }
}

/// The OS's support status on `today` (days since 1970).
pub fn os_item(f: &Facts, today: u64) -> Item {
    let mut it = match f.os.as_str() {
        "windows" => {
            let Some(build) = f.build else { return unknown_os("this Windows") };
            // LTSC editions (EnterpriseS, IoTEnterpriseS) have their own, longer dates.
            if f.edition.to_lowercase().ends_with("enterprises") {
                return unknown_os("this Windows LTSC edition");
            }
            if build < 22000 {
                let mut it = os_line("Windows 10", WIN10_END, today);
                if f.esu == Some(true) && it.verdict == Verdict::Unsupported {
                    it = Item { item: "os", verdict: Verdict::Old, line: "Windows 10 gets security updates only through Extended Security Updates.".into(), source: String::new() };
                }
                let esu_open = updates::day(WIN10_ESU_CONSUMER_END).is_some_and(|d| d > today) && f.esu != Some(true);
                it.source = match month_year(WIN10_ESU_CONSUMER_END).filter(|_| esu_open) {
                    Some((m, y)) => format!("Windows Update offers Windows 11 for free if this PC can run it, or Extended Security Updates until {m} {y}."),
                    None => "Windows Update offers Windows 11 for free if this PC can run it.".into(),
                };
                return it;
            }
            let Some((_, v, home, ent)) = WIN11.iter().find(|(b, ..)| build == *b) else { return unknown_os("this Windows 11 version") };
            let enterprise = ["enterprise", "education", "iot"].iter().any(|e| f.edition.to_lowercase().contains(e));
            let mut it = os_line(&format!("Windows 11 {v}"), if enterprise { ent } else { home }, today);
            if it.verdict != Verdict::Ok {
                it.source = "Windows Update installs the newer version for free.".into();
            }
            it
        }
        "macos" => {
            let major: Option<u32> = f.version.split('.').next().and_then(|m| m.parse().ok());
            let Some(major) = major else { return unknown_os("this macOS") };
            let name = MACOS.iter().find(|(m, _)| *m == major).map(|(_, n)| format!("macOS {n} {}", f.version)).unwrap_or_else(|| format!("macOS {}", f.version));
            let kept = MACOS.iter().rev().nth(MACOS_KEPT).map(|(m, _)| *m).unwrap_or(0);
            if major >= kept {
                Item { item: "os", verdict: Verdict::Ok, line: format!("{name} still gets security updates."), source: String::new() }
            } else {
                Item { item: "os", verdict: Verdict::Unsupported, line: format!("{name} no longer gets security updates."), source: "Software Update shows whether this Mac can get a newer macOS.".into() }
            }
        }
        "linux" => match f.os_name.as_str() {
            "ubuntu" => {
                let os = format!("Ubuntu {}", f.version);
                let Some((_, end, esm)) = UBUNTU.iter().find(|(v, ..)| *v == f.version) else { return unknown_os(&os) };
                let mut it = os_line(&os, end, today);
                if it.verdict != Verdict::Ok {
                    it.source = match month_year(esm).filter(|_| updates::day(esm).is_some_and(|d| d > today)) {
                        Some((m, y)) => format!("Ubuntu Pro, free for personal use, extends security updates until {m} {y}."),
                        None => "A newer Ubuntu release is free: Software Updater offers it.".into(),
                    };
                }
                it
            }
            "debian" => {
                let major = f.version.split('.').next().unwrap_or("");
                let os = format!("Debian {major}");
                let Some((_, sec, lts)) = DEBIAN.iter().find(|(v, ..)| *v == major) else { return unknown_os(&os) };
                // Past regular security support, LTS still covers it until its own end.
                let end = if updates::day(sec).is_some_and(|d| d < today) { lts } else { sec };
                let mut it = os_line(&os, end, today);
                if end == lts && it.verdict == Verdict::Ok {
                    it.verdict = Verdict::Old;
                }
                if it.verdict != Verdict::Ok {
                    it.source = "A newer Debian release is free: its release notes explain the upgrade.".into();
                }
                it
            }
            "" => unknown_os("this Linux"),
            other => unknown_os(format!("{other} {}", f.version).trim()),
        },
        _ => unknown_os("this system"),
    };
    it.line = it.line.trim().to_string();
    it
}

/// The BIOS line's neutral advice (Dr. Windows forum discussion, 16 Dec 2026): no "you should update".
const BIOS_WORTH: &str = "Updating it is only worth it for a specific reason.";
const BIOS_PAGE: &str = "The maker's page lists what each version fixes.";

/// The firmware: on a Mac it comes with macOS; elsewhere the BIOS/UEFI version and date (information, never a
/// warning: a BIOS update is worth it only for a specific reason), and where its updates come from.
pub fn firmware_item(f: &Facts) -> Option<Item> {
    if f.os == "macos" {
        let line = if f.firmware.is_empty() { "On a Mac, the firmware comes with macOS updates.".to_string() } else { format!("This Mac's firmware is version {} and comes with macOS updates.", f.firmware) };
        return Some(Item { item: "firmware", verdict: Verdict::Info, line, source: String::new() });
    }
    let v = f.bios_version.trim();
    if v.is_empty() {
        return None;
    }
    let first = match month_year(&f.bios_date) {
        Some((m, y)) => format!("Your BIOS is version {v} from {m} {y}."),
        None => format!("Your BIOS is version {v}."),
    };
    let line = [first.as_str(), BIOS_WORTH, BIOS_PAGE].join(" ");
    Some(Item { item: "bios", verdict: Verdict::Info, line, source: firmware_source(f) })
}

/// Where BIOS (and driver) updates come from: the maker's tool when it is installed, fwupd, Windows Update for a
/// Surface, else the maker's support page for this model.
pub fn firmware_source(f: &Facts) -> String {
    let mk = maker(f);
    if let Some(t) = f.oem_tools.iter().find(|t| OEM_TOOLS.iter().any(|(n, k, _)| n == t && mk.is_some_and(|(_, name, _)| name.eq_ignore_ascii_case(k)))) {
        return format!("{t}, installed on this computer, lists the maker's BIOS and driver updates.");
    }
    if let Some(u) = &f.fwupd {
        return if u.is_empty() { "The fwupd firmware tool has no update for this computer.".into() } else { format!("The fwupd firmware tool lists updates for this computer: {}.", u.join(", ")) };
    }
    let m = model(f);
    match mk {
        Some(("microsoft", ..)) => "Windows Update installs this Surface's firmware updates.".into(),
        Some((_, name, page)) if !m.is_empty() => format!("{name}'s support page lists each BIOS version for the {m}: {page}"),
        Some((_, name, page)) => format!("{name}'s support page lists each BIOS version: {page}"),
        None if !m.is_empty() => format!("The maker's support page for the {m} lists each BIOS version."),
        None => String::new(),
    }
}

/// Windows' key drivers: up to two devices per kind, the maker's first. A device on Windows' basic driver is `Old`
/// (some of its features don't work); a driver's age is information only.
pub fn driver_items(f: &Facts) -> Vec<Item> {
    let mut out = vec![];
    for kind in ["display", "network", "audio"] {
        let mut ds: Vec<&Driver> = f.drivers.iter().filter(|d| d.kind == kind && !d.name.trim().is_empty()).collect();
        ds.sort_by_key(|d| d.provider.eq_ignore_ascii_case("microsoft"));
        ds.dedup_by(|a, b| a.name == b.name);
        for d in ds.into_iter().take(2) {
            let dev = autoheal_core::winlogic::Dev { kind: if kind == "display" { "display" } else { "audio" }.into(), inf: d.inf.clone(), ..Default::default() };
            if kind != "network" && autoheal_core::winlogic::is_generic(&dev) {
                out.push(Item {
                    item: "driver",
                    verdict: Verdict::Old,
                    line: format!("{} uses a basic Windows driver, so some of its features don't work.", d.name),
                    source: "Windows Update or the maker's support page has its driver.".into(),
                });
                continue;
            }
            let name = d.name.trim();
            let line = match (kind, month_year(&d.date)) {
                ("display", Some((m, y))) => format!("Graphics: {name}, driver {} from {m} {y}.", d.version),
                ("network", Some((m, y))) => format!("Network: {name}, driver {} from {m} {y}.", d.version),
                (_, Some((m, y))) => format!("Sound: {name}, driver {} from {m} {y}.", d.version),
                ("display", None) => format!("Graphics: {name}, driver {}.", d.version),
                ("network", None) => format!("Network: {name}, driver {}.", d.version),
                _ => format!("Sound: {name}, driver {}.", d.version),
            };
            out.push(Item { item: "driver", verdict: Verdict::Info, line, source: String::new() });
        }
    }
    out
}

/// Secure Boot and the TPM, as read (information; macOS: none).
pub fn security_item(f: &Facts) -> Option<Item> {
    let mut s = vec![];
    match f.secure_boot {
        Some(true) => s.push("Secure Boot is on.".to_string()),
        Some(false) => s.push("Secure Boot is off.".to_string()),
        None => {}
    }
    match f.tpm.as_deref() {
        Some("") => s.push("This computer has no TPM security chip.".to_string()),
        Some(v) => s.push(format!("The TPM security chip is version {v}.")),
        None => {}
    }
    (!s.is_empty()).then(|| Item { item: "security", verdict: Verdict::Info, line: s.join(" "), source: String::new() })
}

/// Every item, the OS first.
pub fn judge(f: &Facts, today: u64) -> Vec<Item> {
    let mut v = vec![os_item(f, today)];
    v.extend(firmware_item(f));
    v.extend(driver_items(f));
    v.extend(security_item(f));
    v
}

/// The rule's id: the OS decides (unsupported, old, ok); a device on a basic driver makes it old.
pub fn verdict_id(items: &[Item]) -> &'static str {
    match items.first().map(|i| i.verdict) {
        Some(Verdict::Unsupported) => UNSUPPORTED,
        _ if items.iter().any(|i| i.verdict == Verdict::Old) => OLD,
        Some(Verdict::Ok) => OK,
        _ => UNKNOWN,
    }
}

/// `check_uptodate`'s answer: the rule's id, the items with their verdicts, and what was read.
pub fn report(f: &Facts, today: u64) -> Value {
    let items = judge(f, today);
    json!({"id": verdict_id(&items), "items": items, "facts": f})
}

// ---- the answer ----

/// The chat's answer: status, the line, the steps (the user's choice), the folded facts (tips) and details.
#[derive(Debug, Default, PartialEq)]
pub struct Answer {
    pub status: &'static str,
    pub summary: String,
    pub steps: Vec<String>,
    pub tips: Vec<String>,
}

fn items_of(up: &Value) -> Vec<(String, String, String, String)> {
    up["items"].as_array().into_iter().flatten().map(|i| {
        let s = |k: &str| i[k].as_str().unwrap_or("").to_string();
        (s("item"), s("verdict"), s("line"), s("where"))
    }).collect()
}

/// The answer from the update rule's result (`updates::report`) and `check_uptodate`'s. An unsupported OS comes first
/// (its upgrade is the user's choice); otherwise the update rule's own line (its install question when updates wait,
/// which the caller keeps), then the OS's support line. Everything else is folded information.
pub fn answer(upd: &Value, up: &Value) -> Answer {
    let items = items_of(up);
    let os = items.iter().find(|i| i.0 == "os");
    let mut tips: Vec<String> = vec![];
    for (item, verdict, line, src) in &items {
        if item == "os" {
            continue;
        }
        let both = if src.is_empty() { line.clone() } else { format!("{line} {src}") };
        // A device on a basic driver goes first: the one fact here that may need doing.
        if verdict == "old" { tips.insert(0, both) } else { tips.push(both) }
    }
    let upd_line = upd["summary"].as_str().unwrap_or("").to_string();
    if let Some((_, _, line, src)) = os.filter(|o| o.1 == "unsupported") {
        if upd["id"] != updates::CURRENT && !upd_line.is_empty() {
            tips.insert(0, upd_line);
        }
        return Answer { status: "needs_user", summary: line.clone(), steps: vec![src.clone()].into_iter().filter(|s| !s.is_empty()).collect(), tips };
    }
    let os_line = os.map(|o| o.2.clone()).unwrap_or_default();
    let status = match upd["id"].as_str() {
        Some(updates::CURRENT) => "healthy",
        Some(updates::RESTART) => "needs_reboot",
        Some(updates::OUTDATED) => "needs_user",
        _ => "failed",
    };
    let mut summary = [upd_line.as_str(), os_line.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    if let Some((.., src)) = os.filter(|o| o.1 == "old" && !o.3.is_empty()) {
        summary = format!("{summary} {src}");
    }
    Answer { status, summary, steps: vec![], tips }
}

/// The user asks whether the computer (or its BIOS, firmware or drivers) is up to date or still supported, in any
/// language Autoheal speaks. "Should I update?" is the update rule's question alone (`updates::asks`).
// shortcut: cue phrases, misses unusual wordings (the model still has check_uptodate).
pub fn asks(text: &str) -> bool {
    static STATE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\b(up[ -]?to[ -]?date|current|outdated|out of date|still (supported|gets? (security )?updates)|end of (life|support)|supported)\b",
            r"|aktuell|auf dem neuesten stand|veraltet|noch unterstützt|\baggiornat[oaie]\b|obsolet|ancora support|обновл[её]н|актуал|устарел|поддерживается",
        ))
        .expect("uptodate state is valid")
    });
    static SUBJECT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(computer|pc|laptop|notebook|mac|macbook|system|windows|macos|linux|ubuntu|debian|bios|uefi|firmware|drivers?|everything|rechner|treiber|alles|sistema|portatile|tutto)\b|компьютер|ноутбук|\bмак|систем|биос|драйвер|прошивк|\bвс[её]\b")
            .expect("uptodate subject is valid")
    });
    static NOT: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(?i)\b(should i|do i need to|soll ich|muss ich|devo|нужно ли|надо ли)\b").expect("uptodate exclusion is valid"));
    STATE.is_match(text) && SUBJECT.is_match(text) && !NOT.is_match(text)
}

// ---- Windows ----

/// One JSON line, read-only: the OS (caption, version, build, edition; Windows 10's ESU licence), the BIOS and the
/// device's identity, Secure Boot and the TPM (null when they can't be read), the key drivers (physical display,
/// network and sound devices) and the makers' update tools whose program is installed.
pub fn windows_script() -> String {
    let tools: Vec<String> = OEM_TOOLS.iter().map(|(n, _, ps)| format!("@{{n='{n}'; p=@({})}}", ps.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(","))).collect();
    format!(
        r#"$o = [ordered]@{{}}
$os = Get-CimInstance Win32_OperatingSystem -EA SilentlyContinue
$cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -EA SilentlyContinue
$o.caption = "$($os.Caption)"; $o.version = "$($cv.DisplayVersion)"; $o.build = [int]"$($cv.CurrentBuildNumber)"; $o.edition = "$($cv.EditionID)"
if ($o.build -lt 22000) {{ try {{ $o.esu = [bool](Get-CimInstance SoftwareLicensingProduct -Filter "LicenseStatus=1 AND Name LIKE '%ESU%'" -EA Stop | Select-Object -First 1) }} catch {{}} }}
$b = Get-CimInstance Win32_BIOS -EA SilentlyContinue | Select-Object -First 1
$o.bios_version = "$($b.SMBIOSBIOSVersion)"; if ($b.ReleaseDate) {{ $o.bios_date = $b.ReleaseDate.ToString('yyyy-MM-dd') }}
$bb = Get-CimInstance Win32_BaseBoard -EA SilentlyContinue | Select-Object -First 1
$o.board_maker = "$($bb.Manufacturer)"; $o.board = "$($bb.Product)"
$cs = Get-CimInstance Win32_ComputerSystemProduct -EA SilentlyContinue | Select-Object -First 1
$o.maker = "$($cs.Vendor)"; $o.model = "$($cs.Name)"; $o.model_name = "$($cs.Version)"
try {{ $o.secure_boot = [bool](Confirm-SecureBootUEFI -EA Stop) }} catch [System.PlatformNotSupportedException] {{ $o.secure_boot = $false }} catch {{}}
try {{ $t = Get-Tpm -EA Stop; if (-not $t.TpmPresent) {{ $o.tpm = '' }} else {{ $w = Get-CimInstance -Namespace root/cimv2/Security/MicrosoftTpm -ClassName Win32_Tpm -EA Stop; $o.tpm = ("$($w.SpecVersion)" -split ',')[0].Trim() }} }} catch {{}}
$o.drivers = @(Get-CimInstance Win32_PnPSignedDriver -Filter "DeviceClass='DISPLAY' OR DeviceClass='NET' OR DeviceClass='MEDIA'" -EA SilentlyContinue | Where-Object {{ $_.DeviceID -match '^(PCI|USB|HDAUDIO|INTELAUDIO|ACPI)\\' }} | ForEach-Object {{
  @{{class="$($_.DeviceClass)"; name="$($_.DeviceName)"; provider="$($_.DriverProviderName)"; version="$($_.DriverVersion)"; date=$(if ($_.DriverDate) {{ $_.DriverDate.ToString('yyyy-MM-dd') }} else {{ '' }}); inf="$($_.InfName)"}} }})
$o.oem_tools = @(foreach ($t in @({tools})) {{ if (@($t.p | Where-Object {{ Test-Path $_ }}).Count) {{ $t.n }} }})
$o | ConvertTo-Json -Compress -Depth 4"#,
        tools = tools.join(", ")
    )
}

fn strs(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
        _ => vec![],
    }
}

/// `windows_script`'s line.
pub fn windows_facts(v: &Value) -> Facts {
    let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let drivers = autoheal_core::winlogic::ps_items(&v["drivers"])
        .into_iter()
        .filter_map(|d| {
            let kind = match d["class"].as_str()?.to_ascii_uppercase().as_str() {
                "DISPLAY" => "display",
                "NET" => "network",
                "MEDIA" => "audio",
                _ => return None,
            };
            let g = |k: &str| d[k].as_str().unwrap_or("").trim().to_string();
            Some(Driver { kind: kind.into(), name: g("name"), provider: g("provider"), version: g("version"), date: g("date"), inf: g("inf").to_ascii_lowercase() })
        })
        .collect();
    let caption = s("caption");
    Facts {
        os: "windows".into(),
        os_name: caption.strip_prefix("Microsoft ").unwrap_or(&caption).to_string(),
        version: s("version"),
        build: v["build"].as_u64().filter(|b| *b > 0),
        edition: s("edition"),
        esu: v["esu"].as_bool(),
        maker: s("maker"),
        model: s("model"),
        model_name: s("model_name"),
        board_maker: s("board_maker"),
        board: s("board"),
        bios_version: s("bios_version"),
        bios_date: s("bios_date"),
        drivers,
        secure_boot: v["secure_boot"].as_bool(),
        tpm: v["tpm"].as_str().map(|t| t.trim().to_string()),
        oem_tools: strs(&v["oem_tools"]),
        ..Facts::default()
    }
}

// ---- Linux ----

/// A value of /etc/os-release, unquoted.
pub fn os_release(text: &str, key: &str) -> String {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().trim_matches('"').to_string()).unwrap_or_default()
}

/// /sys/class/dmi/id's bios_date (MM/DD/YYYY) as YYYY-MM-DD.
pub fn dmi_date(d: &str) -> String {
    let p: Vec<&str> = d.trim().split('/').collect();
    match p.as_slice() {
        [m, dd, y] if y.len() == 4 && m.len() <= 2 && dd.len() <= 2 => format!("{y}-{m:0>2}-{dd:0>2}"),
        _ => String::new(),
    }
}

/// `fwupdmgr get-updates --json`: each device with an update, "name: version". None: unreadable.
pub fn fwupd_updates(out: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(out.get(out.find('{')?..)?).ok()?;
    Some(
        v["Devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                let name = d["Name"].as_str()?;
                let ver = d["Releases"].as_array().and_then(|r| r.first()).and_then(|r| r["Version"].as_str()).unwrap_or("");
                Some(if ver.is_empty() { name.to_string() } else { format!("{name} {ver}") })
            })
            .collect(),
    )
}

const SECURE_BOOT_VAR: &str = "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// Reads Linux: os-release, DMI, Secure Boot (the EFI variable's last byte; a computer started without UEFI has none),
/// the TPM's version, and fwupd's updates (`exec`, bounded by the caller; exit 2 is "no updates"). `read`: a file's
/// text; `bytes`: a file's bytes.
pub fn linux_facts(exec: &mut Exec, read: &dyn Fn(&str) -> Option<String>, bytes: &dyn Fn(&str) -> Option<Vec<u8>>) -> Facts {
    let rel = read("/etc/os-release").or_else(|| read("/usr/lib/os-release")).unwrap_or_default();
    let dmi = |k: &str| read(&format!("/sys/class/dmi/id/{k}")).unwrap_or_default().trim().to_string();
    // No variable (started without UEFI, or unreadable): not read, never "off".
    let secure_boot = bytes(SECURE_BOOT_VAR).and_then(|b| b.last().map(|v| *v == 1));
    let tpm = read("/sys/class/tpm/tpm0/tpm_version_major").map(|m| format!("{}.0", m.trim()));
    let fwupd = match exec(&["fwupdmgr", "get-updates", "--json", "--no-unreported-check", "--no-metadata-check"].map(String::from)) {
        Ok(o) => fwupd_updates(&o),
        Err(e) if e.contains("exit 2") => Some(vec![]),
        Err(_) => None,
    };
    Facts {
        os: "linux".into(),
        os_name: os_release(&rel, "ID"),
        version: os_release(&rel, "VERSION_ID"),
        maker: dmi("sys_vendor"),
        model: dmi("product_name"),
        model_name: dmi("product_version"),
        board_maker: dmi("board_vendor"),
        board: dmi("board_name"),
        bios_version: dmi("bios_version"),
        bios_date: dmi_date(&dmi("bios_date")),
        secure_boot,
        tpm,
        fwupd,
        ..Facts::default()
    }
}

// ---- macOS ----

/// Reads a Mac: `sw_vers -productVersion` and the hardware overview (`system_profiler SPHardwareDataType -json`: the
/// model and the firmware version).
pub fn macos_facts(exec: &mut Exec) -> Facts {
    let version = exec(&["/usr/bin/sw_vers", "-productVersion"].map(String::from)).unwrap_or_default().trim().to_string();
    let hw: Value = exec(&["/usr/sbin/system_profiler", "SPHardwareDataType", "-json"].map(String::from)).ok().and_then(|o| serde_json::from_str(&o).ok()).unwrap_or_default();
    let h = &hw["SPHardwareDataType"][0];
    let s = |k: &str| h[k].as_str().unwrap_or("").trim().to_string();
    Facts { os: "macos".into(), os_name: "macOS".into(), version, maker: "Apple".into(), model: s("machine_name"), model_name: s("machine_model"), firmware: s("boot_rom_version"), ..Facts::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: u64 = 20_803; // 2026-12-16

    fn win(build: u64, edition: &str) -> Facts {
        Facts { os: "windows".into(), build: Some(build), edition: edition.into(), ..Facts::default() }
    }

    /// Lab: `DUMP=<file> cargo test -p autoheal-agent --lib dump_windows_script -- --ignored` writes the script, to run
    /// on a Windows machine with `powershell -File` (read-only).
    #[test]
    #[ignore]
    fn dump_windows_script() {
        std::fs::write(std::env::var("DUMP").unwrap(), windows_script()).unwrap();
    }

    #[test]
    fn today_is_the_16th() {
        assert_eq!(updates::day("2026-12-16"), Some(TODAY));
    }

    /// The tables decide, by date: Windows 10 ended, 24H2 Home ended in October 2026 but Enterprise runs a year
    /// longer, 25H2 is fine, an Insider build has no verdict.
    #[test]
    fn windows_support_by_build_and_edition() {
        let it = os_item(&win(19045, "Professional"), TODAY);
        assert_eq!((it.verdict, it.line.as_str()), (Verdict::Unsupported, "Windows 10 no longer gets security updates: they ended in October 2025."));
        assert_eq!(it.source, "Windows Update offers Windows 11 for free if this PC can run it, or Extended Security Updates until October 2027.");
        assert_eq!(os_item(&win(19045, "Professional"), updates::day("2027-11-01").unwrap()).source, "Windows Update offers Windows 11 for free if this PC can run it.");
        assert_eq!(os_item(&win(26100, "EnterpriseS"), TODAY).verdict, Verdict::Unknown, "LTSC");
        let esu = os_item(&Facts { esu: Some(true), ..win(19045, "Professional") }, TODAY);
        assert_eq!(esu.verdict, Verdict::Old);
        assert_eq!(os_item(&win(26100, "Core"), TODAY).verdict, Verdict::Unsupported);
        assert_eq!(os_item(&win(26100, "Enterprise"), TODAY).line, "Windows 11 24H2 gets security updates until October 2027.");
        let cur = os_item(&win(26200, "Professional"), TODAY);
        assert_eq!((cur.verdict, cur.line.as_str(), cur.source.as_str()), (Verdict::Ok, "Windows 11 25H2 gets security updates until October 2027.", ""));
        assert_eq!(os_item(&win(22631, "Enterprise"), TODAY).verdict, Verdict::Unsupported, "23H2 Enterprise ended in November 2026");
        assert_eq!(os_item(&win(22631, "Enterprise"), updates::day("2026-10-01").unwrap()).verdict, Verdict::Old, "within 90 days of its end");
        assert_eq!(os_item(&win(27000, "Core"), TODAY).verdict, Verdict::Unknown, "an Insider build");
        assert_eq!(os_item(&win(28000, "Core"), TODAY).line, "Windows 11 26H1 gets security updates until March 2028.");
        assert_eq!(os_item(&Facts { os: "windows".into(), ..Facts::default() }, TODAY).verdict, Verdict::Unknown);
    }

    #[test]
    fn macos_keeps_the_newest_three() {
        let mac = |v: &str| os_item(&Facts { os: "macos".into(), version: v.into(), ..Facts::default() }, TODAY);
        assert_eq!(mac("26.1").line, "macOS Tahoe 26.1 still gets security updates.");
        assert_eq!(mac("15.8.4").verdict, Verdict::Ok);
        let old = mac("14.8.9");
        assert_eq!((old.verdict, old.line.as_str()), (Verdict::Unsupported, "macOS Sonoma 14.8.9 no longer gets security updates."));
        assert_eq!(old.source, "Software Update shows whether this Mac can get a newer macOS.");
        assert_eq!(mac("28.0").verdict, Verdict::Ok, "newer than the table");
        assert_eq!(mac("").verdict, Verdict::Unknown);
    }

    #[test]
    fn ubuntu_and_debian_by_release() {
        let lx = |id: &str, v: &str| os_item(&Facts { os: "linux".into(), os_name: id.into(), version: v.into(), ..Facts::default() }, TODAY);
        assert_eq!(lx("ubuntu", "22.04").line, "Ubuntu 22.04 gets security updates until May 2027.");
        let focal = lx("ubuntu", "20.04");
        assert_eq!((focal.verdict, focal.source.as_str()), (Verdict::Unsupported, "Ubuntu Pro, free for personal use, extends security updates until May 2030."));
        assert_eq!(lx("ubuntu", "25.04").source, "A newer Ubuntu release is free: Software Updater offers it.");
        assert_eq!(lx("debian", "12.8").verdict, Verdict::Old, "bookworm is on LTS");
        assert_eq!(lx("debian", "11").verdict, Verdict::Unsupported);
        assert_eq!(lx("debian", "13").verdict, Verdict::Ok);
        assert_eq!(lx("fedora", "41").line, "Autoheal has no end date for fedora 41.");
    }

    /// The BIOS line is information, whatever its age: never a warning, never "update it".
    #[test]
    fn the_bios_is_information_only() {
        let f = Facts { os: "windows".into(), board_maker: "Gigabyte Technology Co., Ltd.".into(), board: "B550 AORUS ELITE".into(), maker: "To be filled by O.E.M.".into(), model: "To be filled by O.E.M.".into(), bios_version: "F12".into(), bios_date: "2021-03-04".into(), ..win(26200, "Core") };
        let b = firmware_item(&f).unwrap();
        assert_eq!(b.verdict, Verdict::Info);
        assert_eq!(b.line, "Your BIOS is version F12 from March 2021. Updating it is only worth it for a specific reason. The maker's page lists what each version fixes.");
        assert_eq!(b.source, "Gigabyte's support page lists each BIOS version for the Gigabyte B550 AORUS ELITE: https://www.gigabyte.com/Support");
        let urge = regex::Regex::new(r"(?i)\b(should|must|need to|recommend|update (it|the bios) now)\b").unwrap();
        assert!(!urge.is_match(&b.line) && !urge.is_match(&b.source), "{b:?}");
        for date in ["2009-01-01", "2026-11-01", ""] {
            assert_eq!(firmware_item(&Facts { bios_date: date.into(), ..f.clone() }).unwrap().verdict, Verdict::Info, "{date}");
        }
        assert_eq!(verdict_id(&judge(&f, TODAY)), OK, "an old BIOS alone never makes the computer out of date");
        // The maker's own tool, when installed, is where its updates come from.
        let lenovo = Facts { maker: "LENOVO".into(), model: "20XW0026GE".into(), model_name: "ThinkPad X1 Carbon Gen 9".into(), oem_tools: vec!["Lenovo Vantage".into()], ..f.clone() };
        assert_eq!(model(&lenovo), "Lenovo ThinkPad X1 Carbon Gen 9");
        assert_eq!(firmware_source(&lenovo), "Lenovo Vantage, installed on this computer, lists the maker's BIOS and driver updates.");
        let tool_of_other = Facts { oem_tools: vec!["MyASUS".into()], ..lenovo.clone() };
        assert!(firmware_source(&tool_of_other).starts_with("Lenovo's support page"), "another maker's tool is no source");
        let surface = Facts { maker: "Microsoft Corporation".into(), model: "Surface Laptop 5".into(), ..f.clone() };
        assert_eq!(firmware_source(&surface), "Windows Update installs this Surface's firmware updates.");
        let hp = Facts { maker: "HP".into(), model: "HP EliteBook 840 G8 Notebook PC".into(), ..f.clone() };
        assert_eq!(firmware_source(&hp), "HP's support page lists each BIOS version for the HP EliteBook 840 G8 Notebook PC: https://support.hp.com/drivers");
        let mac = firmware_item(&Facts { os: "macos".into(), firmware: "13822.41.1".into(), ..Facts::default() }).unwrap();
        assert_eq!((mac.verdict, mac.line.as_str()), (Verdict::Info, "This Mac's firmware is version 13822.41.1 and comes with macOS updates."));
    }

    #[test]
    fn drivers_name_basic_ones_and_date_the_rest() {
        let d = |kind: &str, name: &str, provider: &str, inf: &str| Driver { kind: kind.into(), name: name.into(), provider: provider.into(), version: "1.2".into(), date: "2023-06-01".into(), inf: inf.into() };
        let f = Facts { drivers: vec![d("display", "Microsoft Basic Display Adapter", "Microsoft", "display.inf"), d("network", "Intel(R) Wi-Fi 6 AX201 160MHz", "Intel", "oem12.inf"), d("audio", "Realtek(R) Audio", "Realtek", "oem40.inf"), d("audio", "Realtek(R) Audio", "Realtek", "oem40.inf")], ..win(26200, "Core") };
        let items = driver_items(&f);
        assert_eq!(items.iter().map(|i| (i.verdict, i.line.as_str())).collect::<Vec<_>>(), [
            (Verdict::Old, "Microsoft Basic Display Adapter uses a basic Windows driver, so some of its features don't work."),
            (Verdict::Info, "Network: Intel(R) Wi-Fi 6 AX201 160MHz, driver 1.2 from June 2023."),
            (Verdict::Info, "Sound: Realtek(R) Audio, driver 1.2 from June 2023."),
        ]);
        assert_eq!(verdict_id(&judge(&f, TODAY)), OLD);
    }

    /// Trimmed from the Windows lab laptop's line (2026-12-16).
    #[test]
    fn windows_line_parses() {
        let v = json!({"caption": "Microsoft Windows 11 Pro", "version": "25H2", "build": 26200, "edition": "Professional", "bios_version": "N32ET91W (1.67 )", "bios_date": "2024-05-14",
            "board_maker": "LENOVO", "board": "20XWCTO1WW", "maker": "LENOVO", "model": "20XWCTO1WW", "model_name": "ThinkPad X1 Carbon Gen 9", "secure_boot": true, "tpm": "2.0",
            "drivers": {"class": "DISPLAY", "name": "Intel(R) Iris(R) Xe Graphics", "provider": "Intel Corporation", "version": "31.0.101.4502", "date": "2023-06-01", "inf": "oem45.inf"},
            "oem_tools": "Lenovo Vantage"});
        let f = windows_facts(&v);
        assert_eq!((f.os_name.as_str(), f.build, f.tpm.as_deref(), f.secure_boot), ("Windows 11 Pro", Some(26200), Some("2.0"), Some(true)));
        assert_eq!((f.drivers.len(), f.oem_tools.as_slice()), (1, &["Lenovo Vantage".to_string()][..]), "one driver and one tool come unwrapped");
        let r = report(&f, TODAY);
        assert_eq!(r["id"], OK);
        assert_eq!(r["items"][2], json!({"item": "driver", "verdict": "info", "line": "Graphics: Intel(R) Iris(R) Xe Graphics, driver 31.0.101.4502 from June 2023."}));
        assert_eq!(security_item(&f).unwrap().line, "Secure Boot is on. The TPM security chip is version 2.0.");
        let s = windows_script();
        assert!(s.contains("@{n='Lenovo Vantage'; p=@('C:\\Program Files\\WindowsApps\\E046963F.LenovoCompanion_*\\*.exe',"), "{s}");
        for w in ["Set-", "Remove-", "New-Item", "Start-Process", "Invoke-"] {
            assert!(!s.contains(w), "read-only: {w}");
        }
    }

    /// The Windows lab laptop's real line (a gaming laptop, 2026-12-16), read-only over ssh.
    #[test]
    fn the_lab_laptop_reads_as_current() {
        let v: Value = serde_json::from_str(r#"{"caption":"Microsoft Windows 11 Home","version":"26H2","build":26300,"edition":"Core","bios_version":"1.33.0","bios_date":"2026-07-29","board_maker":"Alienware","board":"0ABC12","maker":"Alienware","model":"Alienware x15 R2","model_name":"1.33.0","secure_boot":false,"tpm":"2.0","drivers":[{"version":"6.0.9433.1","name":"Realtek Audio","class":"MEDIA","provider":"Realtek Semiconductor Corp.","inf":"oem17.inf","date":"2022-01-11"},{"version":"31.0.21925.2001","name":"AMD Radeon(TM) Graphics","class":"DISPLAY","provider":"Advanced Micro Devices, Inc.","inf":"oem123.inf","date":"2026-06-28"},{"version":"23.160.0.4","name":"Killer(R) Wi-Fi 6 AX1650x 160MHz Wireless Network Adapter (200NGW)","class":"NET","provider":"Intel","inf":"oem46.inf","date":"2025-07-21"},{"version":"1125.31.603.2026","name":"Realtek Gaming 2.5GbE Family Controller","class":"NET","provider":"Realtek","inf":"oem90.inf","date":"2026-03-06"},{"version":"1.4.5.7","name":"NVIDIA High Definition Audio","class":"MEDIA","provider":"NVIDIA Corporation","inf":"oem119.inf","date":"2026-09-06"},{"version":"32.0.16.1060","name":"NVIDIA GeForce RTX 3070 Laptop GPU","class":"DISPLAY","provider":"NVIDIA","inf":"oem118.inf","date":"2026-09-06"}],"oem_tools":["Dell SupportAssist"]}"#).unwrap();
        let f = windows_facts(&v);
        assert_eq!(model(&f), "Alienware x15 R2");
        let items = judge(&f, TODAY);
        let lines: Vec<&str> = items.iter().map(|i| i.line.as_str()).collect();
        assert_eq!(lines[0], "Windows 11 26H2 gets security updates until October 2028.");
        assert!(lines[1].starts_with("Your BIOS is version 1.33.0 from July 2026."));
        assert_eq!(items[1].source, "Dell SupportAssist, installed on this computer, lists the maker's BIOS and driver updates.");
        assert_eq!(lines[2..], [
            "Graphics: AMD Radeon(TM) Graphics, driver 31.0.21925.2001 from June 2026.",
            "Graphics: NVIDIA GeForce RTX 3070 Laptop GPU, driver 32.0.16.1060 from September 2026.",
            "Network: Killer(R) Wi-Fi 6 AX1650x 160MHz Wireless Network Adapter (200NGW), driver 23.160.0.4 from July 2025.",
            "Network: Realtek Gaming 2.5GbE Family Controller, driver 1125.31.603.2026 from March 2026.",
            "Sound: Realtek Audio, driver 6.0.9433.1 from January 2022.",
            "Sound: NVIDIA High Definition Audio, driver 1.4.5.7 from September 2026.",
            "Secure Boot is off. The TPM security chip is version 2.0.",
        ]);
        assert_eq!(verdict_id(&items), OK);
        let dell = Facts { oem_tools: vec![], ..f.clone() };
        assert_eq!(firmware_source(&dell), "Dell's support page lists each BIOS version for the Alienware x15 R2: https://www.dell.com/support/home");
        // Every line comes out whole in every language, its values (names, versions, the link) kept.
        let mut texts: Vec<String> = items.iter().flat_map(|i| [i.line.clone(), i.source.clone()]).filter(|s| !s.is_empty()).collect();
        texts.push(firmware_source(&dell));
        texts.extend([os_item(&win(19045, "Core"), TODAY), os_item(&win(22631, "Enterprise"), updates::day("2026-10-01").unwrap())].into_iter().flat_map(|i| [i.line, i.source]));
        for l in ["de", "it", "ru"] {
            for t in &texts {
                let out = autoheal_core::i18n::tr(t, l);
                for en in ["security updates", "BIOS is", "worth it", "maker's", "Secure Boot is o", " from ", "Windows Update offers"] {
                    assert!(!out.contains(en), "{l}: {t:?} -> {out:?}");
                }
            }
        }
        let de = autoheal_core::i18n::tr(&texts[1], "de");
        assert_eq!(de, "Ihr BIOS hat Version 1.33.0 vom Juli 2026. Ein Update lohnt sich nur aus einem bestimmten Grund. Die Seite des Herstellers listet auf, was jede Version behebt.");
    }

    #[test]
    fn linux_reads_os_release_dmi_and_fwupd() {
        let files = |p: &str| -> Option<String> {
            Some(match p {
                "/etc/os-release" => "NAME=\"Ubuntu\"\nVERSION_ID=\"22.04\"\nID=ubuntu\nID_LIKE=debian\n".into(),
                "/sys/class/dmi/id/sys_vendor" => "Dell Inc.\n".into(),
                "/sys/class/dmi/id/product_name" => "XPS 13 9310\n".into(),
                "/sys/class/dmi/id/bios_version" => "3.21.0\n".into(),
                "/sys/class/dmi/id/bios_date" => "08/27/2024\n".into(),
                "/sys/class/tpm/tpm0/tpm_version_major" => "2\n".into(),
                _ => return None,
            })
        };
        let bytes = |p: &str| (p == SECURE_BOOT_VAR).then(|| vec![6, 0, 0, 0, 1]);
        let fw = r#"{"Devices":[{"Name":"XPS 13 9310 System Firmware","Releases":[{"Version":"3.24.0"}]}]}"#;
        let f = linux_facts(&mut |a: &[String]| if a[0] == "fwupdmgr" { Ok(fw.to_string()) } else { Err("no".into()) }, &files, &bytes);
        assert_eq!((f.os_name.as_str(), f.version.as_str(), f.bios_date.as_str(), f.secure_boot, f.tpm.as_deref()), ("ubuntu", "22.04", "2024-08-27", Some(true), Some("2.0")));
        assert_eq!(model(&f), "Dell XPS 13 9310");
        assert_eq!(firmware_source(&f), "The fwupd firmware tool lists updates for this computer: XPS 13 9310 System Firmware 3.24.0.");
        let none = linux_facts(&mut |_: &[String]| Err("fwupdmgr exit 2: No updates available".into()), &files, &|_: &str| None);
        assert_eq!((none.fwupd.as_deref(), none.secure_boot), (Some(&[][..]), None));
        assert_eq!(dmi_date("13/40/20"), "");
    }

    #[test]
    fn macos_reads_sw_vers_and_the_hardware() {
        let hw = r#"{"SPHardwareDataType":[{"machine_name":"MacBook Air","machine_model":"Mac14,2","boot_rom_version":"13822.41.1"}]}"#;
        let f = macos_facts(&mut |a: &[String]| match a[0].as_str() {
            "/usr/bin/sw_vers" => Ok("26.1\n".into()),
            "/usr/sbin/system_profiler" => Ok(hw.into()),
            _ => Err("no".into()),
        });
        assert_eq!((f.version.as_str(), f.model.as_str(), f.firmware.as_str()), ("26.1", "MacBook Air", "13822.41.1"));
        let r = report(&f, TODAY);
        assert_eq!(r["id"], OK);
        assert_eq!(r["items"].as_array().unwrap().len(), 2, "no drivers, no Secure Boot item on a Mac");
    }

    fn upd(id: &str, summary: &str) -> Value {
        json!({"id": id, "summary": summary})
    }

    #[test]
    fn the_answer_leads_with_what_matters() {
        let current = upd(updates::CURRENT, updates::UP_TO_DATE);
        let ok = report(&Facts { bios_version: "F12".into(), bios_date: "2021-03-04".into(), board_maker: "Gigabyte".into(), board: "B550 AORUS ELITE".into(), ..win(26200, "Core") }, TODAY);
        let a = answer(&current, &ok);
        assert_eq!((a.status, a.summary.as_str()), ("healthy", "This computer is up to date. Windows 11 25H2 gets security updates until October 2027."));
        assert!(a.tips[0].starts_with("Your BIOS is version F12 from March 2021."), "{a:?}");
        assert!(a.steps.is_empty());
        let w10 = report(&win(19045, "Core"), TODAY);
        let a = answer(&upd(updates::OUTDATED, "Updates are waiting to be installed."), &w10);
        assert_eq!((a.status, a.summary.as_str()), ("needs_user", "Windows 10 no longer gets security updates: they ended in October 2025."));
        assert_eq!(a.steps, ["Windows Update offers Windows 11 for free if this PC can run it, or Extended Security Updates until October 2027."]);
        assert_eq!(a.tips[0], "Updates are waiting to be installed.");
        let soon = report(&win(22631, "Enterprise"), updates::day("2026-10-01").unwrap());
        let a = answer(&current, &soon);
        assert_eq!(a.summary, "This computer is up to date. Windows 11 23H2 gets security updates only until November 2026. Windows Update installs the newer version for free.");
        assert_eq!(answer(&upd(updates::RESTART, "Updates are installed: restart the computer to finish them."), &ok).status, "needs_reboot");
    }

    #[test]
    fn up_to_date_questions_in_every_language() {
        for t in ["is my computer up to date", "Is my PC up to date?", "is my BIOS up to date?", "are my drivers current?", "is Windows 10 still supported?", "ist mein PC aktuell?", "Ist mein BIOS auf dem neuesten Stand?", "il mio pc è aggiornato?", "il mio computer è aggiornato?", "мой компьютер обновлён?", "мой ноутбук актуален?", "мой мак обновлён?"] {
            assert!(asks(t), "{t}");
        }
        for t in ["should I update my computer?", "soll ich den Computer aktualisieren?", "devo aggiornare il computer?", "is my printer working", "what is the current time", "the sound doesn't work"] {
            assert!(!asks(t), "{t}");
        }
    }
}
