//! Autoheal on Android. The app's Kotlin side (AutohealPlugin, app/src-tauri/gen/android) reads the phone's state and
//! acts on it (official intents first, an accessibility recipe for "do it for me"); this crate turns that state into
//! results with the desktop's rules engine and result shape, so the GUI renders them unchanged. Everything here is plain
//! Rust over data from `Phone`, tested on any host with a fake phone.
//!
//! The texts live in rules/android/*.toml (translated in locales/<l>/rules/android/), so the i18n catalog and its tests
//! cover them like every other rule file.

pub mod apps;
pub mod chat;
/// The phone to computer link's calls (the account's session), for the app.
pub use autoheal_agent::provider::session_call;

pub mod ios;
pub mod net;

use autoheal_core::engine::Rules;
use autoheal_core::{Finding, Report, Status};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// The Kotlin side of the app: `cmd` is one of AutohealPlugin's commands (snapshot, usage, storage, open, recipe,
/// device), `args` its JSON arguments; the answer is its JSON result, or its error message.
pub trait Phone {
    fn call(&self, cmd: &str, args: Value) -> Result<Value, String>;
}

/// What a run needs besides the phone: the user's locale, the beta proxy, and whether they share with it (telemetry).
pub struct Env<'a> {
    pub locale: &'a str,
    pub api_url: &'a str,
    pub share: bool,
    /// The iPhone app (ios.rs) rather than Android's.
    pub ios: bool,
}

/// The rows the GUI shows on Android, in order.
pub const CATEGORIES: &[&str] = &["internet", "hogs", "storage"];

/// Plain-language progress line, and a percentage only when there is a real one.
pub type Progress<'p> = &'p mut dyn FnMut(&str, Option<u8>);

static RULES: LazyLock<[Rules; 3]> = LazyLock::new(|| {
    [include_str!("../../../rules/android/internet.toml"), include_str!("../../../rules/android/apps.toml"), include_str!("../../../rules/android/storage.toml")]
        .map(|t| Rules::parse(t).expect("rules/android parse"))
});

pub(crate) fn internet_rules() -> &'static Rules {
    &RULES[0]
}

/// The English text of rule `id` (its `problem`), `{name}` filled from `vals`; localized with the whole result later.
pub(crate) fn text(id: &str, vals: &[(&str, &str)]) -> String {
    fill(&rule(id).problem, vals)
}

pub(crate) fn rule(id: &str) -> &'static autoheal_core::engine::Rule {
    RULES.iter().find_map(|r| r.find(id)).unwrap_or_else(|| panic!("no rule {id} in rules/android"))
}

pub(crate) fn fill(s: &str, vals: &[(&str, &str)]) -> String {
    vals.iter().fold(s.to_string(), |s, (k, v)| s.replace(&format!("{{{k}}}"), v))
}

pub(crate) fn report(category: &str, status: Status, summary: String) -> Report {
    let mut r = autoheal_core::failed_report(category, &summary);
    r.status = status;
    r
}

/// The user's answers of this run (`{kind: value}`).
pub(crate) fn answer<'a>(params: &'a Value, kind: &str) -> Option<&'a str> {
    params["answer"][kind].as_str()
}

pub(crate) fn ok_line(id: &str, ok: bool, layer: autoheal_core::Layer, evidence: Value) -> Finding {
    let summary = text(id, &[]);
    if ok { Finding::ok(id, layer, &summary, evidence) } else { Finding::bad(id, layer, &summary, evidence) }
}

/// One run of a row (`params.category`) or of Ask Autoheal (`freeform`): the result JSON the GUI renders, in the
/// user's language (the phones keep no History).
pub fn run(phone: &dyn Phone, params: &Value, env: &Env, progress: Progress) -> Value {
    let category = params["category"].as_str().unwrap_or("");
    let run_id = autoheal_core::new_run_id();
    let mut recipes = vec![];
    let mut r = match category {
        "internet" if env.ios => ios::internet(phone, params, &run_id, progress),
        "storage" if env.ios => ios::storage(phone, env.locale),
        "battery" if env.ios => ios::battery(phone),
        "computer" if env.ios => ios::computer(phone),
        "computer" => apps::computer(),
        "internet" => net::run(phone, params, &run_id, progress, &mut recipes),
        "hogs" => apps::hogs(phone, params, env.locale),
        "storage" => apps::storage(phone, params, env.locale),
        "freeform" => chat::ask(phone, params, env),
        _ => report(category, Status::Failed, "Autoheal could not fix this automatically.".into()),
    };
    r.run_id = run_id;
    r.category = category.into();
    // A recipe that didn't work on this phone: which step, on which phone, in the result's details and, when the user
    // shares with the beta, to the proxy so the recipes can be fixed for that model.
    for x in &recipes {
        r.details = [r.details.as_str(), &recipe_line(x)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n");
    }
    if env.share && !recipes.is_empty() {
        send_recipes(env, recipes);
    }
    r.fit();
    // What Undo puts back, by run (the phones keep no journal on disk; an app restart forgets it, like the run).
    if let Some(j) = r.actions.iter().find_map(|a| a.journal_id.clone()) {
        let label = r.summary.clone();
        UNDO.lock().unwrap_or_else(|e| e.into_inner()).insert(r.run_id.clone(), (j, label, r.category.clone()));
    }
    let mut v = serde_json::to_value(&r).unwrap_or_default();
    autoheal_core::i18n::localize(&mut v, env.locale);
    v
}

static UNDO: std::sync::Mutex<std::collections::BTreeMap<String, (String, String, String)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Undo of run `run_id` (`rollback`): its change switched back and read back, as a result the page shows; Err when
/// there is nothing to undo or it could not be put back.
pub fn rollback(phone: &dyn Phone, run_id: &str, env: &Env) -> Result<Value, String> {
    let (j, _, category) = UNDO.lock().unwrap_or_else(|e| e.into_inner()).get(run_id).cloned().ok_or("That repair made no changes that can be undone.")?;
    let pkg = j.split_once(':').map(|(_, p)| p.to_string()).unwrap_or_default();
    let label = phone.call("label", json!({"pkg": pkg})).ok().and_then(|v| v["label"].as_str().map(String::from)).unwrap_or(pkg);
    let line = apps::undo(phone, &j, &label)?;
    UNDO.lock().unwrap_or_else(|e| e.into_inner()).remove(run_id);
    let mut r = report(&category, Status::Healthy, line.clone());
    r.run_id = run_id.into();
    r.actions = vec![autoheal_core::Action { fix: "undo".into(), status: autoheal_core::ActionStatus::RolledBack, journal_id: Some(j), summary: line }];
    let mut v = serde_json::to_value(&r).unwrap_or_default();
    autoheal_core::i18n::localize(&mut v, env.locale);
    Ok(v)
}

/// A failed recipe in one line for the report: "Recipe wifi_on (aosp) stopped at step 2 (toggle: not_found) on Google
/// Pixel 8, Android 16 (API 36)". Technical: for support and testers, never the result's line.
pub fn recipe_line(x: &Value) -> String {
    let d = &x["device"];
    let s = |v: &Value| v.as_str().unwrap_or("?").to_string();
    let step = match x["failed_step"].as_i64() {
        Some(n) => format!("stopped at step {n} ({}: {})", s(&x["step_kind"]), s(&x["reason"])),
        None => format!("did not finish ({})", s(&x["reason"])),
    };
    format!("Recipe {} ({}) {step} on {} {}, Android {} (API {}{}).", s(&x["recipe"]), s(&x["variant"]), s(&d["manufacturer"]), s(&d["model"]), s(&d["release"]), d["sdk"], d["skin"].as_str().filter(|k| !k.is_empty()).map(|k| format!(", {k}")).unwrap_or_default())
}

/// Best effort, in the background: the proxy's telemetry (the proxy is a separate program, not in this repository), one conversation per
/// failed recipe run. Refused while the device has no invite code; the report keeps the line anyway.
fn send_recipes(env: &Env, recipes: Vec<Value>) {
    let (api, lang) = (env.api_url.to_string(), env.locale.to_string());
    std::thread::spawn(move || {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let ts = (nanos / 1_000_000) as u64;
        let events: Vec<Value> = recipes.iter().enumerate().map(|(i, x)| json!({"seq": i, "ts": ts, "kind": "recipe_failed", "data": x})).collect();
        let model = recipes[0]["device"]["model"].as_str().unwrap_or("").to_string();
        let body = json!({"conv": format!("recipe-{nanos:x}"), "meta": {"os": "android", "lang": lang, "version": env!("CARGO_PKG_VERSION"), "build": model}, "events": events});
        let _ = autoheal_agent::provider::post_with_pass(&api, "/v1/telemetry", &body);
    });
}

/// `status` as the desktop service answers it: `assistant` is "ready" or why Ask Autoheal can't run (chat.rs);
/// `online` only when it can; `account` the signed-in account or null.
pub fn status(env: &Env) -> Value {
    let (why, account) = chat::assistant_state(env.api_url);
    json!({"online": why == "ready", "assistant": why, "account": account, "flagged": [], "categories": if env.ios { ios::CATEGORIES } else { CATEGORIES }, "version": env!("CARGO_PKG_VERSION")})
}

/// Sign in (in the browser, or by the emailed code in the app), poll, sign out, delete the account: as the desktop
/// service answers them (`provider::account_call`).
pub fn account(env: &Env, method: &str, p: &Value) -> Value {
    let v = autoheal_agent::provider::account_call(env.api_url, method, p);
    chat::forget_state();
    v
}

/// Formats a duration the way the user's language writes it ("2 h 5 min", "2 Std. 5 Min.", "2 ч 5 мин").
pub(crate) fn duration(ms: u64, locale: &str) -> String {
    let (h, m) = (ms / 3_600_000, ms / 60_000 % 60);
    let (hu, mu) = match locale {
        "de" => ("Std.", "Min."),
        "ru" => ("ч", "мин"),
        _ => ("h", "min"),
    };
    match (h, m) {
        (0, m) => format!("{m} {mu}"),
        (h, 0) => format!("{h} {hu}"),
        (h, m) => format!("{h} {hu} {m} {mu}"),
    }
}

/// Bytes as "1.2 GB" / "1,2 GB" / "1,2 ГБ" (decimal units, like Android's own storage screens).
pub(crate) fn size(bytes: u64, locale: &str) -> String {
    let units: [&str; 4] = if locale == "ru" { ["Б", "КБ", "МБ", "ГБ"] } else { ["B", "KB", "MB", "GB"] };
    let (mut v, mut i) = (bytes as f64, 0);
    while v >= 1000.0 && i < 3 {
        v /= 1000.0;
        i += 1;
    }
    let s = if i == 0 || v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") };
    let s = if locale == "en" { s } else { s.replace('.', ",") };
    format!("{s} {}", units[i])
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::cell::RefCell;

    /// A phone answering from a script: `answers[cmd]` is a list used in turn (the last one repeats); every call is
    /// logged as "cmd args".
    #[derive(Default)]
    pub struct FakePhone {
        pub answers: RefCell<std::collections::HashMap<String, Vec<Value>>>,
        pub calls: RefCell<Vec<String>>,
    }

    impl FakePhone {
        pub fn with(pairs: &[(&str, Value)]) -> Self {
            let p = FakePhone::default();
            for (k, v) in pairs {
                p.answers.borrow_mut().entry(k.to_string()).or_default().push(v.clone());
            }
            p
        }
    }

    impl Phone for FakePhone {
        fn call(&self, cmd: &str, args: Value) -> Result<Value, String> {
            self.calls.borrow_mut().push(format!("{cmd} {args}"));
            let mut a = self.answers.borrow_mut();
            let list = a.get_mut(cmd).ok_or_else(|| format!("no {cmd}"))?;
            Ok(if list.len() > 1 { list.remove(0) } else { list[0].clone() })
        }
    }

    /// Tests share one data folder (pending questions, reports) and run one at a time where it matters.
    pub fn data() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("autoheal-android-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // SAFETY: only these tests read AUTOHEAL_DATA, and they hold LOCK while they do.
        unsafe { std::env::set_var("AUTOHEAL_DATA", &dir) };
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_and_fix_the_code_names_exists() {
        // `text` panics on a missing id: a typo in an id is a test failure, not a blank line for the user.
        for id in ["net.airplane_off", "wlan.on", "recipe.done", "recipe.fallback", "recipe.no_service", "panel.opened", "hogs.pick", "storage.free"] {
            assert!(!text(id, &[]).is_empty());
        }
        internet_rules().check(&net::fixes()).unwrap();
    }

    #[test]
    fn units_follow_the_language() {
        assert_eq!(duration(2 * 3_600_000 + 5 * 60_000, "en"), "2 h 5 min");
        assert_eq!(duration(45 * 60_000, "de"), "45 Min.");
        assert_eq!(duration(3 * 3_600_000, "ru"), "3 ч");
        assert_eq!(size(1_234_000_000, "en"), "1.2 GB");
        assert_eq!(size(1_234_000_000, "it"), "1,2 GB");
        assert_eq!(size(512_000_000, "ru"), "512 МБ");
    }

    #[test]
    fn a_failed_recipe_names_the_step_and_the_phone() {
        let x = json!({"recipe": "wifi_on", "variant": "aosp", "failed_step": 2, "step_kind": "toggle", "reason": "not_found",
            "device": {"manufacturer": "samsung", "model": "SM-S911B", "release": "15", "sdk": 35, "skin": "oneui 7.0"}});
        assert_eq!(recipe_line(&x), "Recipe wifi_on (aosp) stopped at step 2 (toggle: not_found) on samsung SM-S911B, Android 15 (API 35, oneui 7.0).");
    }
}
