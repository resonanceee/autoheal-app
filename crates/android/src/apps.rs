//! Battery and data hogs, and the storage overview. Android tells no app another app's battery use, so the hogs are
//! the apps with the most screen time and data over 7 days (UsageStatsManager, NetworkStatsManager: usage access the
//! user grants). Every change is the user's pick, then Android's own screen for it (app info, uninstall, storage).

use crate::{Phone, answer, report, rule, text};
use autoheal_core::i18n::tr;
use autoheal_core::{Finding, Layer, NeedsUser, Report, Status};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct App {
    pub pkg: String,
    pub label: String,
    /// Time on screen over the last 7 days, ms.
    pub fg_ms: u64,
    /// Mobile + Wi-Fi bytes over the last 7 days; None: not readable.
    pub data_bytes: Option<u64>,
    /// App size (code, data, cache) for the storage overview; None: not readable.
    pub size_bytes: Option<u64>,
    /// Built into the phone (FLAG_SYSTEM): no uninstall, and on ColorOS no battery page to limit it.
    pub system: bool,
}

/// Whether this phone lets an app's background activity be limited: ColorOS shows no battery page for built-in apps
/// (checked on the Oppo A74: YouTube, Google Play). Elsewhere the recipe finds out and falls back honestly.
pub fn limitable(a: &App, skin: &str) -> bool {
    !(a.system && skin.starts_with("coloros"))
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Usage {
    pub granted: bool,
    pub apps: Vec<App>,
}

/// An app counts as a hog from 1 hour on screen or 500 MB of data in 7 days; at most 5 are offered.
const MIN_FG_MS: u64 = 3_600_000;
const MIN_DATA: u64 = 500_000_000;
pub const SHOWN: usize = 5;

/// The apps to offer, heaviest first: screen time, with data use as the tie-breaker weight (1 GB ~ 1 hour).
pub fn rank(apps: &[App]) -> Vec<App> {
    let score = |a: &App| a.fg_ms as f64 / 3_600_000.0 + a.data_bytes.unwrap_or(0) as f64 / 1e9;
    let mut v: Vec<App> = apps.iter().filter(|a| a.fg_ms >= MIN_FG_MS || a.data_bytes.unwrap_or(0) >= MIN_DATA).cloned().collect();
    v.sort_by(|a, b| score(b).total_cmp(&score(a)));
    v.truncate(SHOWN);
    v
}

/// The `hogs.*` option labels in the user's language, and back: which one the user picked.
const ACTIONS: [&str; 3] = ["hogs.restrict", "hogs.uninstall", "hogs.keep"];

fn option(id: &str, locale: &str) -> String {
    tr(&text(id, &[]), locale)
}

pub fn hogs(phone: &dyn Phone, params: &Value, locale: &str) -> Report {
    // The question about usage access, answered.
    match answer(params, "confirm_usage_access") {
        Some(a) if autoheal_core::is_yes(a) => {
            let _ = phone.call("open", json!({"target": "usage_access"}));
            let mut r = report("hogs", Status::NeedsUser, text("hogs.no_access", &[]));
            r.steps_for_user = rule("hogs.no_access").steps.clone();
            r.steps_reason = Some("os_forbids".into());
            return r;
        }
        Some(_) => return report("hogs", Status::Failed, text("hogs.no_access", &[])),
        None => {}
    }
    let usage: Usage = match phone.call("usage", json!({})).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
        Ok(u) => u,
        Err(e) => {
            let mut r = report("hogs", Status::Failed, "Autoheal could not fix this automatically.".into());
            r.details = format!("usage: {e}");
            return r;
        }
    };
    if !usage.granted {
        let q = rule("hogs.no_access").ask.clone();
        let mut r = report("hogs", Status::NeedsUser, q.clone());
        r.needs_user = Some(NeedsUser { kind: "confirm_usage_access".into(), ssid: None, query: None, router: None, prompt: q, options: vec![] });
        return r;
    }
    // Third answer, when "Do it for me" was off: switch it on first (the app rides in the question's kind).
    if let Some(pkg) = params["answer"].as_object().and_then(|o| o.keys().find_map(|k| k.strip_prefix("confirm_helper:"))) {
        let label = usage.apps.iter().find(|a| a.pkg == pkg).map_or(pkg.to_string(), |a| a.label.clone());
        return restrict(phone, params, pkg, &[("app", label.as_str())]);
    }
    // Second answer: what to do with the app picked (its package rides in the question's kind).
    if let Some((kind, pick)) = params["answer"].as_object().and_then(|o| o.iter().find(|(k, _)| k.starts_with("hog_action:"))) {
        let pkg = kind.trim_start_matches("hog_action:");
        let label = usage.apps.iter().find(|a| a.pkg == pkg).map_or(pkg.to_string(), |a| a.label.clone());
        let pick = pick.as_str().unwrap_or("");
        // The label in either language, or the action's id itself (the page's rerun after "Do it for me" was switched on).
        let chosen = ACTIONS.iter().find(|id| **id == pick || [option(id, locale), text(id, &[])].iter().any(|o| o == pick));
        let vals = [("app", label.as_str())];
        return match chosen.copied() {
            Some("hogs.restrict") if usage.apps.iter().any(|a| a.pkg == pkg && !limitable(a, &device_skin(phone))) => {
                let mut r = report("hogs", Status::Healthy, text("hogs.cant", &vals));
                r.steps_reason = Some("os_forbids".into());
                r
            }
            Some("hogs.restrict") => restrict(phone, params, pkg, &vals),
            Some("hogs.uninstall") => opened(phone, json!({"target": "uninstall", "pkg": pkg}), "hogs.uninstall_opened", &vals),
            _ => report("hogs", Status::Healthy, text("hogs.kept", &vals)),
        };
    }
    let skin = phone.call("device", json!({})).ok().and_then(|d| d["skin"].as_str().map(String::from)).unwrap_or_default();
    let all = rank(&usage.apps);
    let findings = all.iter().map(|a| app_line(a, locale)).collect::<Vec<_>>();
    // Only what this phone lets Autoheal change is offered (never "limit" an app that can't be limited here).
    let top: Vec<App> = all.iter().filter(|a| limitable(a, &skin)).cloned().collect();
    // First answer: the app picked; asks what to do with it.
    if let Some(app) = answer(params, "pick_app").and_then(|l| top.iter().chain(&usage.apps).find(|a| a.label == l)) {
        let q = text("hogs.what", &[("app", &app.label)]);
        let mut r = report("hogs", Status::NeedsUser, q.clone());
        // A built-in app can't be uninstalled: that option only for the others.
        let options = ACTIONS.iter().filter(|id| !(app.system && **id == "hogs.uninstall")).map(|id| option(id, locale)).collect();
        r.needs_user = Some(NeedsUser { kind: format!("hog_action:{}", app.pkg), ssid: None, query: None, router: None, prompt: q, options });
        r.findings = findings.into_iter().filter(|f| f.evidence["pkg"] == app.pkg.as_str()).collect();
        return r;
    }
    // Heavy apps, but none this phone lets anyone limit (built-in apps on ColorOS): said so, nothing offered.
    if top.is_empty() && !all.is_empty() {
        let names = all.iter().take(3).map(|a| a.label.as_str()).collect::<Vec<_>>().join(", ");
        let mut r = report("hogs", Status::Healthy, text("hogs.none_limitable", &[("apps", &names)]));
        r.steps_reason = Some("os_forbids".into());
        r.findings = findings.into_iter().map(|f| Finding { ok: true, ..f }).collect();
        return r;
    }
    if top.is_empty() {
        let rules = &crate::RULES[1];
        let mut r = report("hogs", Status::Healthy, rules.healthy.clone());
        r.tips = rules.healthy_tips.clone();
        // What was looked at: the most used apps all the same, as checks that passed.
        let mut used: Vec<&App> = usage.apps.iter().filter(|a| a.fg_ms > 0).collect();
        used.sort_by_key(|a| std::cmp::Reverse(a.fg_ms));
        r.findings = used.into_iter().take(SHOWN).map(|a| Finding { ok: true, ..app_line(a, locale) }).collect();
        return r;
    }
    let q = text("hogs.pick", &[]);
    let mut r = report("hogs", Status::NeedsUser, q.clone());
    r.needs_user = Some(NeedsUser { kind: "pick_app".into(), ssid: None, query: None, router: None, prompt: q, options: top.iter().map(|a| a.label.clone()).collect() });
    r.findings = findings;
    r
}

fn app_line(a: &App, locale: &str) -> Finding {
    let time = crate::duration(a.fg_ms, locale);
    let summary = match a.data_bytes {
        Some(b) => text("hogs.app", &[("app", &a.label), ("time", &time), ("data", &crate::size(b, locale))]),
        None => text("hogs.app_screen", &[("app", &a.label), ("time", &time)]),
    };
    Finding::bad("hogs.app", Layer::Local, &summary, json!({"pkg": a.pkg, "fg_ms": a.fg_ms, "data_bytes": a.data_bytes}))
}

/// "Stop it running in the background": Autoheal switches it in Android's own settings (the restrict_background
/// recipe, the switch read back on the screen: no API reads another app's restriction), with an Undo. "Do it for me"
/// off: asks to switch it on first (then the page runs this again on the way back); declined, or a screen the recipe
/// can't match (built-in apps have no battery page on ColorOS): the app's page opens and the steps say what to tap.
fn restrict(phone: &dyn Phone, params: &Value, pkg: &str, vals: &[(&str, &str)]) -> Report {
    let app_page = || opened(phone, json!({"target": "app_details", "pkg": pkg}), "hogs.restrict_opened", vals);
    let helper = phone.call("device", json!({})).is_ok_and(|d| d["helper"] == true);
    if !helper {
        // The question names the app (a yes/no carries no other answer with it).
        return match answer(params, &format!("confirm_helper:{pkg}")) {
            Some(a) if autoheal_core::is_yes(a) => {
                let _ = phone.call("open", json!({"target": "accessibility"}));
                let mut r = report("hogs", Status::NeedsUser, text("hogs.helper_opened", &[]));
                r.steps_for_user = rule("hogs.helper_opened").steps.clone();
                r.steps_reason = Some("os_forbids".into());
                r
            }
            Some(_) => app_page(),
            None => {
                let q = rule("hogs.need_helper").ask.clone();
                let q = crate::fill(&q, vals);
                let mut r = report("hogs", Status::NeedsUser, q.clone());
                r.needs_user = Some(NeedsUser { kind: format!("confirm_helper:{pkg}"), ssid: None, query: None, router: None, prompt: q, options: vec![] });
                r
            }
        };
    }
    let res = phone.call("recipe", json!({"id": "restrict_background", "pkg": pkg})).unwrap_or_default();
    if res["verified"] == true {
        let line = text("hogs.restricted", vals);
        let mut r = report("hogs", Status::Fixed, line.clone());
        r.actions = vec![autoheal_core::Action { fix: "restrict_background".into(), status: autoheal_core::ActionStatus::Applied, journal_id: Some(format!("allow_background:{pkg}")), summary: line }];
        return r;
    }
    let mut r = app_page();
    r.details = crate::recipe_line(&res);
    r
}

/// Undo of a change a recipe made (`journal_id` "<recipe>:<pkg>", e.g. allow_background:com.example): the inverse
/// recipe, read back the same way. Ok: the line for the result; Err: it could not be put back.
pub fn undo(phone: &dyn Phone, journal_id: &str, label: &str) -> Result<String, String> {
    let (recipe, pkg) = journal_id.split_once(':').ok_or("nothing to undo")?;
    let res = phone.call("recipe", json!({"id": recipe, "pkg": pkg}))?;
    if res["verified"] == true { Ok(text("hogs.allowed", &[("app", label)])) } else { Err(crate::recipe_line(&res)) }
}

fn device_skin(phone: &dyn Phone) -> String {
    phone.call("device", json!({})).ok().and_then(|d| d["skin"].as_str().map(String::from)).unwrap_or_default()
}

/// How to check this phone more deeply from a computer (Autoheal's read-only Android check over USB).
pub fn computer() -> Report {
    let mut r = report("computer", Status::NeedsUser, text("computer.deeper", &[]));
    r.steps_for_user = rule("computer.deeper").steps.clone();
    r
}

/// Android's own screen for the change opened; the user finishes it there (the rule's steps).
fn opened(phone: &dyn Phone, target: Value, id: &str, vals: &[(&str, &str)]) -> Report {
    if let Err(e) = phone.call("open", target) {
        let mut r = report("hogs", Status::Failed, "Autoheal could not fix this automatically.".into());
        r.details = e;
        return r;
    }
    let mut r = report("hogs", Status::NeedsUser, text(id, vals));
    r.steps_for_user = rule(id).steps.iter().map(|s| crate::fill(s, vals)).collect();
    r.steps_reason = Some("user_choice".into());
    r
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Storage {
    pub total: u64,
    pub free: u64,
    pub apps: Vec<App>,
}

/// Almost full: under 10% or under 2 GB free.
pub fn low(s: &Storage) -> bool {
    s.free < s.total / 10 || s.free < 2_000_000_000
}

pub fn storage(phone: &dyn Phone, params: &Value, locale: &str) -> Report {
    match answer(params, "confirm_open_storage") {
        Some(a) if autoheal_core::is_yes(a) => {
            if let Err(e) = phone.call("open", json!({"target": "manage_storage"})) {
                let mut r = report("storage", Status::Failed, "Autoheal could not fix this automatically.".into());
                r.details = e;
                return r;
            }
            let mut r = report("storage", Status::NeedsUser, text("storage.opened", &[]));
            r.steps_for_user = rule("storage.opened").steps.clone();
            r.steps_reason = Some("user_choice".into());
            return r;
        }
        Some(_) => return report("storage", Status::Healthy, text("storage.kept", &[])),
        None => {}
    }
    let s: Storage = match phone.call("storage", json!({})).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
        Ok(s) => s,
        Err(e) => {
            let mut r = report("storage", Status::Failed, "Autoheal could not fix this automatically.".into());
            r.details = format!("storage: {e}");
            return r;
        }
    };
    let vals = [("free", crate::size(s.free, locale)), ("total", crate::size(s.total, locale))];
    let vals: Vec<(&str, &str)> = vals.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut findings = vec![if low(&s) {
        Finding::bad("storage.low", Layer::Local, &text("storage.low", &vals), json!({"free": s.free, "total": s.total}))
    } else {
        Finding::ok("storage.free", Layer::Local, &text("storage.free", &vals), json!({"free": s.free, "total": s.total}))
    }];
    let mut big: Vec<&App> = s.apps.iter().filter(|a| a.size_bytes.is_some()).collect();
    big.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    for a in big.into_iter().take(SHOWN) {
        let size = crate::size(a.size_bytes.unwrap_or(0), locale);
        findings.push(Finding::ok("storage.app", Layer::Local, &text("storage.app", &[("app", &a.label), ("size", &size)]), json!({"pkg": a.pkg})));
    }
    let mut r = if low(&s) {
        let q = rule("storage.low").ask.clone();
        let mut r = report("storage", Status::NeedsUser, q.clone());
        r.root_cause = Some("storage.low".into());
        r.needs_user = Some(NeedsUser { kind: "confirm_open_storage".into(), ssid: None, query: None, router: None, prompt: q, options: vec![] });
        r
    } else {
        let rules = &crate::RULES[2];
        let mut r = report("storage", Status::Healthy, rules.healthy.clone());
        r.tips = rules.healthy_tips.clone();
        r
    };
    r.findings = findings;
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakePhone;

    fn app(pkg: &str, h: f64, mb: Option<u64>) -> Value {
        json!({"pkg": pkg, "label": pkg.to_uppercase(), "fg_ms": (h * 3_600_000.0) as u64, "data_bytes": mb.map(|m| m * 1_000_000)})
    }

    #[test]
    fn hogs_are_ranked_and_small_apps_left_out() {
        let apps: Vec<App> = serde_json::from_value(json!([app("a", 0.2, Some(10)), app("b", 5.0, Some(100)), app("c", 0.5, Some(3000)), app("d", 2.0, None)])).unwrap();
        let top: Vec<String> = rank(&apps).into_iter().map(|a| a.pkg).collect();
        assert_eq!(top, ["b", "c", "d"], "c: 3 GB of data in half an hour counts; a: too little");
        // Nothing heavy: healthy, and the apps looked at show as passed checks.
        let light = FakePhone::with(&[("usage", json!({"granted": true, "apps": [app("x", 0.2, Some(5))]}))]);
        let r = hogs(&light, &json!({}), "en");
        assert_eq!((r.status, r.findings.len(), r.findings[0].ok), (Status::Healthy, 1, true));
    }

    #[test]
    fn hogs_flow_asks_for_access_then_offers_the_apps_then_opens_android_s_screen() {
        let _d = crate::fake::data();
        let none = FakePhone::with(&[("usage", json!({"granted": false})), ("open", json!({}))]);
        let r = hogs(&none, &json!({}), "en");
        assert_eq!(r.needs_user.as_ref().unwrap().kind, "confirm_usage_access");
        let r = hogs(&none, &json!({"answer": {"confirm_usage_access": "yes"}}), "en");
        assert_eq!(r.status, Status::NeedsUser);
        assert!(none.calls.borrow().iter().any(|c| c.contains("usage_access")));

        let phone = FakePhone::with(&[("usage", json!({"granted": true, "apps": [app("com.video", 6.0, Some(2500)), app("com.chat", 1.5, Some(80))]})), ("open", json!({}))]);
        let r = hogs(&phone, &json!({}), "en");
        let n = r.needs_user.clone().unwrap();
        assert_eq!((n.kind.as_str(), n.options.clone()), ("pick_app", vec!["COM.VIDEO".to_string(), "COM.CHAT".into()]));
        assert_eq!(r.findings[0].summary, "COM.VIDEO: 6 h on screen, 2.5 GB of data in 7 days.");

        let r = hogs(&phone, &json!({"answer": {"pick_app": "COM.VIDEO"}}), "it");
        let n = r.needs_user.clone().unwrap();
        assert_eq!(n.kind, "hog_action:com.video");
        assert_eq!(n.options.len(), 3);
        // "Do it for me" off: asked to switch it on first; declined: the app's page and the steps.
        // The pick comes back in the user's language.
        let r = hogs(&phone, &json!({"answer": {"hog_action:com.video": n.options[0]}}), "it");
        assert_eq!(r.needs_user.as_ref().unwrap().kind, "confirm_helper:com.video");
        let r = hogs(&phone, &json!({"answer": {"confirm_helper:com.video": "yes"}}), "it");
        assert_eq!(r.steps_reason.as_deref(), Some("os_forbids"));
        assert!(phone.calls.borrow().iter().any(|c| c.contains("accessibility")));
        let r = hogs(&phone, &json!({"answer": {"confirm_helper:com.video": "no"}}), "it");
        assert_eq!(r.status, Status::NeedsUser);
        assert!(phone.calls.borrow().iter().any(|c| c == r#"open {"pkg":"com.video","target":"app_details"}"#), "{:?}", phone.calls.borrow());
        assert!(r.steps_for_user[0].contains("Restricted"));
        let r = hogs(&phone, &json!({"answer": {"hog_action:com.video": "Uninstall it"}}), "en");
        assert_eq!(r.summary, "Android asks whether to uninstall COM.VIDEO.");
        let r = hogs(&phone, &json!({"answer": {"hog_action:com.video": "Leave it as it is"}}), "en");
        assert_eq!(r.status, Status::Healthy);
    }

    #[test]
    fn built_in_apps_on_coloros_are_never_offered_to_limit() {
        let _d = crate::fake::data();
        let mut yt = app("com.google.android.youtube", 6.0, Some(2500));
        yt["system"] = json!(true);
        let calc = app("com.calc", 2.0, Some(10));
        let only_builtin = FakePhone::with(&[("usage", json!({"granted": true, "apps": [yt.clone()]})), ("device", json!({"skin": "coloros V13.0.0"}))]);
        let r = hogs(&only_builtin, &json!({}), "en");
        assert_eq!((r.status, r.needs_user.is_none()), (Status::Healthy, true));
        assert_eq!(r.summary, "The apps used most can't be limited on this phone.");
        let mixed = FakePhone::with(&[("usage", json!({"granted": true, "apps": [yt.clone(), calc]})), ("device", json!({"skin": "coloros V13.0.0"}))]);
        assert_eq!(hogs(&mixed, &json!({}), "en").needs_user.unwrap().options, vec!["COM.CALC".to_string()]);
        let r = hogs(&mixed, &json!({"answer": {"hog_action:com.google.android.youtube": "Stop it running in the background"}}), "en");
        assert_eq!(r.summary, "COM.GOOGLE.ANDROID.YOUTUBE can't be limited on this phone.");
        // Elsewhere (a Pixel) a built-in app may be offered; never "Uninstall it" for it.
        let pixel = FakePhone::with(&[("usage", json!({"granted": true, "apps": [yt]})), ("device", json!({"skin": ""}))]);
        let r = hogs(&pixel, &json!({"answer": {"pick_app": "COM.GOOGLE.ANDROID.YOUTUBE"}}), "en");
        assert!(!r.needs_user.unwrap().options.contains(&"Uninstall it".to_string()));
    }

    #[test]
    fn with_do_it_for_me_autoheal_restricts_it_itself_and_only_says_so_when_read_back() {
        let _d = crate::fake::data();
        let apps = json!({"granted": true, "apps": [app("com.video", 6.0, Some(2500))]});
        let ask = json!({"answer": {"hog_action:com.video": "Stop it running in the background"}});
        let done = FakePhone::with(&[("usage", apps.clone()), ("device", json!({"helper": true})), ("recipe", json!({"verified": true}))]);
        let r = hogs(&done, &ask, "en");
        assert_eq!((r.status, r.summary.as_str()), (Status::Fixed, "COM.VIDEO no longer runs in the background."));
        assert_eq!(r.actions[0].journal_id.as_deref(), Some("allow_background:com.video"));
        assert!(done.calls.borrow().iter().any(|c| c == r#"recipe {"id":"restrict_background","pkg":"com.video"}"#));
        // Not read back (a built-in app without a battery page): never "stopped", the app's page instead.
        let missed = FakePhone::with(&[("usage", apps), ("device", json!({"helper": true})), ("recipe", json!({"verified": false, "reason": "not_found"})), ("open", json!({}))]);
        let r = hogs(&missed, &ask, "en");
        assert_eq!(r.status, Status::NeedsUser);
        assert!(r.actions.is_empty() && r.details.contains("not_found"));
        // Undo: the inverse recipe, read back.
        let undo = FakePhone::with(&[("recipe", json!({"verified": true}))]);
        assert_eq!(super::undo(&undo, "allow_background:com.video", "Video").unwrap(), "Autoheal let Video run in the background again.");
    }

    #[test]
    fn storage_offers_android_s_screen_only_when_almost_full() {
        let full = FakePhone::with(&[("storage", json!({"total": 64_000_000_000u64, "free": 1_500_000_000u64, "apps": [{"pkg": "x", "label": "X", "size_bytes": 9_000_000_000u64}]})), ("open", json!({}))]);
        let r = storage(&full, &json!({}), "en");
        assert_eq!((r.status, r.needs_user.as_ref().map(|n| n.kind.as_str())), (Status::NeedsUser, Some("confirm_open_storage")));
        assert_eq!(r.findings[1].summary, "X: 9.0 GB.");
        let r = storage(&full, &json!({"answer": {"confirm_open_storage": "yes"}}), "en");
        assert_eq!(r.status, Status::NeedsUser);
        assert!(full.calls.borrow().iter().any(|c| c.contains("manage_storage")));
        let fine = FakePhone::with(&[("storage", json!({"total": 64_000_000_000u64, "free": 30_000_000_000u64}))]);
        let r = storage(&fine, &json!({}), "de");
        assert_eq!(r.status, Status::Healthy);
        assert_eq!(r.findings[0].summary, "30,0 GB free of 64,0 GB.");
    }
}
