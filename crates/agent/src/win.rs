//! The real Windows PC as an agent `Machine`: engine probes/fixes as typed tools, PowerShell with
//! a timeout, and one journal for the whole agent run (rules fixes included) so
//! `autoheal rollback <run_id>` undoes everything.

use crate::agent::{Machine, Outcome};
use autoheal_core::engine::{Fix, FixOutcome, Host, Probe, Progress};
use autoheal_core::journal::{EntryStatus, Journal, Undo};
use autoheal_core::win::probes::{HOSTS, PROBE_HOST, PROBES, reachable, url_hostport};
use autoheal_core::win::{self, Ctx, audio, battery, bluetooth, camera, display, dispatch::online, driver, fixes::FIXES, keyboard, printer, ps, ps_json, q};
use autoheal_core::browsers::Media;
use autoheal_core::winlogic::ps_items;
use autoheal_core::{Action, ActionStatus, Finding, NeedsUser, Report, Status};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct WinMachine<'p> {
    pub run_id: String,
    pub journal: Journal,
    ctx: Ctx,
    iface: Option<String>,
    /// Rules reports and agent actions, for the saved report.
    pub actions: Vec<Action>,
    pub findings: Vec<Finding>,
    /// Plain-language progress for the GUI (never commands).
    pub progress: Option<Progress<'p>>,
    /// The GUI that asked, for the `ui` tool (None: no window to operate apps from).
    pub ui: Option<crate::ui::Bridge<'p>>,
    /// Rules runs of other categories keep their own journals; `rollback` undoes those too.
    sub_runs: Vec<String>,
}

const PS_TIMEOUT: Duration = Duration::from_secs(60);
const OUTPUT_MAX: usize = 4000;
/// Output parsed here, not shown to the model (a user's process list runs past OUTPUT_MAX): bounded only against a runaway.
const READ_MAX: usize = 16 << 20;

impl WinMachine<'_> {
    pub fn new(iface: Option<String>) -> Result<Self, String> {
        win::dispatch::secure_data_dir()?;
        let run_id = autoheal_core::new_run_id();
        let journal = Journal::new(&run_id, Some(autoheal_core::data_dir().join("journal")));
        Ok(WinMachine { run_id, journal, ctx: Ctx::new(iface.clone(), HashMap::new()), iface, actions: vec![], findings: vec![], progress: None, ui: None, sub_runs: vec![] })
    }

    fn say(&mut self, step: &str) {
        if let Some(p) = self.progress.as_mut() {
            p(step, None); // an agent run has no real percentage
        }
    }

    /// Every probe in layer order without stopping (later probes read state earlier ones set).
    fn walk(&mut self) -> Vec<(&'static str, Vec<Finding>)> {
        PROBES.iter().map(|p| (p.name, (p.run)(&mut self.ctx))).collect()
    }

    /// Records `undo`, runs `apply`, and marks the entry; the action goes into the report.
    fn journaled(&mut self, fix: &str, undo: Undo, apply: impl FnOnce() -> Result<String, String>) -> Value {
        let id = match self.journal.record(fix, undo) {
            Ok(id) => id,
            Err(e) => return json!({"outcome": "failed", "summary": format!("Could not save the undo record, so nothing was changed ({e}).")}),
        };
        let r = apply();
        self.journal.mark(&id, if r.is_ok() { EntryStatus::Applied } else { EntryStatus::Failed });
        let (status, summary) = match r {
            Ok(s) => (ActionStatus::Applied, s),
            Err(e) => (ActionStatus::Failed, e),
        };
        self.actions.push(Action { fix: fix.into(), status, journal_id: Some(id.clone()), summary: summary.clone() });
        json!({"outcome": if status == ActionStatus::Applied { "applied" } else { "failed" }, "summary": summary, "journal_id": id})
    }

    fn apply_fix(&mut self, name: &str) -> Value {
        let Some(fix) = FIXES.iter().find(|f| f.name == name) else { return json!({"error": format!("unknown fix {name}")}) };
        // Fixes act on what the probes found (target SSID, bad rules, ...). One that may undo the user's own setting
        // only asks; the yes goes to the internet rules.
        let found: Vec<Finding> = self.walk().into_iter().flat_map(|(_, f)| f).collect();
        let mut r = self.outcome_of(fix.name, |c, j| crate::gated(&win::rules(), fix, &found, c, j));
        r["category"] = json!("internet");
        r
    }

    /// A category's fix after its own probe (which tells it what is wrong: which switches are off, the radio state).
    fn category_fix(&mut self, probes: &[Probe<Ctx>], fixes: &[Fix<Ctx>], probe: &str, fix: &str) -> Value {
        if let Some(p) = probes.iter().find(|p| p.name == probe) {
            (p.run)(&mut self.ctx);
        }
        match fixes.iter().find(|f| f.name == fix) {
            Some(f) => self.run_fix(f),
            None => json!({"error": format!("{fix} missing")}),
        }
    }

    fn run_fix(&mut self, fix: &Fix<Ctx>) -> Value {
        self.outcome_of(fix.name, fix.run)
    }

    /// Runs one journaled change and reports it like an engine fix (action in the report, journal entries marked).
    fn outcome_of(&mut self, name: &str, run: impl FnOnce(&mut Ctx, &mut Journal) -> FixOutcome) -> Value {
        let before = self.journal.entries.len();
        let outcome = run(&mut self.ctx, &mut self.journal);
        let ids: Vec<String> = self.journal.entries[before..].iter().map(|e| e.journal_id.clone()).collect();
        let failed = matches!(outcome, FixOutcome::Failed(_));
        for id in &ids {
            self.journal.mark(id, if failed { EntryStatus::Failed } else { EntryStatus::Applied });
        }
        let mut ask = Value::Null;
        let (kind, summary, status) = match outcome {
            FixOutcome::Applied(s) => ("applied", s, ActionStatus::Applied),
            FixOutcome::NeedsReboot(s) => ("needs_reboot", s, ActionStatus::Applied),
            FixOutcome::Skipped(s) => ("skipped", s, ActionStatus::Skipped),
            FixOutcome::Failed(s) => ("failed", s, ActionStatus::Failed),
            FixOutcome::NeedsUser(n) => {
                ask = json!({"kind": n.kind, "prompt": n.prompt, "options": n.options});
                ("needs_user", n.prompt, ActionStatus::Skipped)
            }
        };
        self.actions.push(Action { fix: name.into(), status, journal_id: ids.last().cloned(), summary: summary.clone() });
        json!({"outcome": kind, "summary": summary, "needs_user": ask})
    }

    /// `category_fix` for a category's tool; a question it asks carries the category, whose rules take the answer.
    fn tool_fix(&mut self, category: &str, probes: &[Probe<Ctx>], fixes: &[Fix<Ctx>], probe: &str, fix: &str) -> Value {
        let mut r = self.category_fix(probes, fixes, probe, fix);
        r["category"] = json!(category);
        r
    }

    /// `app_media_access`'s commands (`media`): the consent store read as SYSTEM (the user's hive under HKU\SID); the
    /// privacy switches by their own fixes (journaled there, as the signed-in user); the app's own key set to Allow in
    /// that hive, journaled with its old value.
    fn media_exec(&mut self, a: &[String]) -> Result<String, String> {
        use crate::media::{Device, set_script};
        let dev = if a.get(1).map(String::as_str) == Some("webcam") { Device::Camera } else { Device::Mic };
        match a[0].as_str() {
            "@consent" => ps_json(&crate::media::consent_script(dev)).map(|v| v.to_string()),
            // Whether the app is installed at all (`appinfo::win_script`, read-only).
            "@app-info" if a.len() == 2 => ps_json(&crate::appinfo::win_script(&a[1])).map(|v| v.to_string()),
            "@switches" => {
                let r = match dev {
                    Device::Mic => self.category_fix(audio::PROBES, audio::FIXES, "microphone_privacy", "allow_microphone"),
                    Device::Camera => self.category_fix(camera::PROBES, camera::FIXES, "camera_privacy", "allow_camera"),
                };
                if matches!(r["outcome"].as_str(), Some("applied" | "skipped")) { Ok(String::new()) } else { Err(r["summary"].as_str().unwrap_or("").into()) }
            }
            "@allow" if a.len() == 5 => {
                let (Some(set), Some(undo)) = (set_script(dev, &a[2], &a[3], "Allow"), set_script(dev, &a[2], &a[3], &a[4])) else { return Err("not a consent key".into()) };
                let r = self.journaled("app_media_access", Undo::Ps { script: undo }, || ps(&set).map(|_| "Allowed the app to use it.".into()));
                if r["outcome"] == "applied" { Ok(String::new()) } else { Err(r["summary"].as_str().unwrap_or("").into()) }
            }
            _ => Err(a[0].clone()),
        }
    }

    /// `rollback_driver`: one device by instance id, or the most recently updated device of a kind.
    fn rollback_driver(&mut self, device: &str) -> Value {
        let devs = driver::devices();
        let d = devs.iter().find(|d| d.id.eq_ignore_ascii_case(device)).or_else(|| devs.iter().filter(|d| d.kind == device).max_by_key(|d| d.installed.unwrap_or(0)));
        let Some(d) = d else { return json!({"outcome": "failed", "summary": format!("No device {device} found.")}) };
        let v = json!({"id": d.id, "name": d.name, "kind": d.kind, "problem": d.problem, "inf": d.inf, "version": d.version, "provider": d.provider});
        self.outcome_of("rollback_driver", |_, j| driver::rollback_device(j, &v))
    }

    /// The category fix for one browser and one site; a close question it must ask carries the category (audio for the
    /// microphone, camera), whose rules take the yes.
    fn allow_site_media(&mut self, args: &Value) -> Value {
        if args["allow"] == true {
            let (browser, hosts, kinds) = crate::agent::allow_args(args);
            if browser.is_empty() || hosts.is_empty() || kinds.is_empty() {
                return json!({"error": "allow needs browser, a website such as https://meet.google.com, and kind"});
            }
            let agreed = args["agreed"] == true;
            let mut r = self.outcome_of("allow_site_media", |_, j| win::browser::allow(j, &browser, &hosts, &kinds, agreed));
            r["category"] = json!(if kinds == [Media::Camera] { "camera" } else { "audio" });
            return r;
        }
        let (m, category) = match args["kind"].as_str() {
            Some("microphone") => (Media::Mic, "audio"),
            Some("camera") => (Media::Camera, "camera"),
            _ => return json!({"error": "kind must be microphone or camera"}),
        };
        let Some(host) = args["origin"].as_str().and_then(autoheal_core::browsers::origin_host) else { return json!({"error": "origin must be a website such as https://meet.google.com"}) };
        let browser = args["browser"].as_str().unwrap_or("").trim().to_string();
        if browser.is_empty() {
            return json!({"error": "browser is required"});
        }
        let mut r = self.outcome_of("allow_site_media", |c, j| win::browser::unblock(&c.answers, j, m, "allow_site_media", Some(&browser), Some(&host)));
        r["category"] = json!(category);
        r
    }

    fn hosts_remove_entry(&mut self, domain: &str) -> Value {
        let d = domain.trim().trim_start_matches("*.").to_ascii_lowercase();
        if d.is_empty() || !d.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return json!({"error": "domain must be a plain host name"});
        }
        let Ok(text) = std::fs::read_to_string(HOSTS) else { return json!({"outcome": "failed", "summary": "Could not read the hosts file."}) };
        let hit = |l: &str| {
            let code = l.split('#').next().unwrap_or("");
            code.split_whitespace().skip(1).any(|h| {
                let h = h.to_ascii_lowercase();
                h == d || h.ends_with(&format!(".{d}"))
            })
        };
        if !text.lines().any(hit) {
            return json!({"outcome": "skipped", "summary": format!("The hosts file has no entry for {d}.")});
        }
        let backup = autoheal_core::data_dir().join("backup").join(format!("hosts-{}-{}.bak", autoheal_core::file_id(&self.run_id), self.journal.entries.len()));
        if std::fs::create_dir_all(backup.parent().unwrap()).and_then(|_| std::fs::write(&backup, &text)).is_err() {
            return json!({"outcome": "failed", "summary": "Could not back up the hosts file, so it was left alone."});
        }
        let undo = Undo::File { path: HOSTS.into(), backup: backup.to_string_lossy().into() };
        self.journaled("hosts_remove_entry", undo, || {
            let out: Vec<String> = text.lines().map(|l| if hit(l) { format!("# [autoheal disabled] {l}") } else { l.to_string() }).collect();
            std::fs::write(HOSTS, out.join("\r\n") + "\r\n").map_err(|e| format!("Could not update the hosts file: {e}"))?;
            let _ = ps("Clear-DnsClientCache");
            Ok(format!("Disabled hosts file entries for {d}."))
        })
    }

    /// Default routes into a virtual (VPN) adapter, when the internet fails through the default route but works when
    /// sent out of a physical adapter: that difference is what makes the VPN route stale. Also puts manual interface
    /// metrics on those adapters back to automatic.
    fn fix_vpn_routes(&mut self) -> Value {
        if online() {
            return json!({"outcome": "skipped", "summary": "The internet works, so VPN settings were left alone."});
        }
        let v = ps_json(
            r#"$hw = @(Get-NetAdapter -EA SilentlyContinue | ? { $_.HardwareInterface -and $_.Status -eq 'Up' } | % { [int]$_.ifIndex })
$virt = @(Get-NetAdapter -IncludeHidden -EA SilentlyContinue | ? { -not $_.HardwareInterface } | % { [int]$_.ifIndex })
$def = '0.0.0.0/0','0.0.0.0/1','128.0.0.0/1','::/0','::/1','8000::/1'
$per = @(Get-NetRoute -PolicyStore PersistentStore -EA SilentlyContinue | % { "$($_.DestinationPrefix)|$($_.ifIndex)|$($_.NextHop)" })
$r = @(Get-NetRoute -EA SilentlyContinue | ? { $virt -contains [int]$_.ifIndex -and $def -contains $_.DestinationPrefix } | % { @{prefix=$_.DestinationPrefix; idx=[int]$_.ifIndex; hop=$_.NextHop; metric=[int]$_.RouteMetric; persistent=($per -contains "$($_.DestinationPrefix)|$($_.ifIndex)|$($_.NextHop)")} })
$ri = @($r | % { $_.idx })
@{r=$r; ips=@(Get-NetIPAddress -AddressFamily IPv4 -EA SilentlyContinue | ? { $hw -contains [int]$_.InterfaceIndex -and $_.PrefixOrigin -ne 'WellKnown' } | % { $_.IPAddress });
  m=@(Get-NetIPInterface -EA SilentlyContinue | ? { $ri -contains [int]$_.ifIndex -and "$($_.AutomaticMetric)" -eq 'Disabled' } | % { @{idx=[int]$_.ifIndex; af="$($_.AddressFamily)"; metric=[int]$_.InterfaceMetric} })}"#,
        )
        .unwrap_or_default();
        let routes = ps_items(&v["r"]);
        if routes.is_empty() {
            return json!({"outcome": "skipped", "summary": "No VPN connection is taking over the internet traffic."});
        }
        let bypass = ps_items(&v["ips"]).iter().filter_map(|i| i.as_str()?.parse().ok()).any(|ip| reachable(&format!("{PROBE_HOST}:80"), Some(ip)));
        if !bypass {
            return json!({"outcome": "skipped", "summary": "The internet doesn't work on the network itself either, so the VPN is not the cause."});
        }
        let s = |x: &Value, k: &str| q(x[k].as_str().unwrap_or(""));
        let metrics = ps_items(&v["m"]);
        // New-NetRoute writes both stores by default; ActiveStore only for routes that were not persistent.
        let undo = routes
            .iter()
            .map(|r| format!("New-NetRoute -DestinationPrefix {} -InterfaceIndex {} -NextHop {} -RouteMetric {}{} -EA SilentlyContinue | Out-Null", s(r, "prefix"), r["idx"], s(r, "hop"), r["metric"], if r["persistent"] == true { "" } else { " -PolicyStore ActiveStore" }))
            .chain(metrics.iter().map(|m| format!("Set-NetIPInterface -InterfaceIndex {} -AddressFamily {} -InterfaceMetric {}", m["idx"], s(m, "af"), m["metric"])))
            .collect::<Vec<_>>()
            .join("\n");
        let apply = routes
            .iter()
            .map(|r| format!("Remove-NetRoute -DestinationPrefix {} -InterfaceIndex {} -NextHop {} -Confirm:$false", s(r, "prefix"), r["idx"], s(r, "hop")))
            .chain(metrics.iter().map(|m| format!("Set-NetIPInterface -InterfaceIndex {} -AddressFamily {} -AutomaticMetric Enabled", m["idx"], s(m, "af"))))
            .collect::<Vec<_>>()
            .join("\n");
        self.journaled("fix_vpn_routes", Undo::Ps { script: undo }, || {
            ps(&apply)?;
            std::thread::sleep(Duration::from_secs(3));
            Ok(if online() { "Removed leftovers of a VPN connection that were blocking the internet." } else { "Removed leftovers of a VPN connection, but the internet still doesn't work." }.into())
        })
    }

    /// DNS-over-HTTPS servers set to encrypted-only (AutoUpgrade on, no UDP fallback) whose template host doesn't answer:
    /// Windows then can't look up names at all. Turns the documented UDP fallback on for those servers only.
    fn fix_dns_over_https(&mut self) -> Value {
        let v = ps_json("@{s=@(Get-DnsClientDohServerAddress -EA SilentlyContinue | ? { $_.AutoUpgrade -and -not $_.AllowFallbackToUdp } | % { @{server=$_.ServerAddress; template=$_.DohTemplate} })}").unwrap_or_default();
        let dead: Vec<Value> = ps_items(&v["s"]).iter().filter(|x| url_hostport(x["template"].as_str().unwrap_or("")).is_none_or(|hp| !reachable(&hp, None))).cloned().collect();
        if dead.is_empty() {
            return json!({"outcome": "skipped", "summary": "Secure name lookup (DNS over HTTPS) is set up in a way that works."});
        }
        let s = |x: &Value, k: &str| q(x[k].as_str().unwrap_or(""));
        // Set-DnsClientDohServerAddress resets omitted switches to false, so all three are always passed.
        let set = |fallback: bool| dead.iter().map(|x| format!("Set-DnsClientDohServerAddress -ServerAddress {} -DohTemplate {} -AutoUpgrade $true -AllowFallbackToUdp ${fallback} | Out-Null", s(x, "server"), s(x, "template"))).collect::<Vec<_>>().join("\n");
        let apply = set(true) + "\nClear-DnsClientCache";
        self.journaled("fix_dns_over_https", Undo::Ps { script: set(false) + "\nClear-DnsClientCache" }, || {
            ps(&apply).map(|_| "Secure name lookup could not reach its server, so websites could not be found. Windows may now use normal name lookup when the secure one does not answer.".into())
        })
    }

    /// Starts Windows Time and resyncs; w32tm won't step a clock that is off by more than its correction limit
    /// (15 h by default), so a clock still off afterwards is set from the HTTP Date of the connectivity-check site.
    /// The journal undoes only the service change: the correct time is never put back.
    fn resync_clock(&mut self) -> Value {
        let v = ps_json(r#"$s = Get-Service W32Time; @{status="$($s.Status)"; start="$($s.StartType)"}"#).unwrap_or_default();
        let Some(start) = v["start"].as_str().filter(|s| !s.is_empty()) else {
            return json!({"outcome": "failed", "summary": "The Windows Time service is missing."});
        };
        let stop = if v["status"] == "Running" { "" } else { "\nStop-Service W32Time -Force" };
        let script = format!(
            r#"if ((Get-Service W32Time).StartType -eq 'Disabled') {{ Set-Service W32Time -StartupType Manual }}
Start-Service W32Time
w32tm.exe /resync /rediscover | Out-Null
Start-Sleep 2
$d = (Invoke-WebRequest -UseBasicParsing -Method Head -TimeoutSec 10 http://{PROBE_HOST}/connecttest.txt).Headers['Date']
$off = ([DateTimeOffset]::ParseExact($d, 'r', [Globalization.CultureInfo]::InvariantCulture).UtcDateTime - [DateTime]::UtcNow).TotalSeconds
if ([math]::Abs($off) -gt 120) {{ Set-Date -Adjust ([TimeSpan]::FromSeconds($off)) | Out-Null }}
[int]$off"#
        );
        self.journaled("resync_clock", Undo::Ps { script: format!("Set-Service W32Time -StartupType {}{stop}", q(start)) }, || {
            let off: i64 = ps(&script)?.trim().parse().unwrap_or(0);
            Ok(if off.abs() > 120 { format!("The clock was {} minutes off; it shows the right time again.", off.abs() / 60) } else { "The clock is set to the right time from the internet.".into() })
        })
    }

    fn firewall_disable_rule(&mut self, name: &str) -> Value {
        let exists = ps(&format!("Get-NetFirewallRule -Name {} -EA Stop | Out-Null", q(name))).is_ok();
        if !exists {
            return json!({"outcome": "failed", "summary": "No firewall rule with that Name (use the Name property, not DisplayName)."});
        }
        let undo = Undo::Ps { script: format!("Enable-NetFirewallRule -Name {}", q(name)) };
        let n = name.to_string();
        self.journaled("firewall_disable_rule", undo, || ps(&format!("Disable-NetFirewallRule -Name {}", q(&n))).map(|_| "Turned off a firewall rule that blocked a program.".to_string()))
    }

    /// Saved like an engine run, so history and `autoheal rollback <run_id>` work.
    pub fn report(&self, o: &Outcome) -> Report {
        let r = self.result(o);
        let _ = autoheal_core::save_report(&autoheal_core::reports_dir(), &r);
        r
    }

    /// The run's result without saving it to history (lab tool calls; the journal still allows rollback).
    pub fn result(&self, o: &Outcome) -> Report {
        let status = match o.status.as_str() {
            "fixed" => Status::Fixed,
            "healthy" => Status::Healthy,
            "not_your_fault" => Status::NotYourFault,
            "needs_user" => Status::NeedsUser,
            "needs_reboot" => Status::NeedsReboot,
            _ => Status::Failed,
        };
        let needs_user = o.needs_user.as_ref().and_then(|v| serde_json::from_value::<NeedsUser>(v.clone()).ok());
        Report {
            run_id: self.run_id.clone(),
            category: o.category.clone(),
            status,
            summary: o.summary.clone(),
            root_cause: o.root_cause.clone(),
            findings: self.findings.clone(),
            actions: self.actions.clone(),
            needs_user,
            steps_for_user: o.steps_for_user.clone(),
            tips: o.tips.clone(),
            os_limit: o.os_limit,
            user: None,
            stopped: false,
            details: o.details.clone(),
            steps_reason: o.steps_reason.clone(),
        }
    }
}

impl Machine for WinMachine<'_> {
    fn history(&mut self) -> Vec<autoheal_core::Report> {
        crate::past::saved()
    }

    fn gateway(&mut self) -> Option<std::net::Ipv4Addr> {
        let (code, out) = run_ps("(Get-NetRoute -DestinationPrefix '0.0.0.0/0' -EA 0 | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1).NextHop", 200);
        (code == 0).then(|| out.trim().parse().ok()).flatten()
    }

    /// Windows' cost of the internet connection (read only), else a phone's gateway (`net::on_hotspot`).
    fn hotspot(&mut self) -> Option<bool> {
        let (code, out) = run_ps(
            "$p = [Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime]::GetInternetConnectionProfile()\nif ($p) { $c = $p.GetConnectionCost(); \"$($c.NetworkCostType) $($c.Roaming)\" }",
            200,
        );
        let metered = (code == 0).then(|| autoheal_core::net::windows_metered(&out)).flatten();
        autoheal_core::net::on_hotspot(metered, self.gateway())
    }

    fn tools(&self) -> Vec<Value> {
        crate::typed_tools()
    }

    fn ui(&mut self, req: &Value) -> Result<Value, String> {
        let r = self.ui.as_mut().ok_or("no Autoheal window to operate apps from")?(req)?;
        crate::ui::record(&mut self.journal, &mut self.actions, req, &r);
        Ok(r)
    }

    fn ui_on(&self) -> bool {
        self.ui.is_some()
    }

    fn ui_mark(&mut self, restore: &Value, waiting: bool) {
        crate::ui::mark(&mut self.journal, &mut self.actions, restore, waiting);
    }

    /// The console user's Personalize key (the service runs as SYSTEM: their hive under HKU). A value Windows has not
    /// written yet means light, its default.
    fn light_theme(&mut self) -> Option<(bool, bool)> {
        let v = ps_json(
            r#"$sid = $null; $u = (Get-CimInstance Win32_ComputerSystem).UserName
if ($u) { $sid = ([Security.Principal.NTAccount]$u).Translate([Security.Principal.SecurityIdentifier]).Value }
if (-not $sid) { return @{sid=$null} }
$k = Get-ItemProperty "Registry::HKU\$sid\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize" -EA SilentlyContinue
@{sid=$sid; apps="$($k.AppsUseLightTheme)"; system="$($k.SystemUsesLightTheme)"}"#,
        )
        .ok()?;
        v["sid"].as_str()?;
        let light = |k: &str| v[k].as_str().is_none_or(|s| s.trim() != "0");
        Some((light("apps"), light("system")))
    }

    fn run_rules(&mut self, category: &str, fix: bool) -> Value {
        self.say("Running Autoheal's standard checks");
        if category == "phone" {
            return crate::phone_android::check(&mut |s| self.say(s));
        }
        let r = if category == "internet" {
            // In-process with this run's journal: one rollback covers rules and agent changes.
            let rules = win::rules();
            let e = win::engine(&rules);
            if fix { e.fix(&mut self.ctx, &self.run_id.clone(), &mut self.journal, &mut |_, _| {}) } else { e.report_diagnosis(&mut self.ctx, &self.run_id.clone(), &mut |_, _| {}) }
        } else {
            // Other categories own their engines; their changes go to their own run's journal.
            match win::dispatch::dispatch(if fix { "fix" } else { "diagnose" }, &json!({"category": category, "iface": self.iface}), &mut |_, _| {}) {
                Ok(v) => {
                    self.sub_runs.extend(v["run_id"].as_str().map(String::from));
                    return v;
                }
                Err(e) => return json!({"category": category, "status": "failed", "summary": e, "findings": [], "actions": []}),
            }
        };
        if self.findings.is_empty() {
            self.findings = r.findings.clone();
        }
        self.actions.extend(r.actions.clone());
        serde_json::to_value(r).unwrap_or_default()
    }

    fn call(&mut self, name: &str, args: &Value) -> Value {
        let step = match name {
            "run_probes" => "Checking the network step by step".to_string(),
            "apply_fix" => FIXES.iter().find(|f| Some(f.name) == args["name"].as_str()).map_or("Applying a repair".into(), |f| f.description.to_string()),
            _ => crate::tool_step(name).to_string(),
        };
        self.say(&step);
        match name {
            crate::space::FIND | crate::space::TRASH => crate::space::os_call(self.os(), name, args, &mut self.journal, &mut self.actions),
            "find_deleted" | "restore_deleted" => {
                let progress = &mut self.progress;
                crate::recover::os_call(name, args, &mut self.journal, &mut self.actions, &mut |s, n| {
                    if let Some(p) = progress.as_mut() {
                        p(s, n);
                    }
                })
            }
            "run_probes" => {
                let want: Vec<String> = serde_json::from_value(args["names"].clone()).unwrap_or_default();
                let all = self.walk();
                json!(all.into_iter().filter(|(n, _)| want.is_empty() || want.iter().any(|w| w == n)).map(|(n, f)| json!({"probe": n, "findings": f})).collect::<Vec<_>>())
            }
            "apply_fix" => self.apply_fix(args["name"].as_str().unwrap_or("")),
            "hosts_remove_entry" => self.hosts_remove_entry(args["domain"].as_str().unwrap_or("")),
            "firewall_disable_rule" => self.firewall_disable_rule(args["name"].as_str().unwrap_or("")),
            "fix_vpn_routes" => self.fix_vpn_routes(),
            "allow_microphone" => self.category_fix(audio::PROBES, audio::FIXES, "microphone_privacy", "allow_microphone"),
            "bluetooth_on" => self.category_fix(bluetooth::PROBES, bluetooth::FIXES, "bluetooth_radio", "bluetooth_on"),
            "camera_on" => {
                let a = self.tool_fix("camera", camera::PROBES, camera::FIXES, "camera_privacy", "allow_camera");
                let b = self.tool_fix("camera", camera::PROBES, camera::FIXES, "camera_device", "enable_camera");
                json!({"privacy": a, "device": b})
            }
            "fix_rotation" => self.tool_fix("display", display::PROBES, display::FIXES, "display_screens", "fix_rotation"),
            "reset_accessibility_toggle" => self.tool_fix("keyboard", keyboard::PROBES, keyboard::FIXES, "accessibility", "reset_accessibility_toggle"),
            "rollback_driver" => self.rollback_driver(args["device"].as_str().unwrap_or("")),
            "battery_report" => battery::summary(&mut self.ctx),
            "antivirus_status" => win::slow::antivirus_status(),
            "reset_battery_driver" => self.tool_fix("battery", battery::PROBES, battery::FIXES, "battery_device", "reset_battery_driver"),
            "choose_default_printer" => self.tool_fix("printer", printer::PROBES, printer::FIXES, "default_printer", "choose_default_printer"),
            "printer_report" => json!({"findings": printer::PROBES.iter().flat_map(|p| (p.run)(&mut self.ctx)).collect::<Vec<_>>()}),
            "printer_default_mode" => {
                let Some(mode) = args["mode"].as_str().and_then(autoheal_core::winlogic::PrinterMode::parse) else {
                    return json!({"error": "mode must be windows_manages, fixed or decoy"});
                };
                // `agreed` is only ever the user's yes, passed by the service (`answer_printer_mode`): the agent strips it.
                let agreed = args["agreed"] == true;
                let mut r = self.outcome_of("printer_default_mode", |_, j| printer::set_mode(j, mode, args["printer"].as_str(), agreed));
                r["category"] = json!("printer");
                r
            }
            "browser_media_permissions" => win::browser::summary(),
            "allow_site_media" => self.allow_site_media(args),
            "fix_dns_over_https" => self.fix_dns_over_https(),
            "resync_clock" => self.resync_clock(),
            "repair_app" | "system_file_repair" => self.repair(name, args),
            "check_updates" => crate::updates::report(&update_state()),
            crate::uptodate::TOOL => crate::uptodate::report(&uptodate_facts(), crate::updates::today()),
            "watch_connection" => crate::watch_call(args, || autoheal_core::watch::start(autoheal_core::run_user())),
            "watch_result" => crate::watch_result(),
            "wifi_speed" => win::dispatch::dispatch("diagnose", &crate::speed_request(&self.iface), &mut |_, _| {}).unwrap_or_else(|e| json!({"error": e})),
            "start_updates" => {
                let agreed = args["agreed"] == true;
                if agreed {
                    self.say(crate::tool_step(name));
                }
                // reg.exe, sc.exe and UsoClient.exe as SYSTEM; UsoClient only starts the scan and returns.
                let r = crate::updates::start(crate::agent::Os::Windows, &update_state(), args, &mut |a: &[String]| repair_exec(a, 300));
                if agreed {
                    let status = if r["outcome"] == "applied" { ActionStatus::Applied } else { ActionStatus::Failed };
                    self.actions.push(Action { fix: "start_updates".into(), status, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            // Read-only, as SYSTEM: the user's own keys under HKU\SID (`appinfo::win_script`).
            "app_info" => crate::appinfo::app_info(args, &mut |a: &[String]| match (a[0].as_str(), a.get(1)) {
                ("@app-info", Some(n)) => ps_json(&crate::appinfo::win_script(n)).map(|v| v.to_string()),
                _ => Err(a[0].clone()),
            }, crate::updates::today()),
            "app_media_access" => {
                if args["agreed"] == true {
                    self.say(crate::tool_step(name));
                }
                crate::media::app_media_access(crate::agent::Os::Windows, args, &mut |a: &[String]| self.media_exec(a), Duration::ZERO)
            }
            // Read only: what an open app the user names shows in a popup (issue #40), for the diagnosis.
            // Without the GUI no popup can be read: not even the process list.
            "app_popups" if self.ui.is_none() => json!({"popups": []}),
            "app_popups" => crate::repair::app_popups(args["text"].as_str().unwrap_or(""), &mut |a: &[String]| crate::ui::popup_exec(&mut self.ui, a, &mut close_exec)),
            "open_app" => {
                let r = crate::repair::open_app(args, &mut launch_exec);
                if r["outcome"] == "applied" {
                    self.actions.push(Action { fix: "open_app".into(), status: ActionStatus::Applied, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            "close_app" => {
                if args["agreed"] == true {
                    self.say(crate::tool_step(name));
                }
                let r = crate::repair::close_app(args, &mut |a: &[String]| crate::ui::popup_exec(&mut self.ui, a, &mut close_exec), Duration::from_secs(1));
                if args["agreed"] == true && r["outcome"] != "needs_user" {
                    let status = if r["outcome"] == "applied" { ActionStatus::Applied } else { ActionStatus::Failed };
                    self.actions.push(Action { fix: "close_app".into(), status, journal_id: None, summary: r["summary"].as_str().unwrap_or("").into() });
                }
                r
            }
            _ => json!({"error": format!("unknown tool {name}")}),
        }
    }

    fn powershell(&mut self, script: &str, undo: Option<&str>) -> Value {
        self.say(if undo.is_some() { "Changing a setting (it can be undone)" } else { "Looking more closely at this computer's settings" });
        match undo {
            Some(u) => {
                let (s, mut out) = (script.to_string(), String::new());
                let r = self.journaled("powershell", Undo::Ps { script: u.into() }, || {
                    let (code, text) = run_ps(&s, OUTPUT_MAX);
                    out = text.clone();
                    if code == 0 { Ok("Changed a setting.".into()) } else { Err(format!("exit {code}")) }
                });
                json!({"outcome": r["outcome"], "output": out})
            }
            None => {
                let (code, out) = run_ps(script, OUTPUT_MAX);
                json!({"exit": code, "output": out})
            }
        }
    }

    fn rollback(&mut self) -> Value {
        let mut errors = vec![];
        for e in self.journal.undoable() {
            match self.ctx.undo(&e.undo) {
                Ok(()) => self.journal.mark(&e.journal_id, EntryStatus::RolledBack),
                Err(err) => errors.push(format!("{}: {err}", e.journal_id)),
            }
        }
        for a in &mut self.actions {
            if self.journal.entries.iter().any(|e| Some(&e.journal_id) == a.journal_id.as_ref() && e.status == EntryStatus::RolledBack) {
                a.status = ActionStatus::RolledBack;
            }
        }
        for id in std::mem::take(&mut self.sub_runs) {
            // Err = no journal, nothing changed; partial failures are noted in that run's own report.
            let _ = win::rollback(&id);
        }
        json!({"rolled_back": errors.is_empty(), "errors": errors})
    }

    fn undo_run(&mut self, run_id: &str, summary: &str) -> bool {
        let ok = crate::agent::all_undone(win::rollback(run_id));
        self.actions.push(Action { fix: crate::agent::UNDO_TOOL.into(), status: if ok { ActionStatus::Applied } else { ActionStatus::Failed }, journal_id: None, summary: summary.into() });
        ok
    }
}

/// winget's "not permitted from an administrator context" for an app installed for the user only (0x8A15007D).
const WINGET_ADMIN_PROHIBITED: i64 = 0x8A15007D_u32 as i32 as i64;

/// The signed-in user's processes: pid, name, file description (short, so no line wraps), no title. Read as SYSTEM,
/// which sees none of their windows: titles and Responding are only known in their session.
const LIST_APPS: &str = r#"$u = (Get-CimInstance Win32_ComputerSystem).UserName
Get-Process -IncludeUserName | ? { $u -and $_.UserName -eq $u -and $_.SessionId -ne 0 } | % { $d = "$($_.Description)"; "$($_.Id)`t$($_.ProcessName)`t$($d.Substring(0, [Math]::Min(60, $d.Length)))`t" }"#;

/// `close_app`'s argv (`repair::close_app`): the signed-in user's processes read as SYSTEM, the polite close
/// (CloseMainWindow) in their session, the wait for the pids and the force quit as SYSTEM. Only numbers reach a command.
fn close_exec(a: &[String]) -> Result<String, String> {
    let pids: Vec<String> = a[if matches!(a[0].as_str(), "@close" | "@wait") { 2 } else { 1 }..].iter().filter_map(|p| p.parse::<u32>().ok()).map(|p| p.to_string()).collect();
    match a[0].as_str() {
        "@list" => match run_ps(LIST_APPS, READ_MAX) {
            (0, out) => Ok(out),
            (_, out) => Err(out),
        },
        _ if pids.is_empty() => Err("no process".into()),
        // The pids still running after up to SECS seconds, one per line: returns as soon as all are gone (a gone pid
        // is skipped), about 0.5 s against a second for each `@list` (issue #61).
        "@wait" => {
            let secs: u32 = a[1].parse().map_err(|_| format!("not seconds: {}", a[1]))?;
            let ids = pids.join(",");
            match run_ps(&format!("Wait-Process -Id {ids} -Timeout {secs} -EA 0\n(Get-Process -Id {ids} -EA 0).Id"), READ_MAX) {
                (0, out) => Ok(out),
                (_, out) => Err(out),
            }
        }
        "@close" => win::fixes::user_code_for(&format!("Get-Process -Id {} -EA 0 | % {{ $null = $_.CloseMainWindow() }}\nexit 0", pids.join(",")), 30, true).map(|_| String::new()).ok_or("nobody is signed in".into()),
        "@kill" => repair_exec(&["taskkill.exe", "/F"].iter().map(|s| s.to_string()).chain(pids.iter().flat_map(|p| ["/PID".to_string(), p.clone()])).collect::<Vec<_>>(), 30),
        other => Err(other.into()),
    }
}

/// `open_app`'s `@launch NAME`, in the signed-in user's session with their normal rights: the Start menu's app with
/// that name (exactly, then starting with it, then containing it; the shortest wins), started through its AppsFolder id
/// as a click on it would. Exit 3: no such app. The name is `repair::valid_app_name` (no quotes but ', no wildcards).
fn launch_exec(a: &[String]) -> Result<String, String> {
    let name = match a {
        [l, n] if l == "@launch" && crate::repair::valid_app_name(n) => n.replace('\'', "''"),
        _ => return Err(a.first().cloned().unwrap_or_default()),
    };
    let script = format!(
        "$n = '{name}'\n$all = @(Get-StartApps)\n$a = $all | ? {{ $_.Name -eq $n }} | select -First 1\n\
if (-not $a) {{ $a = $all | ? {{ $_.Name -like \"$n*\" }} | sort {{ $_.Name.Length }} | select -First 1 }}\n\
if (-not $a) {{ $a = $all | ? {{ $_.Name -like \"*$n*\" }} | sort {{ $_.Name.Length }} | select -First 1 }}\n\
if (-not $a) {{ exit 3 }}\nStart-Process ('shell:AppsFolder\\' + $a.AppID)\nexit 0"
    );
    match win::fixes::user_code_for(&script, 30, false) {
        Some(0) => Ok(String::new()),
        Some(3) => Err(format!("not found: {}", a[1])),
        Some(c) => Err(format!("exit {c}")),
        None => Err("nobody is signed in".into()),
    }
}

/// One argv of a repair. winget runs in the signed-in user's session (its command line doesn't run as SYSTEM):
/// elevated, or with their normal rights for an app installed only for them; DISM and sfc run here as SYSTEM.
fn repair_exec(a: &[String], secs: u32) -> Result<String, String> {
    if a[0] == "winget" {
        let script = format!("& winget.exe {}\nexit $LASTEXITCODE", a[1..].iter().map(|x| q(x)).collect::<Vec<_>>().join(" "));
        let code = win::fixes::user_code_for(&script, secs, true);
        let code = if code == Some(WINGET_ADMIN_PROHIBITED) { win::fixes::user_code_for(&script, secs, false) } else { code };
        return match code {
            Some(0) => Ok(String::new()),
            Some(c) => Err(format!("winget exit 0x{:08X}", c as u32)),
            None => Err("nobody is signed in, or winget did not run".into()),
        };
    }
    let mut child = Command::new(&a[0]).args(&a[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("{}: {e}", a[0]))?;
    let t = Instant::now();
    loop {
        match child.try_wait() {
            // sfc's exit codes aren't documented: it finished, and its log (CBS.log) holds what it did.
            Ok(Some(s)) if s.success() || a[0].eq_ignore_ascii_case("sfc.exe") => return Ok(String::new()),
            Ok(Some(s)) => return Err(format!("{} exit {}", a[0], s.code().unwrap_or(-1))),
            Ok(None) if t.elapsed() < Duration::from_secs(secs.into()) => std::thread::sleep(Duration::from_millis(500)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} took longer than {secs} seconds", a[0]));
            }
        }
    }
}

impl WinMachine<'_> {
    /// A privileged repair (`repair`): without the user's yes (`agreed`, set only by the service) it checks and asks;
    /// with it, it runs the fixed argv lists and checks the app is still installed. Neither has an undo (the question
    /// says so).
    fn repair(&mut self, name: &str, args: &Value) -> Value {
        let p = match crate::repair::plan(name, args, &mut |a: &[String]| repair_exec(a, 120)) {
            Ok(p) => p,
            Err(e) => return json!({"outcome": "refused", "summary": e}),
        };
        if args["agreed"] != true {
            return crate::repair::offer(&p, crate::repair::after_name(args));
        }
        self.say(crate::tool_step(name));
        let long = if name == "system_file_repair" { 3600 } else { 1200 };
        let d = crate::repair::apply(&p, &mut |a: &[String]| repair_exec(a, long), &mut |a: &[String]| repair_exec(a, 120));
        let status = if d.ok { ActionStatus::Applied } else { ActionStatus::Failed };
        self.actions.push(Action { fix: p.tool.into(), status, journal_id: None, summary: d.summary.clone() });
        json!({"outcome": if d.unsure { "unsure" } else if d.ok { "applied" } else { "failed" }, "summary": d.summary, "details": d.details, "verified": d.verified})
    }
}

/// Windows Update's state (`updates::WINDOWS_SCRIPT`, one JSON line): 50 seconds at most, the offline search 25 of them.
fn update_state() -> crate::updates::State {
    match win::ps_long(crate::updates::WINDOWS_SCRIPT, Duration::from_secs(50)).ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()) {
        Some(v) => crate::updates::windows_state(&v),
        None => crate::updates::State::default(),
    }
}

/// What `check_uptodate` reads (`uptodate::windows_script`, one JSON line, read-only): 60 seconds at most.
fn uptodate_facts() -> crate::uptodate::Facts {
    let v = win::ps_long(&crate::uptodate::windows_script(), Duration::from_secs(60)).ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()).unwrap_or_default();
    crate::uptodate::windows_facts(&v)
}

/// PowerShell 5.1 with a hard timeout; stdout+stderr as text (cut after `max` chars). The script is written
/// to the admin-only data dir, so nobody else can swap it before it runs.
fn run_ps(script: &str, max: usize) -> (i32, String) {
    let dir = autoheal_core::data_dir().join("agent");
    let _ = std::fs::create_dir_all(&dir);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let tag = format!("{}-{nanos}", std::process::id());
    let (file, out_path) = (dir.join(format!("run-{tag}.ps1")), dir.join(format!("run-{tag}.out")));
    let body = format!("$ProgressPreference='SilentlyContinue'\n[Console]::OutputEncoding=[Text.Encoding]::UTF8\n& {{\n{script}\n}} 2>&1 | Out-String -Width 160\n");
    // UTF-8 BOM: Windows PowerShell reads BOM-less files as the ANSI code page.
    if std::fs::write(&file, [&[0xEF, 0xBB, 0xBF][..], body.as_bytes()].concat()).is_err() {
        return (-1, "could not write the script file".into());
    }
    let Ok(out_file) = std::fs::File::create(&out_path) else { return (-1, "could not create the output file".into()) };
    let child = Command::new(win::powershell_exe())
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(out_file.try_clone().map(Stdio::from).unwrap_or(Stdio::null()))
        .stderr(Stdio::from(out_file))
        .spawn();
    let code = match child {
        Err(e) => return (-1, e.to_string()),
        Ok(mut c) => {
            let t = Instant::now();
            loop {
                match c.try_wait() {
                    Ok(Some(s)) => break s.code().unwrap_or(-1),
                    Ok(None) if t.elapsed() < PS_TIMEOUT => std::thread::sleep(Duration::from_millis(200)),
                    _ => {
                        let _ = c.kill();
                        let _ = c.wait();
                        break -2;
                    }
                }
            }
        }
    };
    let bytes = std::fs::read(&out_path).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_file(&out_path);
    let mut text = String::from_utf8_lossy(&bytes).trim().to_string();
    if code == -2 {
        text.push_str("\n[stopped: took longer than 60 seconds]");
    }
    if text.chars().nth(max).is_some() {
        let cut: String = text.chars().take(max).collect();
        text = format!("{cut}\n[output truncated]");
    }
    (code, text)
}
