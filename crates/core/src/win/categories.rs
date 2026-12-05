//! Rule categories besides internet: audio, printer, slow, pointer, bluetooth, driver, camera, display, keyboard, battery. Same
//! engine, journal and report as internet; each category has its own probes, fixes and rules/<category>.toml.

use super::{Ctx, audio, battery, bluetooth, camera, display, driver, keyboard, pointer, printer, ps_json, ps_long, slow};
use crate::engine::{Engine, Fix, Probe, Progress, Rules};
use crate::journal::Journal;
use crate::quick::Flag;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const CATEGORIES: &[&str] = &["audio", "printer", "slow", "pointer", "bluetooth", "driver", "camera", "display", "keyboard", "battery"];

/// One read-only script of a quick check: key in the batch output, script, list (winlogic::batch_script).
pub type Part = (&'static str, String, bool);

/// Rules, probes, fixes, and the quick check: its read-only PowerShell parts (one batch) and the judge that turns
/// their output (`{key: output}`) into findings, adding what it reads in-process.
type Parts = (&'static str, &'static [Probe<Ctx>], &'static [Fix<Ctx>], fn() -> Vec<Part>, fn(&mut Ctx, &Value) -> Vec<crate::Finding>);

fn parts(category: &str) -> Option<Parts> {
    Some(match category {
        "audio" => (audio::RULES, audio::PROBES, audio::FIXES, audio::quick_parts, audio::quick_of),
        "printer" => (printer::RULES, printer::PROBES, printer::FIXES, printer::quick_parts, printer::quick_of),
        "slow" => (slow::RULES, slow::PROBES, slow::FIXES, slow::quick_parts, slow::quick_of),
        "pointer" => (pointer::RULES, pointer::PROBES, pointer::FIXES, pointer::quick_parts, pointer::quick_of),
        "bluetooth" => (bluetooth::RULES, bluetooth::PROBES, bluetooth::FIXES, bluetooth::quick_parts, bluetooth::quick_of),
        "driver" => (driver::RULES, driver::PROBES, driver::FIXES, driver::quick_parts, driver::quick_of),
        "camera" => (camera::RULES, camera::PROBES, camera::FIXES, camera::quick_parts, camera::quick_of),
        "display" => (display::RULES, display::PROBES, display::FIXES, display::quick_parts, display::quick_of),
        "keyboard" => (keyboard::RULES, keyboard::PROBES, keyboard::FIXES, keyboard::quick_parts, keyboard::quick_of),
        "battery" => (battery::RULES, battery::PROBES, battery::FIXES, battery::quick_parts, battery::quick_of),
        _ => return None,
    })
}

/// One diagnose (`fix=false`) or diagnose+fix run of a category; None if it isn't one of CATEGORIES.
pub fn run(category: &str, fix: bool, answers: HashMap<String, String>, progress: Progress) -> Option<crate::Report> {
    let (text, probes, fixes, _, _) = parts(category)?;
    let rules = Rules::parse(text).expect("rules/<category>.toml is embedded and tested");
    rules.check(fixes).expect("rules reference registered fixes");
    let eng = Engine { rules: &rules, probes, fixes };
    let mut ctx = Ctx::new(None, answers);
    let run_id = crate::new_run_id();
    let mut r = if fix {
        let mut j = Journal::new(&run_id, Some(crate::data_dir().join("journal")));
        eng.fix(&mut ctx, &run_id, &mut j, progress)
    } else {
        eng.report_diagnosis(&mut ctx, &run_id, progress)
    };
    // Nothing acute slows it down: the health sweep looks further and offers what it finds (it only asks).
    if category == "slow" && r.status == crate::Status::Healthy && r.actions.is_empty() {
        progress("Looking for other things that slow the computer down", None);
        let h = super::health::run(false, HashMap::new());
        if h.status != crate::Status::Healthy {
            r = h;
        }
    }
    r.category = category.into();
    let _ = crate::save_report(&crate::reports_dir(), &r);
    Some(r)
}

/// `crate::quick::auto_fix`: a fix run of `category` only when its diagnosis finds `root_cause`.
pub fn auto_fix(category: &str, root_cause: &str) -> Option<crate::Report> {
    let (text, probes, fixes, _, _) = parts(category)?;
    let rules = Rules::parse(text).ok()?;
    let cause = Engine { rules: &rules, probes, fixes }.cause(&mut Ctx::new(None, HashMap::new()))?;
    let auto = HashMap::from([(crate::quick::AUTO.to_string(), "yes".to_string())]);
    (cause.id == root_cause).then(|| run(category, true, auto, &mut |_, _| {}))?
}

/// Hardware many computers simply don't have (a desktop has no touchpad or battery, a PC may have no microphone): never flagged
/// by the quick check. A very low brightness is often a choice (0% is still readable on many laptop panels), so it is fixed
/// only when the user asks, unless they opt in to automatic brightening. A device switched off in Device Manager is
/// usually the user's choice: the health sweep names a graphics card switched off, a click on Driver any device.
/// Bluetooth switched off is often on purpose too: flagged only for a user who asked in the tour (`quick::OPT_IN`).
pub(crate) const NOT_FLAGGED: &[&str] = &["pointer.no_touchpad", "bluetooth.no_adapter", "bluetooth.off", "bluetooth.airplane_mode", "bluetooth.radio_hw_off", "camera.missing", "audio.no_speaker", "audio.no_mic", "battery.none", "display.too_dark", "slow.power_saver", "battery.saver_always", "driver.disabled"];

/// Quick check of one rules category (crate::quick::quick_check): the category's quick parts (read-only, no fix, no
/// question, nothing saved, no helper in the user's session), from the round's prefetch when there is a fresh one,
/// else in a PowerShell run of its own; each failing finding that has a rule becomes a flag. Budget: well under the
/// service's 3 s per category. None: unknown category. `opt_in`: NOT_FLAGGED root causes the user asked to see anyway
/// (`quick::OPT_IN`).
pub fn quick_check(category: &str, opt_in: &[&str]) -> Option<Vec<Flag>> {
    let (text, _, _, quick_parts, judge) = parts(category)?;
    let rules = Rules::parse(text).ok()?;
    let v = prefetched(category).unwrap_or_else(|| ps_batch(&quick_parts()));
    let findings = judge(&mut Ctx::new(None, HashMap::new()), &v);
    Some(crate::engine::flags(category, &rules, &findings).into_iter().filter(|f| crate::quick::flagged(&f.root_cause, NOT_FLAGGED, opt_in)).collect())
}

/// Each category's share of a round, in the PowerShell run: from its start until the category is left behind.
const ROUND_BUDGET_MS: u64 = 2500;
/// The whole run, PowerShell's start included; then it is killed and every category reads on its own.
const ROUND_LIMIT: Duration = Duration::from_secs(8);
/// A prefetch older than this is not used (the round that made it moved on, e.g. a repair ran in between).
const FRESH: Duration = Duration::from_secs(60);

static PREFETCHED: Mutex<Option<(Instant, HashMap<String, Value>)>> = Mutex::new(None);

fn prefetch_store() -> std::sync::MutexGuard<'static, Option<(Instant, HashMap<String, Value>)>> {
    PREFETCHED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The quick-check round's reads for `categories`, in one PowerShell run (winlogic::round_script), kept for the
/// quick_check calls that follow; a category that timed out or failed there reads on its own. Returns the timings
/// (`{round_ms, <category>: {ms, at} | {at, timeout} | {at, error}}`, for the lab).
pub fn prefetch(categories: &[&str]) -> Value {
    let scripts: Vec<(&str, String)> = categories.iter().filter_map(|c| Some((*c, batch(&(parts(c)?.3)())))).collect();
    let t = Instant::now();
    let raw: Value = ps_long(&crate::winlogic::round_script(&scripts, ROUND_BUDGET_MS), ROUND_LIMIT)
        .map_err(|e| debug(&format!("quick round failed: {e}")))
        .ok()
        .and_then(|o| serde_json::from_str(&o).ok())
        .unwrap_or_default();
    *prefetch_store() = Some((Instant::now(), crate::winlogic::round_results(&raw)));
    let mut timings = serde_json::json!({"round_ms": t.elapsed().as_millis() as u64});
    for (c, r) in raw.as_object().into_iter().flatten() {
        timings[c] = r.as_object().map(|o| o.iter().filter(|(k, _)| *k != "v").map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    }
    timings
}

fn debug(msg: &str) {
    if std::env::var_os("AUTOHEAL_DEBUG").is_some() {
        eprintln!("{msg}");
    }
}

/// The category's part of a fresh prefetch, taken (used once).
fn prefetched(category: &str) -> Option<Value> {
    let mut g = prefetch_store();
    let (at, m) = g.as_mut()?;
    if at.elapsed() > FRESH {
        return None;
    }
    m.remove(category)
}

/// Objects a PowerShell expression emits, always as a list (ConvertTo-Json unrolls a one-element array).
pub fn ps_list(expr: &str) -> Vec<Value> {
    ps_json(&format!("@{{l=@({expr})}}")).ok().map(|v| crate::winlogic::ps_items(&v["l"])).unwrap_or_default()
}

fn batch(parts: &[Part]) -> String {
    crate::winlogic::batch_script(&parts.iter().map(|(k, s, l)| (*k, s.as_str(), *l)).collect::<Vec<_>>())
}

/// Several read-only probe scripts in one PowerShell run (winlogic::batch_script): `{key: output}`.
pub fn ps_batch(parts: &[Part]) -> Value {
    ps_json(&batch(parts)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn rules_reference_real_fixes() {
        for c in super::CATEGORIES {
            let (text, _, fixes, _, _) = super::parts(c).unwrap();
            crate::engine::Rules::parse(text).unwrap().check(fixes).unwrap();
        }
    }
}
