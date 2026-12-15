//! Network doctor: the phone's network state (one `snapshot` from Kotlin per walk) through the rules engine with
//! rules/android/internet.toml, layer by layer like the desktop internet rules: radios, link, address and router, DNS,
//! the internet behind it. The verdict ("it's the router", "it's the provider") needs the same positive evidence as on
//! the desktop (`requires`).

use crate::{Phone, Progress, ok_line, text};
use autoheal_core::engine::{Engine, Fix, FixOutcome, Host, Probe};
use autoheal_core::journal::{Journal, Undo};
use autoheal_core::{Finding, Layer, Report};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What AutohealPlugin.snapshot reads (ConnectivityManager, LinkProperties, WifiManager, Settings.Global, plus its own
/// reachability checks). Missing fields read as false / none.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Snapshot {
    pub airplane: bool,
    pub wifi_enabled: bool,
    /// The default network's transport: "wifi" | "cellular" | "ethernet" | "vpn" | "other"; None: no network at all.
    pub transport: Option<String>,
    pub wifi_connected: bool,
    pub vpn: bool,
    /// Android's own check (NET_CAPABILITY_VALIDATED) and its captive portal flag.
    pub validated: bool,
    pub captive: bool,
    pub has_ip: bool,
    pub gateway: Option<String>,
    /// The router answered a ping / connect; None: not tested (mobile data, no gateway).
    pub gateway_ok: Option<bool>,
    /// Settings.Global private_dns_mode: "off" | "opportunistic" | "hostname" ("" unknown).
    pub private_dns: String,
    pub private_dns_name: String,
    /// A website name resolved on the default network.
    pub dns_ok: bool,
    /// A server on the internet answered by its address (TCP to 1.1.1.1:443 or 8.8.8.8:53).
    pub ip_ok: bool,
    /// https://www.gstatic.com/generate_204 answered 204.
    pub https_ok: bool,
    pub rssi: Option<i32>,
    /// "Do it for me" (the accessibility helper) is on: only then may an offer say Autoheal switches it.
    #[serde(default)]
    pub helper: bool,
}

impl Snapshot {
    /// Some network carries the internet right now.
    fn online(&self) -> bool {
        self.validated || self.https_ok
    }
    fn local(&self) -> bool {
        matches!(self.transport.as_deref(), Some("wifi" | "ethernet"))
    }
}

pub struct Ctx<'a> {
    phone: &'a dyn Phone,
    pub snap: Snapshot,
    params: &'a Value,
    /// Results of recipes that did not work (the report's technical line, telemetry).
    pub failed_recipes: Vec<Value>,
}

impl Host for Ctx<'_> {
    fn undo(&mut self, _: &Undo) -> Result<(), String> {
        Err("nothing to undo on Android".into())
    }
    fn answer(&self, kind: &str) -> Option<String> {
        crate::answer(self.params, kind).map(String::from)
    }
    fn answering(&self) -> bool {
        // The speed row's answer asks for a measurement, it answers no question.
        self.params["answer"].as_object().is_some_and(|a| a.keys().any(|k| k != autoheal_core::speed::ASK))
    }
}

impl Ctx<'_> {
    fn read(&mut self) -> Result<(), String> {
        self.snap = serde_json::from_value(self.phone.call("snapshot", json!({}))?).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Radios: airplane mode, then Wi-Fi. Wi-Fi off while another network carries the internet is the user's choice, not
/// a fault. Reads the phone first: every walk (also the re-checks after a fix) starts here.
fn radio(ctx: &mut Ctx) -> Vec<Finding> {
    let _ = ctx.read(); // a failed read keeps the last state: `run` checked the first one
    let mut out = radios(&ctx.snap);
    // Back from switching "Do it for me" on (the page's rerun, `resume`): the yes was already given, no second question.
    if ctx.answer("resume").as_deref() == Some("wifi_on") {
        for f in out.iter_mut().filter(|f| f.id == "wlan.radio_off") {
            f.id = "wlan.radio_off_go".into();
        }
    }
    out
}

pub fn radios(s: &Snapshot) -> Vec<Finding> {
    let mut out = vec![];
    if s.airplane && !s.online() {
        out.push(bad("net.airplane", Layer::Local, json!({})));
    } else if !s.airplane {
        out.push(ok_line("net.airplane_off", true, Layer::Local, json!({})));
    }
    match (s.wifi_enabled, s.online()) {
        (true, _) => out.push(ok_line("wlan.on", true, Layer::Local, json!({}))),
        (false, true) => out.push(ok_line("wlan.off_mobile", true, Layer::Local, json!({}))),
        // Without "Do it for me" Autoheal can't switch Wi-Fi yet: one question asks for both (wlan.radio_off_helper).
        (false, false) if !s.airplane => out.push(bad(if s.helper { "wlan.radio_off" } else { "wlan.radio_off_helper" }, Layer::Local, json!({}))),
        _ => {}
    }
    out
}

pub fn link(s: &Snapshot) -> Vec<Finding> {
    let ev = json!({"transport": s.transport});
    match s.transport.as_deref() {
        None if s.wifi_enabled => vec![bad("wlan.not_connected", Layer::Association, ev)],
        None => vec![],
        Some("wifi") => vec![ok_line("net.wifi", true, Layer::Association, ev)],
        Some("cellular") => vec![ok_line("net.cellular", true, Layer::Association, ev)],
        Some(_) => vec![ok_line("net.other", true, Layer::Association, ev)],
    }
}

pub fn address(s: &Snapshot) -> Vec<Finding> {
    if s.transport.is_none() {
        return vec![];
    }
    if !s.has_ip {
        return if s.local() { vec![bad("ip.dhcp_failed", Layer::Ip, json!({}))] } else { vec![] };
    }
    let mut out = vec![ok_line("ip.ok", true, Layer::Ip, json!({}))];
    if s.local() {
        let ev = json!({"gateway": s.gateway});
        // Many routers ignore pings and close every port: a silent router is a fault only while nothing gets through.
        match s.gateway_ok {
            Some(true) => out.push(ok_line("ip.gateway", true, Layer::Ip, ev)),
            Some(false) if !s.online() && !s.ip_ok => out.push(bad("ip.gateway_unreachable", Layer::Ip, ev)),
            _ => {}
        }
    }
    out
}

/// Name lookups. A broken Private DNS breaks every name on every network, so it comes before "the internet is down";
/// a DNS that fails while the internet answers by address is the network's DNS.
pub fn dns(s: &Snapshot) -> Vec<Finding> {
    if s.transport.is_none() {
        return vec![];
    }
    let mut out = vec![];
    if s.ip_ok {
        out.push(ok_line("internet.by_ip", true, Layer::Dns, json!({})));
    }
    if s.dns_ok {
        out.push(ok_line("dns.ok", true, Layer::Dns, json!({})));
    } else if s.private_dns == "hostname" && !s.private_dns_name.is_empty() {
        out.push(bad("dns.private_broken", Layer::Dns, json!({"name": s.private_dns_name})));
    } else if s.ip_ok {
        out.push(bad("dns.unreachable", Layer::Dns, json!({"servers": "network"})));
    }
    out
}

pub fn upstream(s: &Snapshot) -> Vec<Finding> {
    if s.transport.is_none() {
        return vec![];
    }
    let weak = s.transport.as_deref() == Some("wifi") && s.rssi.is_some_and(|r| r < -80);
    if s.captive {
        return vec![bad("internet.captive_portal", Layer::Upstream, json!({}))];
    }
    if s.https_ok || (s.validated && s.dns_ok) {
        let mut out = vec![ok_line("internet.ok", true, Layer::Upstream, json!({}))];
        if weak {
            out.push(bad("wlan.weak_signal", Layer::Association, json!({"rssi": s.rssi})));
        }
        return out;
    }
    let id = if s.vpn {
        "ip.vpn_blocking"
    } else if s.transport.as_deref() == Some("cellular") {
        "internet.unreachable_mobile"
    } else {
        "internet.unreachable"
    };
    vec![bad(id, Layer::Upstream, json!({}))]
}

/// Only in a run the user started for it (the Wi-Fi speed row), and only online.
pub fn speed(ctx: &mut Ctx) -> Vec<Finding> {
    if ctx.answer(autoheal_core::speed::ASK).is_none() || !ctx.snap.online() {
        return vec![];
    }
    vec![autoheal_core::speed::finding(&autoheal_core::speed::measure_default())]
}

/// "Do it for me" is off: its switch in Android's settings opens; back in Autoheal the page runs the check again with
/// `resume` and Wi-Fi is switched on without asking twice.
fn helper_first(ctx: &mut Ctx) -> FixOutcome {
    let _ = ctx.phone.call("open", json!({ "target": "accessibility" }));
    FixOutcome::Failed(text("recipe.helper_opened", &[]))
}

fn bad(id: &str, layer: Layer, evidence: Value) -> Finding {
    let summary = crate::internet_rules().find(id).map(|r| r.filled(&evidence).problem).unwrap_or_else(|| text(id, &[]));
    Finding::bad(id, layer, &summary, evidence)
}

pub fn probes<'a>() -> [Probe<Ctx<'a>>; 6] {
    [
        Probe { name: "radios", description: "Checking Wi-Fi and Airplane mode", run: radio },
        Probe { name: "link", description: "Checking the connection to the network", run: |c| link(&c.snap) },
        Probe { name: "address", description: "Checking the router", run: |c| address(&c.snap) },
        Probe { name: "dns", description: "Checking that website names are found", run: |c| dns(&c.snap) },
        Probe { name: "internet", description: "Checking that websites open", run: |c| upstream(&c.snap) },
        Probe { name: "speed", description: "Measuring the internet speed", run: speed },
    ]
}

pub fn fixes<'a>() -> [Fix<Ctx<'a>>; 4] {
    [
        Fix { name: "wifi_on", description: "Switching Wi-Fi on", run: |c, _| recipe(c, "wifi_on", "wifi_panel") },
        Fix { name: "open_wifi_panel", description: "Opening the Wi-Fi settings", run: |c, _| open(c, "wifi_panel") },
        Fix { name: "open_internet_panel", description: "Opening the internet settings", run: |c, _| open(c, "internet_panel") },
        Fix { name: "helper_first", description: "Opening Do it for me", run: |c, _| helper_first(c) },
    ]
}

/// "Do it for me": the phone's accessibility recipe `id`, which Kotlin verifies through the platform API (never the
/// tap). When it can't act (helper off, a step not found on this phone) the setting's own panel opens instead and the
/// rule's steps say what to tap there.
fn recipe(ctx: &mut Ctx, id: &str, fallback: &str) -> FixOutcome {
    let res = ctx.phone.call("recipe", json!({ "id": id }));
    if let Ok(v) = &res {
        if v["verified"] == true {
            return FixOutcome::Applied(text("recipe.done", &[]));
        }
    }
    let v = res.unwrap_or_else(|e| json!({"recipe": id, "reason": "error", "error": e}));
    let no_service = v["reason"] == "no_service";
    if !no_service {
        ctx.failed_recipes.push(v);
    }
    let _ = ctx.phone.call("open", json!({ "target": fallback }));
    FixOutcome::Failed(text(if no_service { "recipe.no_service" } else { "recipe.fallback" }, &[]))
}

fn open(ctx: &mut Ctx, target: &str) -> FixOutcome {
    match ctx.phone.call("open", json!({ "target": target })) {
        Ok(_) => FixOutcome::Skipped(text("panel.opened", &[])),
        Err(e) => FixOutcome::Failed(e),
    }
}

/// The Internet row: diagnose and fix, asking before any change (`ask`). A phone whose state can't be read says so.
pub fn run(phone: &dyn Phone, params: &Value, run_id: &str, progress: Progress, failed_recipes: &mut Vec<Value>) -> Report {
    let mut ctx = Ctx { phone, snap: Snapshot::default(), params, failed_recipes: vec![] };
    if let Err(e) = ctx.read() {
        let mut r = crate::report("internet", autoheal_core::Status::Failed, "Autoheal could not fix this automatically.".into());
        r.details = format!("snapshot: {e}");
        return r;
    }
    let (probes, fixes) = (probes(), fixes());
    let engine = Engine { rules: crate::internet_rules(), probes: &probes, fixes: &fixes };
    let mut journal = Journal::new(run_id, None);
    let r = engine.fix(&mut ctx, run_id, &mut journal, progress);
    failed_recipes.append(&mut ctx.failed_recipes);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakePhone, data};
    use autoheal_core::Status;

    fn wifi_ok() -> Snapshot {
        Snapshot {
            wifi_enabled: true,
            transport: Some("wifi".into()),
            wifi_connected: true,
            validated: true,
            has_ip: true,
            gateway: Some("192.168.1.1".into()),
            gateway_ok: Some(true),
            private_dns: "opportunistic".into(),
            dns_ok: true,
            ip_ok: true,
            https_ok: true,
            rssi: Some(-55),
            helper: true,
            ..Default::default()
        }
    }

    #[test]
    fn without_do_it_for_me_one_question_then_wi_fi_without_asking_again() {
        let _d = data();
        let off = Snapshot { wifi_enabled: false, transport: None, validated: false, https_ok: false, dns_ok: false, ip_ok: false, helper: false, ..wifi_ok() };
        assert_eq!(cause(&off).as_deref(), Some("wlan.radio_off_helper"));
        let (r, _) = diagnose(off.clone(), json!(null));
        assert_eq!(r.needs_user.as_ref().map(|n| n.kind.as_str()), Some("confirm_change_setting"));
        // Yes: Do it for me's switch opens.
        let phone = FakePhone::with(&[("snapshot", serde_json::to_value(&off).unwrap()), ("open", json!({}))]);
        let r = run(&phone, &json!({"category": "internet", "answer": {"confirm_change_setting": "yes"}}), "t", &mut |_, _| {}, &mut vec![]);
        assert!(phone.calls.borrow().iter().any(|c| c == r#"open {"target":"accessibility"}"#), "{:?} {r:?}", phone.calls.borrow());
        assert_eq!(r.root_cause.as_deref(), Some("wlan.radio_off_helper"));
        // Back with it on: Wi-Fi is switched on, no second question.
        let on = Snapshot { helper: true, ..off.clone() };
        let after = Snapshot { wifi_enabled: true, transport: Some("wifi".into()), validated: true, https_ok: true, dns_ok: true, ip_ok: true, ..on.clone() };
        let phone = FakePhone::with(&[("snapshot", serde_json::to_value(&on).unwrap()), ("snapshot", serde_json::to_value(&on).unwrap()), ("snapshot", serde_json::to_value(&after).unwrap()), ("recipe", json!({"verified": true}))]);
        let r = run(&phone, &json!({"category": "internet", "answer": {"resume": "wifi_on"}}), "t", &mut |_, _| {}, &mut vec![]);
        assert!(r.needs_user.is_none(), "{r:?}");
        assert!(phone.calls.borrow().iter().any(|c| c.starts_with("recipe")), "{:?} {r:?}", phone.calls.borrow());
    }

    /// The first failing check of one walk over `s` (what the engine takes as the cause).
    fn cause(s: &Snapshot) -> Option<String> {
        [radios(s), link(s), address(s), dns(s), upstream(s)].concat().into_iter().find(|f| !f.ok && crate::internet_rules().find(&f.id).is_some_and(|r| !r.advisory)).map(|f| f.id)
    }

    fn diagnose(s: Snapshot, answer: Value) -> (Report, FakePhone) {
        let phone = FakePhone::with(&[("snapshot", serde_json::to_value(&s).unwrap())]);
        let params = json!({"category": "internet", "answer": answer});
        let r = run(&phone, &params, "t", &mut |_, _| {}, &mut vec![]);
        (r, phone)
    }

    #[test]
    fn verdicts_walk_the_layers() {
        let ok = wifi_ok();
        assert_eq!(cause(&ok), None);
        let cases: Vec<(Snapshot, &str)> = vec![
            (Snapshot { airplane: true, wifi_enabled: false, transport: None, validated: false, https_ok: false, ..ok.clone() }, "net.airplane"),
            (Snapshot { wifi_enabled: false, transport: None, validated: false, https_ok: false, ..ok.clone() }, "wlan.radio_off"),
            (Snapshot { transport: None, wifi_connected: false, validated: false, https_ok: false, ..ok.clone() }, "wlan.not_connected"),
            (Snapshot { has_ip: false, validated: false, https_ok: false, dns_ok: false, ip_ok: false, ..ok.clone() }, "ip.dhcp_failed"),
            (Snapshot { gateway_ok: Some(false), validated: false, https_ok: false, dns_ok: false, ip_ok: false, ..ok.clone() }, "ip.gateway_unreachable"),
            (Snapshot { private_dns: "hostname".into(), private_dns_name: "dns.example".into(), dns_ok: false, validated: false, https_ok: false, ..ok.clone() }, "dns.private_broken"),
            (Snapshot { dns_ok: false, validated: false, https_ok: false, ..ok.clone() }, "dns.unreachable"),
            (Snapshot { captive: true, validated: false, https_ok: false, ..ok.clone() }, "internet.captive_portal"),
            (Snapshot { ip_ok: false, dns_ok: false, validated: false, https_ok: false, ..ok.clone() }, "internet.unreachable"),
            (Snapshot { vpn: true, ip_ok: false, dns_ok: false, validated: false, https_ok: false, ..ok.clone() }, "ip.vpn_blocking"),
            (Snapshot { wifi_enabled: false, transport: Some("cellular".into()), gateway: None, gateway_ok: None, ip_ok: false, dns_ok: false, validated: false, https_ok: false, ..ok.clone() }, "wlan.radio_off"),
        ];
        for (s, want) in cases {
            assert_eq!(cause(&s).as_deref(), Some(want), "{s:?}");
        }
        // A router that ignores pings while the internet works is no fault (the Android emulator's is one).
        assert_eq!(cause(&Snapshot { gateway_ok: Some(false), ..ok.clone() }), None);
        // Wi-Fi off on purpose while mobile data works: nothing is wrong.
        let mobile = Snapshot { wifi_enabled: false, transport: Some("cellular".into()), gateway: None, gateway_ok: None, ..ok.clone() };
        assert_eq!(cause(&mobile), None);
        // Mobile data with Wi-Fi on but out of reach, and nothing comes through: the mobile network.
        let dead_mobile = Snapshot { ip_ok: false, dns_ok: false, validated: false, https_ok: false, ..mobile.clone() };
        assert_eq!(cause(&Snapshot { wifi_enabled: true, ..dead_mobile }).as_deref(), Some("internet.unreachable_mobile"));
    }

    #[test]
    fn its_the_provider_only_with_evidence() {
        let _d = data();
        let down = Snapshot { ip_ok: false, dns_ok: false, validated: false, https_ok: false, ..wifi_ok() };
        let (r, _) = diagnose(down.clone(), json!(null));
        assert_eq!((r.status, r.root_cause.as_deref()), (Status::NotYourFault, Some("internet.unreachable")));
        assert!(r.summary.contains("The phone is fine"), "{}", r.summary);
        // The router never answered: no proof the router and Wi-Fi are fine, so no "not your fault".
        let (r, _) = diagnose(Snapshot { gateway_ok: None, ..down }, json!(null));
        assert_eq!((r.status, r.root_cause.as_deref()), (Status::Failed, Some("internet.unreachable")));
        let (r, _) = diagnose(wifi_ok(), json!(null));
        assert_eq!(r.status, Status::Healthy);
        let weak = Snapshot { rssi: Some(-88), ..wifi_ok() };
        let (r, _) = diagnose(weak, json!(null));
        assert_eq!(r.status, Status::Healthy);
        assert!(r.tips[0].contains("weak"), "a weak signal is a tip while the internet works: {:?}", r.tips);
    }

    #[test]
    fn wifi_off_asks_first_then_runs_the_recipe_and_checks_the_result() {
        let _d = data();
        let off = Snapshot { wifi_enabled: false, transport: None, wifi_connected: false, validated: false, https_ok: false, dns_ok: false, ip_ok: false, has_ip: false, ..wifi_ok() };
        // First run: only the question; nothing is touched.
        let (r, phone) = diagnose(off.clone(), json!(null));
        assert_eq!(r.status, Status::NeedsUser);
        assert_eq!(r.needs_user.as_ref().map(|n| (n.kind.as_str(), n.prompt.as_str())), Some(("confirm_change_setting", "Wi-Fi is off. Turn it on?")));
        assert!(phone.calls.borrow().iter().all(|c| c.starts_with("snapshot")), "{:?}", phone.calls.borrow());

        // Yes: the recipe runs, Kotlin's own check says Wi-Fi is on, the next walk sees it connected.
        let phone = FakePhone::with(&[
            ("snapshot", serde_json::to_value(&off).unwrap()),
            ("snapshot", serde_json::to_value(&off).unwrap()),
            ("snapshot", serde_json::to_value(wifi_ok()).unwrap()),
            ("recipe", json!({"recipe": "wifi_on", "verified": true})),
        ]);
        let params = json!({"category": "internet", "answer": {"confirm_change_setting": "yes"}});
        let r = run(&phone, &params, "t", &mut |_, _| {}, &mut vec![]);
        assert_eq!(r.status, Status::Fixed, "{r:?}");
        assert_eq!(r.summary, "I switched Wi-Fi on.");
        assert!(phone.calls.borrow().iter().any(|c| c == r#"recipe {"id":"wifi_on"}"#));
    }

    #[test]
    fn a_recipe_that_fails_opens_the_panel_and_keeps_the_step_for_the_report() {
        let _d = data();
        let off = Snapshot { wifi_enabled: false, transport: None, validated: false, https_ok: false, dns_ok: false, ip_ok: false, ..wifi_ok() };
        let (_, _) = diagnose(off.clone(), json!(null)); // asks
        let failed = json!({"recipe": "wifi_on", "variant": "aosp", "verified": false, "failed_step": 1, "step_kind": "toggle", "reason": "not_found", "device": {"manufacturer": "Xiaomi"}});
        let phone = FakePhone::with(&[("snapshot", serde_json::to_value(&off).unwrap()), ("recipe", failed), ("open", json!({"opened": true}))]);
        let mut log = vec![];
        let r = run(&phone, &json!({"category": "internet", "answer": {"confirm_change_setting": "yes"}}), "t", &mut |_, _| {}, &mut log);
        assert_eq!((r.status, r.root_cause.as_deref()), (Status::NeedsUser, Some("wlan.radio_off")));
        assert!(r.steps_for_user[0].contains("Wi-Fi panel"));
        assert!(phone.calls.borrow().iter().any(|c| c == r#"open {"target":"wifi_panel"}"#), "fallback: the panel");
        assert_eq!(log.len(), 1);
        assert_eq!(log[0]["device"]["manufacturer"], "Xiaomi");

        // The helper is off: same fallback, nothing to report about the recipe.
        let (_, _) = diagnose(off.clone(), json!(null));
        let phone = FakePhone::with(&[("snapshot", serde_json::to_value(&off).unwrap()), ("recipe", json!({"verified": false, "reason": "no_service"})), ("open", json!({}))]);
        let mut log = vec![];
        let r = run(&phone, &json!({"category": "internet", "answer": {"confirm_change_setting": "yes"}}), "t", &mut |_, _| {}, &mut log);
        assert_eq!(r.status, Status::NeedsUser);
        assert!(log.is_empty());
        assert!(r.actions[0].summary.contains("helper is off"), "{:?}", r.actions);
    }

    #[test]
    fn no_answers_no_change_and_unreadable_phone_says_so() {
        let _d = data();
        let (r, _) = diagnose(Snapshot { wifi_enabled: false, transport: None, validated: false, https_ok: false, ..wifi_ok() }, json!({"confirm_change_setting": "no"}));
        // A "no" without the question asked first never approves anything; it asks.
        assert_eq!(r.status, Status::NeedsUser);
        let phone = FakePhone::default();
        let r = run(&phone, &json!({"category": "internet"}), "t", &mut |_, _| {}, &mut vec![]);
        assert_eq!(r.status, Status::Failed);
    }
}
