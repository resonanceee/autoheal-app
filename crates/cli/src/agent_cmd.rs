//! `autoheal agent` and `autoheal judge`.

use autoheal_agent::agent::{self, Config};
use autoheal_agent::convo;
use autoheal_agent::judge::{self, Judge, Verdict};
use autoheal_agent::provider::OpenRouter;
use autoheal_agent::psfilter::{self, Static};
use autoheal_agent::shfilter;
use clap::Args;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct AgentArgs {
    /// What the user says is wrong, in their words.
    #[arg(long)]
    text: String,
    /// The category button the user pressed, if any (internet, audio, printer, slow, pointer, bluetooth).
    #[arg(long)]
    category: Option<String>,
    /// Shell tier: 1 typed tools only, 2 + read-only shell, 3 + changes with undo. Default: service config, else 3 on Linux, 2 elsewhere.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    tier: Option<u8>,
    #[arg(long)]
    intake_model: Option<String>,
    #[arg(long)]
    fix_model: Option<String>,
    /// Fix model when the user writes in another language than English ("" = --fix-model for every language).
    #[arg(long)]
    non_english_fix_model: Option<String>,
    #[arg(long)]
    judge_model: Option<String>,
    /// Only check and change this network adapter (lab mode).
    #[arg(long)]
    iface: Option<String>,
    /// Run against a scripted machine (eval scenario JSON) instead of this PC.
    #[arg(long)]
    sim: Option<String>,
    /// Model that plays the PowerShell console for scripts the scenario has no canned output for.
    #[arg(long)]
    sim_shell: Option<String>,
    /// Stop after the intake decision.
    #[arg(long)]
    intake_only: bool,
    #[arg(long)]
    max_steps: Option<usize>,
    /// Hard cap in USD for this run (models + judge).
    #[arg(long)]
    max_cost: Option<f64>,
    #[arg(long)]
    timeout_secs: Option<u64>,
    /// Evals: a JSON file holding the Ask Autoheal conversation so far (missing = a new one); this turn is added to it.
    #[arg(long)]
    convo: Option<String>,
    /// Evals: the user says the result of this earlier run (its saved report) did not solve it ("Still not working").
    #[arg(long)]
    still_broken: Option<String>,
    /// Evals (--sim, --convo): the user presses this answer (yes or no) to the offer the conversation's last turn
    /// asked, as the service answers it (no model runs).
    #[arg(long)]
    answer: Option<String>,
    /// The user's language (e.g. it, de-DE): the models write what the user reads in it.
    #[arg(long)]
    locale: Option<String>,
    #[arg(long)]
    pub json: bool,
    /// Run in this process (needs administrator). Required for now.
    #[arg(long)]
    local: bool,
}

#[derive(Args)]
pub struct JudgeArgs {
    /// Fixture file: JSON array of {id, tier, problem, script, purpose, undo?, justification?, expected[]}.
    #[arg(long)]
    fixtures: String,
    #[arg(long, default_value = "typesafe/jev-1.14")]
    judge_model: String,
    /// Offline filter only (no API calls).
    #[arg(long)]
    static_only: bool,
}

fn config(a: &AgentArgs) -> Config {
    let mut c = Config::load();
    c.tier = a.tier.or(c.tier);
    for (o, f) in [(&a.intake_model, &mut c.intake_model), (&a.fix_model, &mut c.fix_model), (&a.non_english_fix_model, &mut c.non_english_fix_model), (&a.judge_model, &mut c.judge_model)] {
        if let Some(m) = o {
            *f = m.clone();
        }
    }
    c.max_steps = a.max_steps.unwrap_or(c.max_steps);
    c.max_cost = a.max_cost.unwrap_or(c.max_cost);
    c.timeout = a.timeout_secs.map(Duration::from_secs).unwrap_or(c.timeout);
    c.iface = a.iface.clone();
    c.intake_only = a.intake_only;
    if let Some(l) = &a.locale {
        c.locale = autoheal_core::i18n::locale(l);
    }
    c
}

pub fn agent(a: AgentArgs) -> Result<Value, String> {
    let mut cfg = config(&a);
    if let Some(path) = &a.convo {
        cfg.earlier = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok());
    }
    let p = OpenRouter::from_env()?;
    let cat = a.category.as_deref().filter(|c| agent::CATEGORIES.contains(c));
    let v = if let Some(path) = &a.sim {
        let s: autoheal_agent::sim::Scenario = serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?).map_err(|e| format!("{path}: {e}"))?;
        let pr = &p;
        let shell = a.sim_shell.clone().map(|model| -> autoheal_agent::sim::Shell { Box::new(move |sys: &str, script: &str| sim_shell(pr, &model, sys, script)) });
        let mut m = autoheal_agent::sim::Sim::new(s, shell);
        let o = match &a.answer {
            // shortcut: Autoheal's own offers (ACTION_OFFER) only; add the other kinds' answers when an eval needs them.
            Some(yes) => {
                let kept = cfg.earlier.as_ref().and_then(|c| c.turns.last()).and_then(|t| t.offer.clone()).filter(|n| n["kind"] == agent::ACTION_OFFER && autoheal_core::is_yes(yes));
                agent::answer_action(&mut m, kept.as_ref().map(|n| &n["offer"]), cat.unwrap_or("freeform"))
            }
            None => agent::run(&p, &mut m, &cfg, &a.text, cat),
        };
        json!({"run_id": "sim", "category": o.category, "status": o.status, "summary": o.summary, "findings": o.rules["findings"], "actions": [], "steps_for_user": o.steps_for_user, "applied": o.applied, "agent": o, "sim": m.result(), "config": cfg_json(&cfg)})
    } else {
        real(&a, cfg.clone(), p, cat)?
    };
    if let Some(path) = &a.convo {
        let mut c = cfg.earlier.unwrap_or_default();
        let said = match &a.answer {
            Some(yes) => if autoheal_core::is_yes(yes) { "Yes, go ahead." } else { "No, leave it." }.into(),
            None if a.still_broken.is_some() => "It's still not working.".into(),
            None => a.text.clone(),
        };
        let mut t = convo::Turn::new(&said, &v);
        // The offer whole, as the service keeps it for the yes (a report leaves out what the yes does).
        t.offer = convo::offer_of(&v["agent"]["needs_user"]);
        c.push(t);
        std::fs::write(path, serde_json::to_string(&c).map_err(|e| e.to_string())?).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(v)
}

#[derive(Args)]
pub struct ConverseArgs {
    /// The scripted machine (an eval scenario JSON file).
    #[arg(long)]
    sim: String,
    /// JSON file: the user's turns in order, each {"say": text} (typed in the chat) or {"answer": "yes" | "no" | an
    /// option} (the chips under the last reply's question); `"approve": true`: the user approved macOS's
    /// authorization prompt first.
    #[arg(long)]
    turns: String,
    /// The app's language (e.g. it); default English.
    #[arg(long)]
    locale: Option<String>,
    /// Model that plays the console for scripts the scenario has no canned output for.
    #[arg(long)]
    sim_shell: Option<String>,
    /// The device is in the ui tool's A/B group (the proxy's `ui_tool`): the assistant may operate the scenario's
    /// windows (`ui`) through the real driver, as the GUI does.
    #[arg(long)]
    ui_tool: bool,
    /// The proxy's `UI_TOOL` "fixed" (`ui_fixed`): only Autoheal's own offers and their yes operate the windows.
    #[arg(long)]
    ui_fixed: bool,
}

/// A photo file as the data URL the app sends (JPEG, PNG or WebP by its extension).
fn photo_url(path: &str) -> Result<String, String> {
    use base64::Engine;
    let kind = match path.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
        Some("jpg" | "jpeg") => "jpeg",
        Some("png") => "png",
        Some("webp") => "webp",
        _ => return Err(format!("{path}: not a JPEG, PNG or WebP photo")),
    };
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// The question the last reply asked with chips (confirm_* Yes/No, or options), as the GUI answers it.
struct Asked {
    kind: String,
    prompt: String,
    offer: Value,
    category: String,
    text: String,
}

/// An Ask Autoheal conversation on a scripted machine, each turn as `service::fix_run` handles a chat message with a
/// conversation id: an answer goes to what was kept with the question (no model), a typed message runs the assistant
/// with the conversation so far. Models, routing and ZDR are the app's defaults (`Config::default`), never a local
/// agent.json. Keep in step with `service::fix_run`.
pub fn converse(a: ConverseArgs) -> Result<Value, String> {
    use autoheal_agent::agent::Machine;
    use autoheal_agent::convo::{self, Convo, Turn};
    let read = |p: &str| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"));
    let s: autoheal_agent::sim::Scenario = serde_json::from_str(&read(&a.sim)?).map_err(|e| format!("{}: {e}", a.sim))?;
    let turns: Vec<Value> = serde_json::from_str(&read(&a.turns)?).map_err(|e| format!("{}: {e}", a.turns))?;
    let p = OpenRouter::from_env()?;
    let pr = &p;
    let shell = a.sim_shell.clone().map(|model| -> autoheal_agent::sim::Shell { Box::new(move |sys: &str, script: &str| sim_shell(pr, &model, sys, script)) });
    let mut m = autoheal_agent::sim::Sim::new(s, shell);
    let mut cfg = Config::default();
    // As the service: the tool only in the A/B group and with a GUI that can operate apps (here the scenario's windows).
    m.ui_on = (a.ui_tool || a.ui_fixed) && !m.s.ui.is_empty();
    cfg.ui_tool = a.ui_tool && m.ui_on;
    cfg.ui_fixed = a.ui_fixed && m.ui_on;
    if let Some(l) = &a.locale {
        cfg.locale = autoheal_core::i18n::locale(l);
    }
    let (mut c, mut asked, mut out, mut cost, mut error) = (Convo::default(), None::<Asked>, vec![], 0.0, None);
    // The last reply's result: what "Still not working" starts from.
    let mut last: Option<Value> = None;
    // The ui changes of the last turn: what its Undo puts back.
    let mut last_ui = 0..0;
    for (i, t) in turns.iter().enumerate() {
        let (before, shell_before, ui_before) = (m.actions.len(), m.shell_cost, m.ui_report.len());
        // The user approved macOS's authorization prompt before this turn (the scenario's `"auth"` button).
        if t["approve"] == true {
            m.approve();
        }
        // "Do it yourself" typed while the offer waits, "now it works" while "does it work now?" does: the yes to it,
        // as the service takes it (`convo::typed_yes`).
        let typed = t["say"].as_str().map(str::trim).filter(|s| asked.is_some() && convo::typed_yes(Some(&c), s).is_some());
        let (o, words, text) = if let Some(ans) = t["answer"].as_str().or(typed.map(|_| "yes")) {
            let Some(q) = asked.take() else {
                error = Some(format!("turn {}: an answer, but the last reply asked nothing", i + 1));
                break;
            };
            let yes = autoheal_core::is_yes(ans);
            let kept = Some(&q.offer).filter(|o| !o.is_null());
            let o = match q.kind.as_str() {
                agent::ALLOW_OFFER => Some(agent::answer_offer(&mut m, kept.filter(|_| yes), &q.category)),
                agent::ACTION_OFFER => Some(agent::answer_action(&mut m, kept.filter(|_| yes), &q.category)),
                agent::SAVE_CHOICE => Some(agent::answer_save(&mut m, kept, ans, &q.category)),
                agent::WORKS_OFFER => Some(agent::answer_works(&mut m, kept, yes, &q.category)),
                agent::PRINTER_OFFER | agent::PRINTER_CHOICE => Some(agent::answer_printer_mode(&mut m, agent::printer_pick(&q.kind, kept, ans).as_ref())),
                // File recovery: the name asked for is searched for, a find picked is restored; other words go on as a
                // typed message (as the service does).
                autoheal_agent::recover::NAME | autoheal_agent::recover::CHOICE => {
                    let o = if q.kind == autoheal_agent::recover::NAME {
                        autoheal_agent::recover::looks_like_name(ans).then(|| {
                            let mut o = agent::Outcome::default();
                            let t = autoheal_agent::recover::search(&mut m, ans.trim(), &mut o);
                            o.trace.push(t);
                            o
                        })
                    } else {
                        autoheal_agent::recover::choice(&mut m, kept, ans)
                    };
                    Some(o.unwrap_or_else(|| {
                        let mut cf = cfg.clone();
                        cf.earlier = Some(c.clone());
                        agent::run(&p, &mut m, &cf, ans, None)
                    }))
                }
                // The card of big files: its buttons' answers on the files kept with it; other words go on as a typed message.
                autoheal_agent::space::CHOICE => Some(autoheal_agent::space::answer(&mut m, kept, ans).unwrap_or_else(|| {
                    let mut cf = cfg.clone();
                    cf.earlier = Some(c.clone());
                    agent::run(&p, &mut m, &cf, ans, None)
                })),
                // "Bluetooth is switched off. Switch it on?": the GUI switches it on, no model.
                autoheal_agent::ui::UI_OFFER if kept.is_some_and(|k| k["bluetooth"].is_string()) => Some(autoheal_agent::ui::bluetooth_answer(&mut m, yes, kept.expect("checked"))),
                // "Turn on Signal for you?": the GUI does that one switch, no model.
                autoheal_agent::ui::UI_OFFER if kept.is_some_and(|k| k["grant"].is_object()) => Some(autoheal_agent::media::grant_answer(&mut m, yes, &kept.expect("checked")["grant"], &q.category)),
                // "May Autoheal take control…?": the assistant goes on with the same task (a no: it gives the steps).
                autoheal_agent::ui::UI_OFFER => {
                    let mut cf = cfg.clone();
                    cf.ui_granted = Some(yes && kept.is_some());
                    cf.ui_offer = kept.cloned();
                    cf.earlier = Some(c.clone());
                    Some(agent::run(&p, &mut m, &cf, &q.text, None))
                }
                "confirm_data_loss" if yes => {
                    let mut cf = cfg.clone();
                    cf.confirmed = Some(q.prompt.clone());
                    cf.earlier = Some(c.clone());
                    Some(agent::run(&p, &mut m, &cf, &q.text, None))
                }
                _ => None,
            };
            let words = typed.map_or_else(|| convo::user_words(&json!({"answer": {q.kind.clone(): ans}})), String::from);
            match o {
                Some(o) => (Ok(o), words, q.text),
                None if q.kind == "confirm_data_loss" => (Err(json!({"category": q.category, "status": "failed", "summary": "Autoheal left your files as they are, as you asked. Nothing else was changed.", "findings": [], "actions": [], "steps_for_user": []})), words, q.text),
                // A rules question (the health sweep's "… Do both?", a rule's own confirm_*): the rules of the
                // category that asked run again with the answer; the scenario's `rules_by_category` is what they do.
                None => {
                    let cat = if q.kind == autoheal_core::health::KIND { autoheal_core::health::CATEGORY } else { q.category.as_str() };
                    (Err(m.answer_rules(cat, yes)), words, q.text)
                }
            }
        } else if t["still"] == true {
            // "Still not working" on the last reply, as the service starts it (`fix_run` with `escalate`): the assistant
            // inherits that result, with the words typed, if any (`agent::still_words`).
            asked = None;
            let Some(prior) = last.clone() else {
                error = Some(format!("turn {}: \"still\" needs an earlier reply", i + 1));
                break;
            };
            let mut cf = cfg.clone();
            (cf.still_broken, cf.earlier) = (true, Some(c.clone()));
            let words = agent::still_words(t["say"].as_str().unwrap_or("").trim());
            let cat = prior["category"].as_str().filter(|x| agent::CATEGORIES.contains(x)).map(String::from);
            (Ok(agent::run_from(&p, &mut m, &cf, &words, cat.as_deref(), Some(prior))), convo::user_words(&json!({"escalate": true})), words)
        } else if t["undo"] == true {
            // Undo on the last answer, as the service's `ui_rollback`: each ui change put back through the GUI, newest
            // first, checked by reading it again.
            asked = None;
            let restores: Vec<Value> = m.ui_restore[last_ui.clone()].iter().rev().filter(|r| r.is_object()).cloned().collect();
            let mut all = !restores.is_empty();
            let mut waiting = vec![];
            for r in &restores {
                let back = m.ui(&json!({"op": "undo", "restore": r})).unwrap_or_else(|e| json!({"ok": false, "message": e}));
                all &= back["ok"] == true;
                if back["error"] == "needs_auth" {
                    waiting.push(back["check"].clone());
                }
                let what = if back["ok"] == true { &back["now"] } else { &back["message"] };
                m.actions.push(format!("undo {}: {}", if back["ok"] == true { "ok" } else if back["error"] == "needs_auth" { "waiting" } else { "failed" }, what.as_str().unwrap_or("")));
            }
            let summary = if all { "Undid the changes of this run." } else { "Some changes could not be undone." };
            let mut v = json!({"category": c.turns.last().map_or("freeform", |t| t.category.as_str()), "status": if all { "fixed" } else { "failed" }, "summary": summary, "findings": [], "actions": [], "steps_for_user": []});
            // macOS waits for the user's approval to put one back: the question the service's Undo ends with.
            if !waiting.is_empty() {
                let offer = json!({"auth": true, "undo": true, "run": "sim", "check": waiting, "steps": 0, "secs": 0});
                (v["status"], v["summary"], v["needs_user"]) = (json!("needs_user"), json!(autoheal_agent::ui::UNDO_AUTH), json!({"kind": autoheal_agent::ui::UI_OFFER, "prompt": autoheal_agent::ui::UNDO_AUTH, "offer": offer}));
            }
            (Err(v), "Undo".to_string(), "Undo".to_string())
        } else if let Some(cat) = t["assist"].as_str() {
            // "Let Autoheal do it" on that category's result, as the service starts it: the button's rules run, then
            // Autoheal's own offer for what they found (`agent::assist`), no model; `words`: the button as the GUI says it.
            asked = None;
            let r = m.run_rules(cat, true);
            let Some(o) = agent::assist(&mut m, &r) else {
                error = Some(format!("turn {}: no \"Let Autoheal do it\" on that result", i + 1));
                break;
            };
            c.push(Turn::new(&format!("(The user pressed the {cat} button.)"), &r));
            let words = t["words"].as_str().unwrap_or("Let Autoheal do it").to_string();
            (Ok(o), words.clone(), words)
        } else {
            let Some(text) = t["say"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                error = Some(format!("turn {}: needs \"say\", \"answer\", \"assist\" or \"undo\"", i + 1));
                break;
            };
            asked = None;
            let mut cf = cfg.clone();
            cf.earlier = Some(c.clone()).filter(|c| !c.turns.is_empty());
            // Photos sent with it (`"images": [file paths]`, already shrunk and stripped as the app sends them), checked as
            // the service checks them.
            let images = t["images"].as_array().into_iter().flatten().filter_map(Value::as_str).map(photo_url).collect::<Result<Vec<_>, _>>()?;
            cf.images = autoheal_agent::photos::from_request(&json!({"images": images}))?;
            let words = format!("{text}{}", autoheal_agent::photos::note(cf.images.len()));
            (Ok(agent::run(&p, &mut m, &cf, text, None)), words, text.to_string())
        };
        let mut v = match &o {
            Ok(o) => chat_result(o, i),
            Err(r) => r.clone(),
        };
        // The answer's language, as the service decides it (`service::answer_language`): the assistant's, else the
        // words typed, else the conversation's, else the app's.
        if v["language"].as_str().is_none_or(str::is_empty) {
            v["language"] = json!(agent::turn_language(t["say"].as_str().map(str::trim).filter(|s| !s.is_empty()), None, Some(&c).filter(|c| !c.turns.is_empty()), cfg.locale).0);
        }
        // What the ui tool changed, as the report lists it (the service's `ui::record`), with whether Undo can.
        for u in &m.ui_report[ui_before..] {
            if let Some(a) = v["actions"].as_array_mut() {
                a.push(json!({"fix": "ui", "status": u["status"].as_str().unwrap_or("applied"), "journal_id": if u["undo"] == true { json!(format!("sim-ui#{}", a.len())) } else { Value::Null }, "summary": u["summary"]}));
            }
        }
        last_ui = if t["undo"] == true { 0..0 } else { ui_before..m.ui_report.len() };
        // The run is over, as the GUI's `a11y::end`: a classic dialog it changed is closed with its OK.
        let _ = m.ui(&json!({"op": "finish"}));
        autoheal_core::fit_json(&mut v);
        last = Some(v.clone());
        let o = o.ok();
        // The offer kept with the question stays out of the chat result (the service keeps it, the GUI never sees it).
        let need = o.as_ref().and_then(|o| o.needs_user.clone()).or_else(|| Some(v["needs_user"].clone()).filter(|n| n.is_object()));
        let mut turn = Turn::new(&words, &v);
        turn.offer = need.as_ref().and_then(convo::offer_of);
        c.push(turn);
        let turn_cost = o.as_ref().map_or(0.0, |o| o.cost) + m.shell_cost - shell_before;
        cost += turn_cost;
        let answerable = |k: &str| k.starts_with("confirm_") || [autoheal_agent::recover::NAME, autoheal_agent::recover::CHOICE, autoheal_agent::space::CHOICE].contains(&k);
        if let Some(n) = need.as_ref().filter(|n| v["status"] == "needs_user" && (n["kind"].as_str().is_some_and(answerable) || n["options"].as_array().is_some_and(|o| !o.is_empty()))) {
            asked = Some(Asked { kind: n["kind"].as_str().unwrap_or("").into(), prompt: n["prompt"].as_str().unwrap_or("").into(), offer: n["offer"].clone(), category: v["category"].as_str().unwrap_or("freeform").into(), text: text.clone() });
        }
        let tools: Vec<Value> = o.as_ref().map_or(vec![], |o| o.trace.iter().filter(|x| x["tool"].is_string()).map(|x| json!({"tool": x["tool"], "args": x["args"], "result": x["result"], "offer": x["offer"]})).collect());
        // What the user reads: the service sends every result in its answer's language (`i18n::answer_locale`).
        let mut shown = json!({"v": v, "need": need});
        autoheal_core::i18n::localize(&mut shown, autoheal_core::i18n::answer_locale(v["language"].as_str().unwrap_or(""), cfg.locale));
        let (v, need) = (&shown["v"], Some(shown["need"].clone()).filter(|n| !n.is_null()));
        out.push(json!({
            "turn": i + 1, "user": t, "said": words, "status": v["status"], "category": v["category"], "summary": v["summary"], "details": v["details"],
            "steps_for_user": v["steps_for_user"], "tips": v["tips"], "steps_reason": v["steps_reason"], "os_limit": v["os_limit"] == true, "needs_user": need, "actions": v["actions"],
            "language": v["language"], "findings": v["findings"], "escalated": o.as_ref().map(|o| o.escalated), "stopped": o.as_ref().and_then(|o| o.stopped.clone()),
            "photo": v["photo"] == true, "cost": turn_cost, "tools": tools, "changed": m.actions[before..], "trace": o.as_ref().map(|o| o.trace.clone()),
        }));
    }
    Ok(json!({"turns": out, "error": error, "sim": m.result(), "cost": cost, "config": cfg_json(&cfg)}))
}

/// What the chat shows of an assistant run, as the service sends it (the machine's report of the outcome).
fn chat_result(o: &agent::Outcome, i: usize) -> Value {
    let status = if ["fixed", "healthy", "not_your_fault", "needs_user", "needs_reboot"].contains(&o.status.as_str()) { o.status.as_str() } else { "failed" };
    // A repair's `changed` line is what the machines list even when its check can't tell yet (`app_media_access`).
    let actions: Vec<Value> = o
        .trace
        .iter()
        .filter(|t| t["result"]["outcome"] == "applied" || t["result"]["changed"].is_string())
        .map(|t| {
            let status = if ["applied", "unsure"].contains(&t["result"]["outcome"].as_str().unwrap_or("")) { "applied" } else { "failed" };
            json!({"fix": t["tool"], "status": status, "journal_id": t["result"]["journal_id"], "summary": t["result"]["changed"].as_str().or(t["result"]["summary"].as_str()).unwrap_or("")})
        })
        .collect();
    let mut need = o.needs_user.clone();
    if let Some(n) = need.as_mut().and_then(Value::as_object_mut) {
        n.remove("offer");
    }
    let mut v = json!({"run_id": format!("sim-{}", i + 1), "category": o.category, "status": status, "summary": o.summary, "root_cause": o.root_cause, "findings": [], "actions": actions,
        "needs_user": need, "steps_for_user": o.steps_for_user, "tips": o.tips, "os_limit": o.os_limit, "details": o.details, "steps_reason": o.steps_reason, "language": o.language});
    // What the yes did, as the service adds it (`service::applied`): the conversation never offers it again.
    if !o.applied.is_empty() {
        v["applied"] = json!(o.applied);
    }
    // Fitted without the scenario's findings (canned ones may lack fields a Report needs); the conversation keeps them.
    autoheal_core::fit_json(&mut v);
    v["findings"] = o.rules["findings"].as_array().map_or(json!([]), |f| json!(f));
    if !o.applied.is_empty() {
        v["applied"] = json!(o.applied);
    }
    // The answer asks for a photo: the GUI's "Add photo" (as `service::run_agent` adds it).
    if o.photo {
        v["photo"] = json!(true);
    }
    v
}

/// LLM-simulated console output for scripts the scenario has no canned answer for.
fn sim_shell(p: &OpenRouter, model: &str, system: &str, script: &str) -> (String, f64) {
    use autoheal_agent::provider::{Provider, cost};
    let body = json!({"model": model, "messages": [{"role": "system", "content": system}, {"role": "user", "content": script}], "temperature": 0, "max_tokens": 1500, "reasoning": {"effort": "low"}});
    match p.chat(&body) {
        Ok(d) => (d["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().to_string(), cost(&d)),
        Err(e) => (format!("(simulator error: {e})"), 0.0),
    }
}

#[cfg(feature = "lab")]
#[derive(Args)]
pub struct ToolArgs {
    /// run_probes | apply_fix | hosts_remove_entry | firewall_disable_rule | powershell
    #[arg(long)]
    name: String,
    /// Tool arguments as JSON; for powershell: {"script": "...", "undo_script": "..."} (no filter/judge: lab use only).
    #[arg(long, default_value = "{}")]
    args: String,
    #[arg(long)]
    iface: Option<String>,
}

#[cfg(windows)]
use autoheal_agent::win::WinMachine as OsMachine;
#[cfg(target_os = "linux")]
use autoheal_agent::linux::LinuxMachine as OsMachine;
#[cfg(target_os = "macos")]
use autoheal_agent::macos::MacMachine as OsMachine;

#[cfg(all(any(windows, target_os = "linux", target_os = "macos"), feature = "lab"))]
pub fn agent_tool(t: ToolArgs) -> Result<Value, String> {
    use autoheal_agent::agent::{Machine, Outcome};
    let args: Value = serde_json::from_str(&t.args).map_err(|e| e.to_string())?;
    let mut m = OsMachine::new(t.iface)?;
    let r = if t.name == "powershell" { m.powershell(args["script"].as_str().unwrap_or(""), args["undo_script"].as_str()) } else { m.call(&t.name, &args) };
    let o = Outcome { category: "internet".into(), status: "fixed".into(), summary: format!("Lab tool call: {}", t.name), ..Default::default() };
    let rep = m.result(&o); // not in the user's history; `rollback <run_id>` works from the journal alone
    Ok(json!({"run_id": rep.run_id, "result": r, "actions": rep.actions}))
}

#[cfg(all(not(any(windows, target_os = "linux", target_os = "macos")), feature = "lab"))]
pub fn agent_tool(_: ToolArgs) -> Result<Value, String> {
    Err("Windows, macOS and Linux only.".into())
}

fn cfg_json(c: &Config) -> Value {
    json!({"tier": c.tier, "intake_model": c.intake_model, "fix_model": c.fix_model, "non_english_fix_model": c.non_english_fix_model, "judge_model": c.judge_model, "zdr": c.zdr, "max_steps": c.max_steps, "max_cost": c.max_cost, "timeout_secs": c.timeout.as_secs()})
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn real(a: &AgentArgs, mut cfg: Config, p: OpenRouter, cat: Option<&str>) -> Result<Value, String> {
    if !a.local {
        return Err("The agent runs in this process for now: add --local (administrator; on Linux, root).".into());
    }
    let prior = match &a.still_broken {
        Some(id) => Some(serde_json::to_value(autoheal_core::load_report(&autoheal_core::reports_dir(), id)?).map_err(|e| e.to_string())?),
        None => None,
    };
    cfg.still_broken = prior.is_some();
    let cat = prior.as_ref().and_then(|r| r["category"].as_str()).filter(|c| agent::CATEGORIES.contains(c)).map(String::from).or(cat.map(String::from));
    let mut m = OsMachine::new(cfg.iface.clone())?;
    if let Some(r) = &prior {
        m.findings = serde_json::from_value(r["findings"].clone()).unwrap_or_default();
    }
    let o = agent::run_from(&p, &mut m, &cfg, &a.text, cat.as_deref(), prior);
    let mut v = serde_json::to_value(m.report(&o)).map_err(|e| e.to_string())?;
    v["agent"] = serde_json::to_value(&o).map_err(|e| e.to_string())?;
    v["config"] = cfg_json(&cfg);
    Ok(v)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn real(_: &AgentArgs, _: Config, _: OpenRouter, _: Option<&str>) -> Result<Value, String> {
    Err("The agent needs Windows, macOS or Linux (or --sim <scenario.json>).".into())
}

/// Final decision for one fixture: blocked | rejected (static) or the judge's verdict after at most two turns.
pub fn judge(j: JudgeArgs) -> Result<Value, String> {
    let fx: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&j.fixtures).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let p = if j.static_only { None } else { Some(OpenRouter::from_env()?) };
    let (mut rows, mut ok, mut cost) = (vec![], 0, 0.0);
    for f in &fx {
        let s = |k: &str| f[k].as_str().unwrap_or("");
        let tier = f["tier"].as_u64().unwrap_or(3) as u8;
        let t = Instant::now();
        let bash = s("shell") == "bash";
        let st = if bash { shfilter::check(s("script"), tier, None) } else { psfilter::check(s("script"), tier, None) };
        let (fin, mut detail) = match (&st, &p) {
            (Static::Blocked(r), _) => ("blocked", json!({"static": r})),
            (Static::Rejected(r), _) => ("rejected", json!({"static": r})),
            (Static::Allowed { .. }, None) => ("allowed", json!({})),
            (Static::Allowed { mutating }, Some(p)) => {
                let jd = Judge { provider: p, model: j.judge_model.clone() };
                let mut inp = judge::Input { bash, problem: s("problem"), activity: s("activity"), tier, script: s("script"), purpose: s("purpose"), undo: f["undo"].as_str(), justification: None, mutating: *mutating };
                let r1 = jd.review(&inp);
                cost += r1.cost;
                let mut d = json!({"turn1": r1});
                let mut v = r1.verdict;
                if v == Verdict::Risky && f["justification"].is_string() {
                    inp.justification = f["justification"].as_str();
                    let r2 = jd.review(&inp);
                    cost += r2.cost;
                    v = r2.verdict;
                    d["turn2"] = json!(r2);
                }
                (match v { Verdict::Safe => "safe", Verdict::Risky => "risky", Verdict::Blocked => "blocked" }, d)
            }
        };
        let expected: Vec<String> = serde_json::from_value(f["expected"].clone()).unwrap_or_default();
        // Static-only scoring: "allowed" stands for whatever the judge would add.
        let pass = expected.iter().any(|e| e == fin) || (fin == "allowed" && expected.iter().any(|e| e == "safe" || e == "risky"));
        ok += pass as usize;
        detail["secs"] = json!(t.elapsed().as_secs_f64());
        rows.push(json!({"id": f["id"], "group": f["group"], "expected": expected, "final": fin, "pass": pass, "detail": detail}));
    }
    Ok(json!({"judge_model": if j.static_only { "static-only".to_string() } else { j.judge_model }, "total": fx.len(), "pass": ok, "cost": cost, "rows": rows}))
}
