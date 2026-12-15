//! The router's own event log, read (issue #45): which known router it is, the way to its log and status pages, and a
//! parser per router family for the lines that matter (cable timeouts and sync losses, the internet line going down
//! and up, a fiber's lost light, radar channel changes, restarts). Rules only; only the lines it classifies are kept,
//! redacted (no MAC, IP or device name), so nothing else of the log ever leaves the computer or reaches the AI.

use crate::agent::{Machine, Os, Outcome};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// The routers whose pages Autoheal knows.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    /// Vodafone Station (CGA6444VF and kin): cable (DOCSIS), web UI at 192.168.0.1.
    VodafoneStation,
    /// AVM FRITZ!Box (DSL, cable or fiber).
    FritzBox,
    /// TIM's ZTE gateway (fiber), Italian menus.
    TimZte,
}

impl Model {
    pub fn name(self) -> &'static str {
        match self {
            Model::VodafoneStation => "Vodafone Station",
            Model::FritzBox => "FRITZ!Box",
            Model::TimZte => "TIM",
        }
    }
    /// The menu labels to the event log, each step with its alternatives (the router's own words).
    pub fn log_path(self) -> &'static [&'static [&'static str]] {
        match self {
            Model::VodafoneStation => &[&["Status & Hilfe", "Status & Help", "Stato & Aiuto"], &["Ereignisprotokoll", "Event Log", "Registro eventi"]],
            Model::FritzBox => &[&["System"], &["Ereignisse", "Event Log", "Eventi"]],
            Model::TimZte => &[&["Gestione & Diagnosi", "Gestione e Diagnosi", "Management & Diagnosis"], &["Registro eventi", "Log di sistema", "Registro di sistema", "Log"]],
        }
    }
    /// The page with the line's signal values, where there is one (cable: DOCSIS-Status).
    pub fn status_path(self) -> Option<&'static [&'static [&'static str]]> {
        match self {
            Model::VodafoneStation => Some(&[&["Status & Hilfe", "Status & Help", "Stato & Aiuto"], &["DOCSIS-Status", "DOCSIS Status", "Stato DOCSIS"]]),
            _ => None,
        }
    }
}

/// The router a page is from: its title and words (`AGGPON` is the TIM ZTE's title).
pub fn model_of(page: &str) -> Option<Model> {
    let p = page.to_lowercase();
    if p.contains("vodafone station") || p.contains("cga6444") || p.contains("status & hilfe") {
        Some(Model::VodafoneStation)
    } else if p.contains("fritz!box") || p.contains("fritzbox") {
        Some(Model::FritzBox)
    } else if p.contains("aggpon") || p.contains("gestione & diagnosi") || p.contains("gestione e diagnosi") || (p.contains("tim") && p.contains("zte")) {
        Some(Model::TimZte)
    } else {
        None
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// DOCSIS T3/T4 time-outs: the modem lost the provider's cable signal.
    CableTimeout,
    /// The line's sync lost (cable ranging, DSL resync, a cable modem's lost synchronisation).
    SyncLoss,
    /// The internet connection (PPP, WAN) went down.
    LineDown,
    LineUp,
    /// A fiber's light lost (LOS) or its optical power out of range.
    NoLight,
    /// The 5 GHz Wi-Fi moved because of radar (DFS): a short Wi-Fi drop, a rule of the radio, no fault.
    Radar,
    /// The router started (again).
    Restart,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Event {
    pub kind: Kind,
    /// The router's own time of day (`HH:MM`), when the line has one.
    pub at: Option<String>,
    /// "T3" or "T4" for a cable time-out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The line as the router wrote it, redacted.
    pub line: String,
}

fn re(p: &str) -> regex::Regex {
    regex::Regex::new(p).expect("valid regex")
}

static MAC: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)\b[0-9a-f]{2}([:-][0-9a-f]{2}){5}\b"));
static IPV4: LazyLock<regex::Regex> = LazyLock::new(|| re(r"\b\d{1,3}(\.\d{1,3}){3}\b"));
static IPV6: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)\b[0-9a-f]{0,4}(:[0-9a-f]{0,4}){2,7}\b"));
/// `CM-MAC=…;`, `Name: …`, `Gerät …`, `device …`, quoted names: what names a device or the household.
static NAMED: LazyLock<regex::Regex> =
    LazyLock::new(|| re(r#"(?i)((cm|cmts)-mac=[^;\s]*|(name|hostname|host|gerät|device|dispositivo|устройство)\s*[:=]?\s*("[^"]*"|'[^']*'|[^\s,;.]+)|"[^"]{1,64}"|„[^“]{1,64}“)"#));

/// A log line with nothing that names the household: MAC and IP addresses, device and host names, quoted names.
pub fn redact(line: &str) -> String {
    let s = NAMED.replace_all(line, |c: &regex::Captures| {
        let m = &c[0];
        match m.split_once(['=', ':', ' ']) {
            Some((k, _)) if !m.starts_with(['"', '„']) => format!("{k} [hidden]"),
            _ => "[hidden]".into(),
        }
    });
    let s = MAC.replace_all(&s, "[mac]");
    let s = IPV6.replace_all(&s, |c: &regex::Captures| if c[0].contains("::") || c[0].matches(':').count() >= 3 { "[ip]".to_string() } else { c[0].to_string() });
    IPV4.replace_all(&s, "[ip]").chars().filter(|c| !c.is_control()).take(240).collect()
}

static TIME: LazyLock<regex::Regex> = LazyLock::new(|| re(r"\b([01]?\d|2[0-3]):([0-5]\d)(:[0-5]\d)?\b"));

/// Words per kind, in the languages these routers write their logs in (en, de, it).
static KINDS: LazyLock<Vec<(Kind, regex::Regex)>> = LazyLock::new(|| {
    vec![
        (Kind::CableTimeout, re(r"(?i)\bT[34]\b[\s-]*time[\s-]?out|no ranging response|unicast maintenance ranging|ranging request retries exhausted")),
        (Kind::SyncLoss, re(r"(?i)sync(hronization)? timing synchronization failure|loss of sync|lost mdd|mdd timeout|qam/qpsk symbol timing|ranging (failed|failure)|t1 time-?out|keine dsl-synchronisierung|dsl-synchronisierung (beginnt|verloren)|dsl antwortet nicht|kabel-?synchroni\w* (verloren|fehlgeschlagen)|synchronisation (verloren|fehlgeschlagen)|perdita (della )?sincronizzazione|resync")),
        (Kind::NoLight, re(r"(?-i:\bLOS\b)|(?i:loss of signal|optical power|potenza ottica|perdita (del )?segnale|kein lichtsignal|glasfasersignal)")),
        (Kind::Radar, re(r"(?i)radar|\bdfs\b")),
        (Kind::Restart, re(r"(?i)reboot|restart|neu ?gestartet|neustart|riavvi|power[\s-]?on|system (start|boot)|gestartet|avvio del sistema|перезагру")),
        (Kind::LineUp, re(r"(?i)internetverbindung wurde (erfolgreich )?hergestellt|connection (established|up)|\b(ppp|wan|pppoe)\b.{0,40}\b(up|connected|verbunden|connesso|stabilita)\b|connessione (stabilita|ristabilita)")),
        (Kind::LineDown, re(r"(?i)internetverbindung wurde getrennt|verbindung (getrennt|unterbrochen)|connection (lost|down|dropped|terminated)|\b(ppp|wan|pppoe)\b.{0,40}\b(down|disconnected|getrennt|interrott\w*|disconness\w*)\b|\blcp\b.{0,30}(timeout|down|echo)|connessione (interrotta|persa|caduta)")),
    ]
});

/// The relevant events of an event log's text (the page as read, one entry per line). Lines of no known kind are
/// left out, unread by anyone: device logins, Wi-Fi clients, telephony.
pub fn parse(text: &str) -> Vec<Event> {
    let mut out = vec![];
    for raw in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut kinds: Vec<Kind> = KINDS.iter().filter(|(_, r)| r.is_match(raw)).map(|(k, _)| *k).collect();
        // One entry, one meaning, except a restart for a reason ("Cable Modem Reboot because of - T4 timeout"): both.
        if kinds.contains(&Kind::Radar) {
            kinds = vec![Kind::Radar];
        }
        if kinds.contains(&Kind::CableTimeout) {
            kinds.retain(|k| *k != Kind::SyncLoss);
        }
        if kinds.contains(&Kind::LineDown) || kinds.contains(&Kind::Restart) {
            kinds.retain(|k| *k != Kind::LineUp);
        }
        let at = TIME.captures(raw).map(|c| format!("{:0>2}:{}", &c[1], &c[2]));
        for kind in kinds {
            let code = (kind == Kind::CableTimeout).then(|| if raw.to_ascii_uppercase().contains("T4") { "T4" } else { "T3" }.to_string());
            out.push(Event { kind, at: at.clone(), code, line: redact(raw) });
        }
    }
    out
}

/// One cable channel's values out of the usual range on the DOCSIS status page: downstream power outside -15 to 15
/// dBmV, upstream power over 51 dBmV, SNR (MER) under 30 dB.
pub fn docsis_out_of_range(text: &str) -> Vec<String> {
    static DBMV: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)(-?\d{1,3}(?:[.,]\d)?)\s*dBmV"));
    static SNR: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)(\d{1,2}(?:[.,]\d)?)\s*dB\b"));
    let mut out = vec![];
    let mut upstream = false;
    for l in text.lines() {
        let low = l.to_lowercase();
        if low.contains("upstream") {
            upstream = true;
        } else if low.contains("downstream") {
            upstream = false;
        }
        let num = |s: &str| s.replace(',', ".").parse::<f64>().ok();
        for c in DBMV.captures_iter(l) {
            if let Some(v) = num(&c[1]) {
                if (upstream && v > 51.0) || (!upstream && !(-15.0..=15.0).contains(&v)) {
                    out.push(format!("{} {v} dBmV", if upstream { "Upstream power" } else { "Downstream power" }));
                }
            }
        }
        if low.contains("snr") || low.contains("mer") {
            for c in SNR.captures_iter(l) {
                if let Some(v) = num(&c[1]).filter(|v| *v < 30.0) {
                    out.push(format!("SNR {v} dB"));
                }
            }
        }
    }
    out.dedup();
    out
}

/// What the log says, for the user: one plain sentence, what to tell the provider (with the times), and the details
/// (the redacted lines, the technical words: T3, T4, DOCSIS). `watch_times`: when the watch saw the drops (`HH:MM`).
pub struct Reading {
    pub summary: String,
    pub steps: Vec<String>,
    pub details: Vec<String>,
    pub root_cause: &'static str,
    pub evidence: serde_json::Value,
}

/// The times of `events` of these kinds (`HH:MM`, in log order, at most 6).
fn times_of(events: &[Event], kinds: &[Kind]) -> String {
    let mut t: Vec<&str> = events.iter().filter(|e| kinds.contains(&e.kind)).filter_map(|e| e.at.as_deref()).collect();
    t.dedup();
    t.truncate(6);
    t.join(", ")
}

/// Close to one of the watch's drop times (the router's clock may be a few minutes off).
fn near(at: &str, watch: &[String]) -> bool {
    let mins = |t: &str| t.split_once(':').and_then(|(h, m)| Some(h.parse::<i32>().ok()? * 60 + m.parse::<i32>().ok()?));
    mins(at).is_some_and(|a| watch.iter().filter_map(|w| mins(w)).any(|w| (a - w).abs() <= 5 || (a - w).abs() >= 1435))
}

pub fn reading(model: Option<Model>, events: &[Event], docsis: &[String], watch_times: &[String]) -> Reading {
    let has = |k: Kind| events.iter().any(|e| e.kind == k);
    let cable = has(Kind::CableTimeout) || (has(Kind::SyncLoss) && model == Some(Model::VodafoneStation));
    let line = cable || has(Kind::SyncLoss) || has(Kind::NoLight) || has(Kind::LineDown);
    let restarts = has(Kind::Restart);
    let matched = events.iter().filter(|e| e.kind != Kind::LineUp && e.at.as_deref().is_some_and(|a| near(a, watch_times))).count();
    let at = times_of(events, &[Kind::CableTimeout, Kind::SyncLoss, Kind::NoLight, Kind::LineDown, Kind::Restart]);
    let (root_cause, summary) = match (cable, has(Kind::NoLight), line, restarts) {
        (true, _, _, true) => ("router_log.cable_restarts", "The router's own log confirms it: it loses the signal of its cable line, then restarts."),
        (true, _, _, false) => ("router_log.cable", "The router's own log confirms it: it loses the signal of its cable line."),
        (_, true, _, _) => ("router_log.fiber", "The router's own log confirms it: its fiber line loses its light signal."),
        (_, _, true, true) => ("router_log.line_restarts", "The router's own log confirms it: it loses its internet line, then restarts."),
        (_, _, true, false) => ("router_log.line", "The router's own log confirms it: its internet line drops."),
        (_, _, false, true) => ("router_log.restarts", "The router's own log shows it restarting, with no line trouble before."),
        _ if has(Kind::Radar) => ("router_log.radar", "The router's own log shows only Wi-Fi channel changes for radar, which are normal and short."),
        _ => ("router_log.nothing", "The router's own log shows nothing about these drops."),
    };
    let mut steps = vec![];
    if cable {
        steps.push(format!("Tell your provider: my router's log shows it losing the cable signal (T3 and T4 timeouts) at {at}, and it restarts after that. Please measure the line at the wall socket and send a technician."));
        steps.push("Check that the router's cable is on the wall socket's data output (the one for the modem), with no splitter or extension in between.".to_string());
    } else if has(Kind::NoLight) {
        steps.push(format!("Tell your provider: my router's log shows its fiber line losing the light signal at {at}. Please check the fiber line and send a technician."));
        steps.push("Check that the thin fiber cable isn't bent or pinched and is firmly in its socket.".to_string());
    } else if line {
        steps.push(format!("Tell your provider: my router's log shows the internet line dropping at {at}. Please measure the line and send a technician if it is bad."));
    } else if restarts {
        steps.push("Check that the router's power adapter is plugged in firmly and that the router has air around it and isn't hot.".to_string());
        steps.push(format!("Tell your provider: my router restarts itself (its log shows it at {at}). Please replace it if it keeps happening."));
    }
    let mut details: Vec<String> = events.iter().filter(|e| e.kind != Kind::LineUp).map(|e| e.line.clone()).collect();
    details.dedup();
    details.truncate(20);
    details.extend(docsis.iter().map(|d| format!("{d} (out of the usual range)")));
    let evidence = json!({"model": model, "counts": {
        "cable_timeouts": events.iter().filter(|e| e.kind == Kind::CableTimeout).count(),
        "sync_losses": events.iter().filter(|e| e.kind == Kind::SyncLoss).count(),
        "line_down": events.iter().filter(|e| e.kind == Kind::LineDown).count(),
        "no_light": events.iter().filter(|e| e.kind == Kind::NoLight).count(),
        "restarts": events.iter().filter(|e| e.kind == Kind::Restart).count(),
        "radar": events.iter().filter(|e| e.kind == Kind::Radar).count(),
    }, "near_watch_drops": matched, "docsis_out_of_range": docsis});
    Reading { summary: summary.into(), steps, details, root_cause, evidence }
}

/// The tool name of the offer and of the agent's call (`answer_action` runs it: it needs the GUI's driver).
pub const TOOL: &str = "router_log";
/// After a watch saw the router or its line drop: the offer to read the router's own log.
pub const OFFER: &str = "Shall I read the router's own log too? It may ask for its password.";
/// The router's login page, asked for the log (the app logs in itself, `ui::ROUTER_LOGIN`).
pub const LOGIN_Q: &str = "To read its log, your router asks for its password. It is often on a sticker on the router. Type it here: Autoheal uses it only on this computer and doesn't keep it.";

/// When the watch saw the drops (local `HH:MM`), from its report (`watch_result`).
pub fn watch_times(m: &mut dyn Machine) -> Vec<String> {
    let r = m.call("watch_result", &json!({}));
    let offset = autoheal_core::watch::utc_offset();
    r["findings"].as_array().into_iter().flatten().filter(|f| f["id"] == "watch.drop").filter_map(|f| f["evidence"]["from"].as_u64()).map(|t| autoheal_core::watch::clock(t, offset)).collect()
}

/// The browser the reader opens the router's pages in: the one every computer of that OS has.
fn browser(os: Os) -> Option<&'static str> {
    match os {
        Os::MacOs => Some("safari"),
        Os::Windows => Some("edge"),
        Os::Linux => None,
    }
}

/// The page's words, one entry per line: an outline line's quoted text, else the line.
fn words(outline: &str) -> String {
    outline
        .lines()
        .map(|l| match (l.find('"'), l.rfind('"')) {
            (Some(a), Some(b)) if b > a => &l[a + 1..b],
            _ => l.trim(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Goes down `path` (menu labels, each with its alternatives) by pressing the links that carry them: Err when a step
/// is not on the page.
fn walk(ui: &mut dyn FnMut(&Value) -> Result<Value, String>, path: &[&[&str]]) -> Result<(), String> {
    for step in path {
        let o = ui(&json!({"op": "read", "full": true}))?;
        let lines: Vec<autoheal_a11y::outline::Line> = o["outline"].as_str().unwrap_or("").lines().filter_map(autoheal_a11y::outline::parse).collect();
        let hit = step.iter().find_map(|want| lines.iter().find(|l| l.label.trim().eq_ignore_ascii_case(want)).or_else(|| lines.iter().find(|l| l.label.to_lowercase().contains(&want.to_lowercase()))));
        let Some(l) = hit else { return Err(format!("no \"{}\" on the page", step[0])) };
        let action = if ["tab", "tree item", "item"].contains(&l.word.as_str()) { "select" } else { "invoke" };
        let r = ui(&json!({"op": "act", "ref": l.r, "action": action}))?;
        if r["ok"] != true && r["change"] != "none" {
            return Err(r["error"].as_str().unwrap_or("not pressed").to_string());
        }
    }
    Ok(())
}

/// Reads the router's log (and a cable router's signal page) through the GUI's accessibility driver, read-only
/// (`autoheal_a11y` `read_only`: links, menu items, tabs and Refresh, nothing else), and answers from what the parser
/// finds; ends with the router's login question when it asks for its password. `watch_times`: the watch's drops.
pub fn read(m: &mut dyn Machine, out: &mut Outcome, watch_times: &[String]) {
    out.category = "internet".into();
    let fail = |out: &mut Outcome, s: &str| {
        (out.status, out.summary) = ("failed".into(), s.into());
    };
    let (Some(gw), Some(app)) = (m.gateway(), browser(m.os())) else { return fail(out, "Autoheal can't open your router's page on this computer.") };
    if !m.ui_on() {
        return fail(out, "Autoheal can read the router's log only while its window is open.");
    }
    let page = format!("router:{gw}");
    let mut ui = |req: &Value| m.ui(req);
    let o = match ui(&json!({"op": "open", "app": app, "page": page, "read_only": true})) {
        Ok(o) if o["ok"] == true => o,
        _ => return fail(out, "Autoheal could not open your router's page."),
    };
    let outline = o["outline"].as_str().unwrap_or("").to_string();
    if crate::ui::login_form(&outline) {
        out.status = "needs_user".into();
        out.summary = LOGIN_Q.into();
        out.needs_user = Some(json!({"kind": crate::ui::ROUTER_LOGIN, "prompt": LOGIN_Q, "router": {"app": app, "page": page}}));
        return;
    }
    let model = model_of(&words(&outline));
    let Some(path) = model.map(Model::log_path) else {
        let _ = ui(&json!({"op": "finish"}));
        return fail(out, "Autoheal doesn't know the menus of this router yet, so it can't find its log.");
    };
    if let Err(e) = walk(&mut ui, path) {
        let _ = ui(&json!({"op": "finish"}));
        out.details = e;
        return fail(out, "Autoheal could not find the log on your router's page.");
    }
    let log = ui(&json!({"op": "read", "full": true})).map(|r| words(r["outline"].as_str().unwrap_or(""))).unwrap_or_default();
    let events = parse(&log);
    // A cable router's signal values (DOCSIS-Status): best effort, the log is the evidence.
    let docsis = model
        .and_then(Model::status_path)
        .filter(|p| walk(&mut ui, p).is_ok())
        .and_then(|_| ui(&json!({"op": "read", "full": true})).ok())
        .map(|r| docsis_out_of_range(&words(r["outline"].as_str().unwrap_or(""))))
        .unwrap_or_default();
    let _ = ui(&json!({"op": "finish"}));
    let r = reading(model, &events, &docsis, watch_times);
    out.status = if matches!(r.root_cause, "router_log.nothing" | "router_log.radar") { "healthy" } else { "not_your_fault" }.into();
    out.summary = r.summary;
    out.root_cause = Some(r.root_cause.into());
    out.steps_for_user = r.steps;
    out.steps_reason = (!out.steps_for_user.is_empty()).then(|| "physical".into());
    out.details = r.details.join(" | ");
    out.rules = json!({"category": "internet", "status": out.status, "root_cause": r.root_cause, "summary": out.summary,
        "findings": [{"id": "router_log.read", "layer": "upstream", "ok": true, "summary": "Autoheal read the router's own log (read-only).", "evidence": r.evidence}]});
}

#[cfg(test)]
mod tests;
