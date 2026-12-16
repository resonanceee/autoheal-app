//! `app_info {name}`: what this computer says about one app the user asks about ("what is Comet?", "I don't remember
//! installing Comet"): whether it is installed, since when, how it got there, whether it is the default browser and
//! whether it starts at login. Read-only. Autoheal has no uninstall tool, so removing it is the user's (`remove_steps`).
//!
//! Runs through `Exec` with one pseudo command each machine maps (and the simulator answers from its scenario):
//! `@app-info NEEDLE` prints JSON `{apps: [{name, path, id, version, installed, source, publisher}], default_browser,
//! login: [...]}`, gathered by `mac_facts`, `linux_facts` or `win_script`.

use crate::agent::Os;
use crate::repair::Exec;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// A program run with its arguments: Ok(stdout) on success.
pub type Run<'a> = dyn FnMut(&[&str]) -> Result<String, String> + 'a;

/// "What is X?" about an app in every language Autoheal speaks, or "I don't remember installing X" (`FORGOT`).
// shortcut: a few phrasings per language; others go to intake as before. Upgrade if testers ask it otherwise.
static INFO: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)^\W*(?:",
        r"(?:what(?:'s|’s|\s+is)|whats)\s+(?:an?\s+|the\s+|this\s+)?(.+?)",
        r"|(?:che\s+)?cos(?:['’]\s*[eè]|a\s+[eè]'?|\s+[eè])\s+(?:il\s+|lo\s+|la\s+|l['’]\s*|un['’]\s*|un\s+|una\s+|questo\s+|questa\s+)?(.+?)",
        r"|was\s+ist\s+(?:das\s+|der\s+|die\s+|ein\s+|eine\s+|dieses\s+|diese\s+)?(.+?)",
        r"|что\s+(?:такое|это\s+за)\s+(.+?)",
        r")\W*$",
    ))
    .expect("the INFO regex is valid")
});

/// The user doesn't remember installing the app, or says they never did.
static FORGOT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)^\W*(?:",
        r"(?:i\s+)?(?:don['’]?t|do\s+not|can['’]?t|cannot)\s+remember\s+installing\s+(.+?)",
        r"|(?:i\s+)?(?:didn['’]?t|did\s+not|never)\s+install(?:ed)?\s+(.+?)",
        r"|(?:non\s+)?(?:mi\s+)?ricordo\s+di\s+aver(?:e)?\s+installato\s+(.+?)",
        r"|non\s+ho\s+(?:mai\s+)?installato\s+(.+?)",
        r"|ich\s+habe\s+(.+?)\s+(?:nie|niemals|nicht)\s+installiert",
        r"|ich\s+(?:wei(?:ß|ss)\s+nicht|erinnere\s+mich\s+nicht),?\s+(?:dass|ob|wann)\s+ich\s+(.+?)\s+installiert(?:\s+habe)?",
        r"|(?:я\s+)?не\s+помню,?\s+(?:как|что|чтобы)\s+(?:я\s+)?(?:устанавливал\w*|установил\w*|ставил\w*)\s+(.+?)",
        r"|(?:я\s+)?не\s+(?:устанавливал\w*|ставил\w*)\s+(.+?)",
        r")(?:\s+(?:on|in|auf|su|sul|на)\s+(?:my|this|mio|questo|meinem|diesem|моём|моем|этом)\s+\w+)?\W*$",
    ))
    .expect("the FORGOT regex is valid")
});

/// Words that say what kind of app it is, not which ("Comet browser"): left out of the name searched for.
static GENERIC: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)\b(browser|web browser|app|application|program|programme|software|programma|applicazione|anwendung|programm|браузер|приложение|программа)\b").expect("the GENERIC regex is valid")
});

/// What can't be an app's name: a pronoun, "wrong", "the problem", a possessive ("my printer" is the user's device).
static NOT_AN_APP: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)^(this|that|it|these|those|wrong|happening|going on|up|the (matter|problem|error)|questo|quello|questa|successo|succede|il problema|l'errore|los|das|passiert|das problem|der fehler|это|случилось|происходит)$",
        r"|\b(my|mine|mio|mia|miei|mie|mein|meine|meinem|meinen|мой|моя|моё|мои)\b",
    ))
    .expect("the NOT_AN_APP regex is valid")
});

/// The app the user asks about, as they wrote it: "what is comet browser" -> "comet browser". None: not such a
/// question, or what it asks about is not an app (a device or subject Autoheal checks, a pronoun).
pub fn asked(text: &str) -> Option<String> {
    let t = text.trim();
    if t.chars().count() > 90 {
        return None;
    }
    let caps = INFO.captures(t).or_else(|| FORGOT.captures(t))?;
    let x = caps.iter().skip(1).flatten().next()?.as_str().trim().trim_matches(|c: char| "\"'“”«»„".contains(c)).trim().to_string();
    let n = needle(&x);
    let ok = !n.is_empty() && n.split_whitespace().count() <= 3 && !NOT_AN_APP.is_match(&x) && crate::agent::subjects(&n).is_empty();
    ok.then_some(x)
}

/// The user says they don't remember installing it, or never did.
pub fn forgot(text: &str) -> bool {
    FORGOT.is_match(text.trim())
}

/// The name searched for: without the words that only say what kind of app it is ("comet browser" -> "comet").
pub fn needle(name: &str) -> String {
    let n = GENERIC.replace_all(name, " ");
    n.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A name safe to search for and pass on: letters, digits and a few signs, at most 40 characters.
fn valid(n: &str) -> bool {
    (2..=40).contains(&n.chars().count()) && n.chars().all(|c| c.is_alphanumeric() || " .+-_&".contains(c))
}

/// An install date as YYYY-MM-DD: "20261128" (Windows), "2026-11-28 10:12:01 +0000" (macOS, Linux). Empty: unknown.
fn date(s: &str, today: u64) -> String {
    let s = s.trim();
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        return format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..]);
    }
    s.get(..10).filter(|d| crate::updates::days_between(d, today).is_some()).unwrap_or("").to_string()
}

/// The tool: the facts about the app named `name` (`@app-info`), checked against it here. `today`: days since 1970
/// (`updates::today`; the simulator's scenario date in evals).
pub fn app_info(args: &Value, exec: &mut Exec, today: u64) -> Value {
    let name = args["name"].as_str().unwrap_or("").trim().to_string();
    let n = needle(&name);
    if !valid(&n) {
        return json!({"error": "name must be one app's name, such as Comet"});
    }
    let v: Value = match exec(&["@app-info".to_string(), n.clone()]) {
        Ok(o) => serde_json::from_str(o.trim()).unwrap_or_default(),
        Err(e) => return json!({"error": format!("could not read the installed apps: {e}")}),
    };
    let low = n.to_lowercase();
    let mut apps: Vec<Value> = v["apps"].as_array().cloned().unwrap_or_default().into_iter().filter(|a| a["name"].as_str().is_some_and(|s| !s.is_empty())).take(5).collect();
    for a in &mut apps {
        let d = date(a["installed"].as_str().unwrap_or(""), today);
        a["days_ago"] = json!(crate::updates::days_between(&d, today));
        a["installed"] = json!(d);
    }
    let ids: Vec<String> = apps.iter().filter_map(|a| a["id"].as_str()).filter(|s| s.len() >= 4).map(str::to_lowercase).collect();
    let hit = |s: &str| {
        let s = s.to_lowercase();
        s.contains(&low) || ids.iter().any(|id| s.contains(id.as_str()))
    };
    let default = v["default_browser"].as_str().is_some_and(hit);
    let login = v["login"].as_array().into_iter().flatten().filter_map(Value::as_str).any(hit);
    json!({"app": name, "installed": !apps.is_empty(), "apps": apps, "default_browser": default, "opens_at_login": login})
}

/// Words that say how long ago, in every language Autoheal speaks ("3 days ago", "tre giorni fa", "gestern").
static AGE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)\b(days?|weeks?|yesterday|today|giorn[oi]|settiman[ae]|ieri|oggi|tag(e|en)?|wochen?|gestern|heute|дн(я|ей|и)|день|недел\w*|вчера|сегодня)\b").expect("the AGE regex is valid")
});

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// The install date as a sentence (English; the answer's language on the way out, `i18n`), when `app_info`'s first
/// app has one and the model's answer (`summary`) states neither the date nor how long ago (gate 0.7.0: "installato
/// di recente").
pub fn install_line(summary: &str, facts: &Value) -> Option<String> {
    let d = facts["apps"][0]["installed"].as_str().filter(|d| crate::updates::day(d).is_some())?;
    let (year, month, day) = (&d[..4], d[5..7].parse::<usize>().ok()?, d[8..10].parse::<u32>().ok()?);
    let said_day = regex::Regex::new(&format!(r"\b0?{day}\b")).is_ok_and(|r| r.is_match(summary));
    if said_day || AGE.is_match(summary) {
        return None;
    }
    let month = MONTHS[month - 1];
    Some(format!("Installed on {day} {month} {year}."))
}

/// How the user removes an installed app on `os` (Autoheal has no uninstall tool): the default browser and the login
/// item first, as they outlive the app.
pub fn remove_steps(os: Os, app: &str, default: bool, login: bool) -> Vec<String> {
    let mut s = vec![];
    match os {
        Os::MacOs => {
            if default {
                s.push("In System Settings, Desktop & Dock, set Default web browser to Safari or another browser you use.".to_string());
            }
            if login {
                s.push(format!("In System Settings, General, Login Items & Extensions, remove {app}."));
            }
            s.push(format!("Quit {app}, then drag {app} from Applications to the Trash."));
        }
        Os::Windows => {
            if default {
                s.push("In Settings, Apps, Default apps, choose another web browser as the default.".to_string());
            }
            s.push(format!("In Settings, Apps, Installed apps, find {app}, open its menu and choose Uninstall."));
        }
        Os::Linux => {
            if default {
                s.push("In Settings, Default Applications, choose another web browser.".to_string());
            }
            if login {
                s.push(format!("In Startup Applications, remove {app}."));
            }
            s.push(format!("Open the Software app, find {app} under Installed and remove it."));
        }
    }
    s
}

/// `@app-info` on a Mac: apps in /Applications and ~/Applications whose name has `needle`, read as the user (`user`):
/// when it was added, the App Store receipt or the app that downloaded it (quarantine), the developer that signed it;
/// the default browser (LaunchServices), and as root (`root`) the enabled login and background items (`sfltool
/// dumpbtm`) with the LaunchAgents folders.
pub fn mac_facts(needle: &str, home: &str, user: &mut Run, root: &mut Run) -> Value {
    let n = needle.to_lowercase();
    let mut apps = vec![];
    for dir in ["/Applications".to_string(), format!("{home}/Applications")] {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(stem) = file.strip_suffix(".app").filter(|s| s.to_lowercase().contains(&n)) else { continue };
            if apps.len() >= 5 {
                break;
            }
            let path = format!("{dir}/{file}");
            let info = format!("{path}/Contents/Info");
            let mut read = |k: &str| user(&["/usr/bin/defaults", "read", &info, k]).map(|s| s.trim().to_string()).unwrap_or_default();
            let (id, version) = (read("CFBundleIdentifier"), read("CFBundleShortVersionString"));
            let added = user(&["/usr/bin/mdls", "-raw", "-name", "kMDItemDateAdded", &path]).unwrap_or_default();
            // "0083;692a1b2c;Safari;UUID": the third field is the app that downloaded it.
            let by = user(&["/usr/bin/xattr", "-p", "com.apple.quarantine", &path]).ok().and_then(|q| q.split(';').nth(2).map(|s| s.trim().to_string())).filter(|s| !s.is_empty());
            let signed = user(&["/bin/sh", "-c", "/usr/bin/codesign -dv --verbose=2 \"$0\" 2>&1", &path]).unwrap_or_default();
            let publisher = signed.lines().find_map(|l| l.strip_prefix("Authority=Developer ID Application: ")).map(|s| s.rsplit_once(" (").map_or(s, |(a, _)| a).to_string());
            let apple = signed.lines().any(|l| l == "Authority=Software Signing");
            let publisher = publisher.or(apple.then(|| "Apple".to_string()));
            let source = if apple {
                "comes with macOS".to_string()
            } else if std::path::Path::new(&format!("{path}/Contents/_MASReceipt")).exists() {
                "App Store".to_string()
            } else if std::fs::symlink_metadata(format!("/opt/homebrew/Caskroom/{}", n.replace(' ', "-"))).is_ok() {
                "Homebrew".to_string()
            } else {
                by.map_or_else(|| "installed by hand or by another installer".to_string(), |b| format!("downloaded with {b}"))
            };
            apps.push(json!({"name": stem, "path": path, "id": id, "version": version, "installed": added.trim(), "source": source, "publisher": publisher}));
        }
    }
    let default = user(&["/usr/bin/defaults", "read", "com.apple.LaunchServices/com.apple.launchservices.secure", "LSHandlers"]).map(|t| ls_default_browser(&t)).unwrap_or_default();
    let mut login = root(&["/usr/bin/sfltool", "dumpbtm"]).map(|t| btm_enabled(&t)).unwrap_or_default();
    for d in [format!("{home}/Library/LaunchAgents"), "/Library/LaunchAgents".to_string()] {
        // A launch agent left behind by an uninstalled app starts nothing (issue #52).
        login.extend(std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| autoheal_core::health::login_item_live(&e.path())).map(|e| e.file_name().to_string_lossy().into_owned()));
    }
    json!({"apps": apps, "default_browser": default, "login": login})
}

/// The bundle id that opens https links, from `defaults read ...launchservices.secure LSHandlers` (an array of dicts,
/// each with a nested LSHandlerPreferredVersions dict whose own LSHandlerRoleAll is "-").
pub fn ls_default_browser(text: &str) -> String {
    static ROLE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#"LSHandlerRoleAll = "?([^";]+)"?;"#).expect("the ROLE regex is valid"));
    let (mut depth, mut cur, mut items) = (0, String::new(), vec![]);
    for c in text.chars() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    items.push(std::mem::take(&mut cur));
                }
            }
            _ if depth > 0 => cur.push(c),
            _ => {}
        }
    }
    items
        .iter()
        .find(|i| i.contains("LSHandlerURLScheme = https;"))
        .and_then(|i| ROLE.captures_iter(i).map(|c| c[1].trim().to_string()).find(|r| r != "-"))
        .unwrap_or_default()
}

/// The enabled login and background items of `sfltool dumpbtm`: each one's name, identifiers and URL on one line.
pub fn btm_enabled(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut item: Vec<String> = vec![];
    let mut enabled = false;
    let mut flush = |item: &mut Vec<String>, enabled: &mut bool| {
        if *enabled && !item.is_empty() {
            out.push(item.join(" "));
        }
        item.clear();
        *enabled = false;
    };
    for l in text.lines().map(str::trim) {
        if l.starts_with('#') && l.ends_with(':') {
            flush(&mut item, &mut enabled);
        } else if let Some(d) = l.strip_prefix("Disposition:") {
            enabled = d.trim_start_matches([' ', '[']).split([',', ']']).next().is_some_and(|w| w.trim() == "enabled");
        } else if let Some((_, v)) = l.split_once(": ").filter(|(k, _)| ["Name", "Identifier", "URL", "Bundle Identifier", "Parent Identifier", "Developer Name"].contains(k)) {
            item.push(v.trim().to_string());
        }
    }
    flush(&mut item, &mut enabled);
    out
}

/// `@app-info` on Linux: packages (dpkg, snap, flatpak) whose name has `needle`, as root (`root`), the default browser
/// (`xdg-settings`, as the user: `user`) and the autostart entries.
pub fn linux_facts(needle: &str, home: &str, root: &mut Run, user: &mut Run) -> Value {
    let n = needle.to_lowercase().replace(' ', "-");
    let mut apps = vec![];
    for l in root(&["dpkg-query", "-W", "-f", "${Package}\t${Version}\n"]).unwrap_or_default().lines() {
        let mut f = l.split('\t');
        let (Some(p), v) = (f.next().filter(|p| p.to_lowercase().contains(&n)), f.next().unwrap_or("")) else { continue };
        let since = root(&["stat", "-c", "%y", &format!("/var/lib/dpkg/info/{p}.list")]).or_else(|_| root(&["sh", "-c", "stat -c %y /var/lib/dpkg/info/\"$0\":*.list", p])).unwrap_or_default();
        apps.push(json!({"name": p, "version": v, "installed": since.trim(), "source": "apt"}));
    }
    for l in root(&["snap", "list"]).unwrap_or_default().lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.first().is_some_and(|p| p.to_lowercase().contains(&n)) {
            apps.push(json!({"name": f[0], "version": f.get(1), "source": "snap", "publisher": f.get(4)}));
        }
    }
    for l in root(&["flatpak", "list", "--app", "--columns=application,name,version"]).unwrap_or_default().lines() {
        let f: Vec<&str> = l.split('\t').collect();
        if f.iter().take(2).any(|x| x.to_lowercase().contains(&n)) {
            apps.push(json!({"name": f.get(1).unwrap_or(&f[0]), "id": f[0], "version": f.get(2), "source": "flatpak"}));
        }
    }
    apps.truncate(5);
    let default = user(&["xdg-settings", "get", "default-web-browser"]).unwrap_or_default().trim().to_string();
    let login: Vec<String> = [format!("{home}/.config/autostart"), "/etc/xdg/autostart".to_string()]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| autoheal_core::health::login_item_live(&e.path())).map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    json!({"apps": apps, "default_browser": default, "login": login})
}

/// `@app-info` on Windows, run as SYSTEM: installed programs (machine and the signed-in user's Uninstall keys, Store
/// packages) whose name has `needle`, the user's https handler (UserChoice ProgId) and their startup entries (Run keys,
/// Startup folders). One JSON object. Leftovers of an uninstalled program (an Uninstall entry, Run value or shortcut
/// whose files are gone, `winlogic::GONE`) are left out: they are not the app (issue #52).
pub fn win_script(needle: &str) -> String {
    format!(
        r#"{GONE}
$n = {n}; $sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) {{ $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }}
$roots = @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall')
if ($sid) {{ $roots += "Registry::HKU\$sid\Software\Microsoft\Windows\CurrentVersion\Uninstall" }}
$apps = @(foreach ($r in $roots) {{ Get-ChildItem $r -EA SilentlyContinue | % {{ Get-ItemProperty $_.PSPath -EA SilentlyContinue }} | ? {{ $_.DisplayName -like "*$n*" -and -not (left $_) }} | % {{ @{{name="$($_.DisplayName)"; installed="$($_.InstallDate)"; publisher="$($_.Publisher)"; version="$($_.DisplayVersion)"; path="$($_.InstallLocation)"; source=$(if ($r -like 'Registry::HKU*') {{ 'installed for this user only' }} else {{ 'installed for all users' }})}} }} }})
$apps += @(Get-AppxPackage -AllUsers -Name "*$n*" -EA SilentlyContinue | ? {{ -not $_.IsFramework }} | % {{ @{{name="$($_.Name)"; installed=''; publisher="$($_.PublisherId)"; version="$($_.Version)"; path="$($_.InstallLocation)"; source='Microsoft Store'}} }})
$def = ''; $run = @(); $prof = $null
function links($d) {{ Get-ChildItem $d -File -EA SilentlyContinue | ? {{ $_.Name -ne 'desktop.ini' -and -not (lnkgone $_.FullName) }} | % {{ $_.Name }} }}
if ($sid) {{
  $def = "$((Get-ItemProperty "Registry::HKU\$sid\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice" -EA SilentlyContinue).ProgId)"
  $keys = @("Registry::HKU\$sid\Software\Microsoft\Windows\CurrentVersion\Run")
  $prof = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid" -EA SilentlyContinue).ProfileImagePath
  if ($prof) {{ $run += @(links "$prof\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup") }}
}} else {{ $keys = @() }}
$keys += @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run')
foreach ($k in $keys) {{ $i = Get-Item $k -EA SilentlyContinue; $pf = if ($k -like 'Registry::HKU*') {{ $prof }}
  if ($i) {{ $run += @($i.GetValueNames() | ? {{ $_ }} | % {{ $c = "$($i.GetValue($_, $null, 'DoNotExpandEnvironmentNames'))"; if (-not (gone $c $pf)) {{ "$_ $c" }} }}) }} }}
$run += @(links "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\StartUp")
@{{apps=$apps; default_browser=$def; login=$run}}"#,
        n = autoheal_core::q(needle),
        GONE = autoheal_core::winlogic::GONE
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_questions_name_the_app_in_every_language() {
        for (text, app) in [
            ("what is comet browser", "comet browser"),
            ("What's Comet?", "Comet"),
            ("cos'è comet browser", "comet browser"),
            ("che cos'è Comet?", "Comet"),
            ("Was ist Comet Browser?", "Comet Browser"),
            ("что такое comet browser", "comet browser"),
            ("I don't remember installing comet browser", "comet browser"),
            ("non ricordo di aver installato comet browser", "comet browser"),
            ("Ich habe Comet nie installiert", "Comet"),
            ("я не устанавливал Comet", "Comet"),
        ] {
            assert_eq!(asked(text).as_deref(), Some(app), "{text}");
        }
        for text in ["what is wrong with my wifi", "what is my IP address", "what is the default printer", "was ist los", "что это", "what is this", "my wifi doesn't work", "cos'è successo", "what is using my disk"] {
            assert_eq!(asked(text), None, "{text}");
        }
        assert!(forgot("I don't remember installing comet browser") && !forgot("what is comet browser"));
        assert_eq!(needle("comet browser"), "comet");
    }

    #[test]
    fn facts_are_checked_against_the_app() {
        let raw = json!({"apps": [{"name": "Comet", "id": "ai.perplexity.comet", "installed": "2026-11-28 10:12:01 +0000", "source": "downloaded with Safari"}], "default_browser": "ai.perplexity.comet", "login": ["Comet 2.ai.perplexity.comet.helper file:///Applications/Comet.app/"]});
        let mut exec = |a: &[String]| {
            assert_eq!(a, ["@app-info", "comet"]);
            Ok(raw.to_string())
        };
        let today = crate::updates::day("2026-12-01").unwrap();
        let r = app_info(&json!({"name": "comet browser"}), &mut exec, today);
        assert_eq!((r["installed"].as_bool(), r["default_browser"].as_bool(), r["opens_at_login"].as_bool()), (Some(true), Some(true), Some(true)), "{r}");
        assert_eq!((r["apps"][0]["installed"].as_str(), r["apps"][0]["days_ago"].as_u64()), (Some("2026-11-28"), Some(3)));
        let mut none = |_: &[String]| Ok(r#"{"apps": [], "default_browser": "com.apple.safari", "login": []}"#.to_string());
        let r = app_info(&json!({"name": "Comet"}), &mut none, today);
        assert_eq!((r["installed"].as_bool(), r["default_browser"].as_bool()), (Some(false), Some(false)));
        assert!(app_info(&json!({"name": "a;rm -rf /"}), &mut none, today)["error"].is_string());
        assert_eq!((date("20261128", today), date("2026-12-02 08:00:00 +0000", today)), ("2026-11-28".to_string(), String::new()));
        assert_eq!(remove_steps(Os::MacOs, "Comet", true, true).len(), 3);
    }

    /// Gate 0.7.0, comet-info-macos@it: "installato di recente" with the date in app_info's facts.
    #[test]
    fn the_install_date_is_added_when_the_answer_has_neither_date_nor_age() {
        let facts = json!({"apps": [{"name": "Comet", "installed": "2026-11-08", "days_ago": 23}]});
        let line = Some("Installed on 8 November 2026.".to_string());
        for s in ["Comet è un browser web. Questo computer lo ha installato di recente, scaricato con Safari.", "Comet is a browser. It was installed recently."] {
            assert_eq!(install_line(s, &facts), line, "{s}");
        }
        for s in ["Installed on 8 Nov.", "Installato l'08/11/2026.", "It was installed 23 days ago.", "Installato tre settimane fa.", "Vor drei Wochen installiert.", "Установлен 23 дня назад.", "Installed three weeks ago."] {
            assert_eq!(install_line(s, &facts), None, "{s}");
        }
        assert_eq!(install_line("Comet is a browser.", &json!({"apps": [{"installed": ""}]})), None);
        assert_eq!(install_line("Comet is a browser.", &json!({"apps": []})), None);
        assert_eq!(autoheal_core::i18n::tr("Comet è un browser web. Installed on 28 November 2026.", "it"), "Comet è un browser web. Installato il 28 novembre 2026.");
        assert_eq!(autoheal_core::i18n::tr("Installed on 1 December 2026.", "de"), "Installiert am 1. Dezember 2026.");
        assert_eq!(autoheal_core::i18n::tr("Installed on 28 November 2026.", "ru"), "Установлено 28 ноября 2026 г.");
    }

    #[test]
    fn mac_default_browser_and_login_items_parse() {
        let ls = r#"(
        {
        LSHandlerContentType = "public.html";
        LSHandlerRoleAll = "com.apple.safari";
    },
        {
        LSHandlerPreferredVersions =         {
            LSHandlerRoleAll = "-";
        };
        LSHandlerRoleAll = "ai.perplexity.comet";
        LSHandlerURLScheme = https;
    }
)"#;
        assert_eq!(ls_default_browser(ls), "ai.perplexity.comet");
        let btm = " #1:\n                 Name: Comet\n          Disposition: [enabled, allowed, visible, notified] (0xb)\n           Identifier: 2.ai.perplexity.comet\n #2:\n                 Name: Old\n          Disposition: [disabled, allowed, visible, notified] (0xa)\n           Identifier: 2.com.old\n";
        assert_eq!(btm_enabled(btm), ["Comet 2.ai.perplexity.comet"]);
    }
}
