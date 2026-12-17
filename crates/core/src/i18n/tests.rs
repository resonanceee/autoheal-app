use super::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn catalog(entries: &[(&str, Text)], locale: &str) -> Catalog {
    let mut c = Catalog { exact: HashMap::new(), templates: vec![], plural: PluralRules::create(locale.parse::<unic_langid::LanguageIdentifier>().unwrap(), PluralRuleType::CARDINAL).ok(), language: String::new(), words: HashMap::new(), options: HashMap::new() };
    for (en, t) in entries {
        let t = match t {
            Text::One(s) => Text::One(s.clone()),
            Text::Plural(m) => Text::Plural(m.clone()),
        };
        c.add(en, t);
    }
    c.templates.sort_by_key(|(ps, _)| std::cmp::Reverse(ps.iter().map(|p| if let Part::Lit(l) = p { l.len() } else { 0 }).sum::<usize>()));
    c
}

fn one(s: &str) -> Text {
    Text::One(s.into())
}

fn forms(f: &[(&str, &str)]) -> Text {
    Text::Plural(f.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

#[test]
fn templates_match_whole_texts_and_fill_translated_values() {
    let c = catalog(
        &[
            ("{b} blocks the microphone for {s}.", one("{b} blocca il microfono per {s}.")),
            ("Changing the sound setting failed: {e}", one("Modifica dell'audio non riuscita: {e}")),
            ("{0} Please restart the computer to finish the repair.", one("{0} Riavvia il computer per finire la riparazione.")),
            ("I unmuted the sound.", one("Ho riattivato l'audio.")),
            ("microphone", one("microfono")),
        ],
        "it",
    );
    assert_eq!(c.text("Google Chrome blocks the microphone for meet.google.com."), "Google Chrome blocca il microfono per meet.google.com.");
    assert_eq!(c.text("Changing the sound setting failed: exit 1. try again"), "Modifica dell'audio non riuscita: exit 1. try again");
    assert_eq!(c.text("I unmuted the sound. Please restart the computer to finish the repair."), "Ho riattivato l'audio. Riavvia il computer per finire la riparazione.", "a template whose value is a known text");
    assert_eq!(c.text("Something new."), "Something new.", "unknown text stays English");
    assert_eq!(c.text(""), "");
}

#[test]
fn joined_sentences_are_translated_piece_by_piece() {
    let c = catalog(
        &[
            ("I switched WiFi back on.", one("Ho riacceso il WiFi.")),
            ("The internet behind your router is down. Restart the router.", one("Internet dietro il router non funziona. Riavvia il router.")),
            ("Autoheal could not fix this automatically.", one("Autoheal non è riuscito a risolverlo da solo.")),
        ],
        "it",
    );
    let en = "I switched WiFi back on. The internet behind your router is down. Restart the router. Autoheal could not fix this automatically.";
    assert_eq!(c.text(en), "Ho riacceso il WiFi. Internet dietro il router non funziona. Riavvia il router. Autoheal non è riuscito a risolverlo da solo.");
    assert_eq!(c.text("I switched WiFi back on. A new sentence."), "Ho riacceso il WiFi. A new sentence.");
}

/// A template's placeholder never swallows the next sentence when every sentence is known by itself.
#[test]
fn a_placeholder_does_not_take_the_next_sentence() {
    let c = catalog(&[("Autoheal never closes {app}.", one("Autoheal non chiude mai {app}.")), ("{app} is not open.", one("{app} non è aperto.")), ("{0} Please restart.", one("{0} Riavvia."))], "it");
    assert_eq!(c.text("Autoheal never closes Finder. Pages is not open."), "Autoheal non chiude mai Finder. Pages non è aperto.");
    assert_eq!(c.text("Something new. Pages is not open."), "Something new. Pages is not open.".replace("Pages is not open.", "Pages non è aperto."));
    assert_eq!(c.text("One thing. Another. Please restart."), "One thing. Another. Riavvia.", "no sentence known alone: the whole match stays");
}

#[test]
fn values_that_are_names_or_lists_of_names_are_translated() {
    let mut c = catalog(&[("{names} is switched on.", one("{names} è attivo.")), ("{names} are switched on.", one("Sono attivi: {names}."))], "it");
    c.words = [("Sticky Keys", "Tasti permanenti"), ("Narrator", "Assistente vocale"), ("{a} and {b}", "{a} e {b}")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(c.text("Sticky Keys is switched on."), "Tasti permanenti è attivo.");
    assert_eq!(c.text("Sticky Keys, Mouse Keys and Narrator are switched on."), "Sono attivi: Tasti permanenti, Mouse Keys e Assistente vocale.");
    assert_eq!(c.text("  Sticky Keys is switched on."), "  Tasti permanenti è attivo.", "surrounding space is kept");
}

#[test]
fn russian_plurals_follow_cldr() {
    let c = catalog(&[("{n} print jobs are stuck.", forms(&[("one", "{n} задание зависло."), ("few", "{n} задания зависли."), ("many", "{n} заданий зависло."), ("other", "{n} задания зависло.")]))], "ru");
    let t = |n: u32| c.text(&format!("{n} print jobs are stuck."));
    assert_eq!(t(1), "1 задание зависло.");
    assert_eq!(t(21), "21 задание зависло.");
    assert_eq!(t(3), "3 задания зависли.");
    assert_eq!(t(5), "5 заданий зависло.");
    assert_eq!(t(11), "11 заданий зависло.");
}

#[test]
fn locale_negotiation_falls_back_to_english() {
    assert_eq!(locale("it-IT"), "it");
    assert_eq!(locale("de_CH.UTF-8"), "de");
    assert_eq!(locale("RU"), "ru");
    assert_eq!(locale("pt-BR"), "en");
    assert_eq!(locale(""), "en");
    assert_eq!(locales(), ["de", "en", "it", "ru"]);
    assert_eq!(language("it"), "Italian");
    assert_eq!(language("en"), "English");
    // Issue #29: an answer goes out in the language it was written in; one Autoheal has no texts for, in the app's.
    assert_eq!([answer_locale("en", "de"), answer_locale("de", "en"), answer_locale("ru", "de"), answer_locale("other", "it"), answer_locale("", "de"), answer_locale("fr", "en")], ["en", "de", "ru", "it", "de", "en"]);
}

#[test]
fn localize_renders_results_and_leaves_evidence_and_ids() {
    let mut v = serde_json::json!([{
        "run_id": "2026-11-27T15:04:05Z-ab12", "category": "audio", "status": "fixed", "root_cause": "audio.speaker_muted",
        "summary": "I unmuted the sound.",
        "findings": [{"id": "audio.speaker", "ok": true, "before_ok": false, "summary": "The sound was muted · unmuted", "evidence": {"summary": "The sound was muted · unmuted"}}],
        "actions": [], "steps_for_user": ["Restart the computer."], "needs_user": null,
    }]);
    localize(&mut v, "it");
    let r = &v[0];
    assert_eq!(r["summary"], tr("I unmuted the sound.", "it"));
    assert_ne!(r["summary"], "I unmuted the sound.", "a rule's `fixed` text is translated");
    assert_ne!(r["findings"][0]["summary"], "The sound was muted · unmuted");
    assert_eq!(r["findings"][0]["evidence"]["summary"], "The sound was muted · unmuted");
    assert_ne!(r["steps_for_user"][0], "Restart the computer.");
    assert_eq!((r["root_cause"].as_str(), r["status"].as_str()), (Some("audio.speaker_muted"), Some("fixed")));
    let mut en = v.clone();
    localize(&mut en, "en");
    assert_eq!(en, v);
}

/// A healthy result's short line and its tips (`tips`, from `healthy_tips`) both come out in the user's language.
#[test]
fn healthy_results_come_out_translated_with_their_tips() {
    for (path, en) in files::RULE_FILES {
        let en: toml::Table = en.parse().unwrap();
        let tips: Vec<serde_json::Value> = en["healthy_tips"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().into()).collect();
        let mut v = serde_json::json!({"status": "healthy", "summary": en["healthy"].as_str(), "tips": tips});
        localize(&mut v, "de");
        let de = file(&format!("de/rules/{path}")).unwrap();
        assert_eq!(v["summary"].as_str(), de["healthy"].as_str(), "{path}");
        let want: Vec<&str> = de["healthy_tips"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(v["tips"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect::<Vec<_>>(), want, "{path}");
    }
}

/// Names the code puts into sentences (winlogic::TOGGLES, linux/keyboard.rs HELPERS, linux::load_module's `what`,
/// appinfo::install_line's months).
const WORDS: &[&str] = &[
    "{a} and {b}",
    "Sticky Keys",
    "Filter Keys",
    "Toggle Keys",
    "Mouse Keys",
    "High contrast",
    "Narrator",
    "Magnifier",
    "Slow Keys",
    "Bounce Keys",
    "the screen reader",
    "Zoom (the screen magnifier)",
    "High Contrast",
    "camera",
    "Bluetooth",
    // appinfo::install_line's months.
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A choice's buttons (`repair::save_choice`, issue #40): `[options]` in every locale, rendered whole as `options`
/// and never inside a sentence, where "Save" is the app's own button.
#[test]
fn options_are_buttons_only() {
    for l in locales().into_iter().filter(|l| *l != BASE) {
        let m = file(&format!("{l}/messages.toml")).unwrap_or_default();
        let have: BTreeSet<&str> = m.get("options").and_then(|v| v.as_table()).into_iter().flatten().filter(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty())).map(|(k, _)| k.as_str()).collect();
        assert_eq!(have, ["Cancel", "Don't save", "Save"].into_iter().collect(), "{l}/messages.toml [options]");
        let mut v = serde_json::json!({"summary": "Pressed \"Save\" in Audacity, as you chose.", "needs_user": {"options": ["Save", "Don't save", "Cancel", "HP LaserJet"]}});
        localize(&mut v, l);
        assert!(v["summary"].as_str().unwrap().contains("Save"), "{l}: the app's button keeps its name: {v}");
        assert_ne!(v["needs_user"]["options"][1], "Don't save", "{l}");
        assert_eq!(v["needs_user"]["options"][3], "HP LaserJet", "{l}");
        assert_eq!(label("Don't save", l), v["needs_user"]["options"][1].as_str().unwrap(), "{l}");
    }
}

#[test]
fn words_are_translated_everywhere() {
    let names: Vec<&str> = crate::winlogic::TOGGLES.iter().map(|t| t.2).collect();
    assert!(names.iter().all(|n| WORDS.contains(n)), "a keyboard helper's name is missing from WORDS");
    for l in locales().into_iter().filter(|l| *l != BASE) {
        let m = file(&format!("{l}/messages.toml")).unwrap_or_default();
        let have: BTreeSet<&str> = m.get("words").and_then(|v| v.as_table()).into_iter().flatten().filter(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty())).map(|(k, _)| k.as_str()).collect();
        assert_eq!(have, WORDS.iter().copied().collect(), "{l}/messages.toml [words]");
        let and = m["words"]["{a} and {b}"].as_str().unwrap();
        assert_eq!(placeholders(and), ["a", "b"], "{l}: {and}");
    }
}

/// What the engine composes from rule texts (engine.rs) comes out with no English left, placeholders filled.
#[test]
fn engine_summaries_come_out_fully_translated() {
    let ev = serde_json::json!({"browser": "Google Chrome", "site": "meet.google.com"});
    for l in locales().into_iter().filter(|l| *l != BASE) {
        for (path, text) in files::RULE_FILES {
            let rules = crate::engine::Rules::parse(text).unwrap();
            for r in rules.rules.iter().map(|r| r.filled(&ev)).filter(|r| !r.fixes.is_empty() && !r.fixed.is_empty()) {
                let diagnosis = format!("{} Autoheal can fix this for you.", r.problem);
                let reboot = format!("{} Please restart the computer to finish the repair.", r.fixed);
                let failed = format!("I unmuted the sound. {} Autoheal could not fix this automatically.", r.problem);
                for en in [diagnosis, reboot, failed] {
                    let out = tr(&en, l);
                    for tail in ["Autoheal can fix", "Please restart", "could not fix this automatically", "I unmuted", &r.problem, &r.fixed] {
                        assert!(!out.contains(tail), "{l} {path} {}: {out:?} still has {tail:?}", r.id);
                    }
                    assert!(!out.contains('{') || en.contains('{'), "{l}: unfilled placeholder in {out:?}");
                }
            }
        }
    }
}

/// `problem` is what is wrong now: a diagnosis shows it before anything changed, a fix that didn't help shows it after.
/// So it is present tense in every language ("The main disk is almost full"); past tense is for `fixed` and `resolved`.
#[test]
fn rule_problems_are_present_tense() {
    // Their problem names a past event behind the present state ("after its driver was updated recently").
    const EVENTS: &[&str] = &["battery.worn", "driver.recent_broken", "keyboard.accessibility_recent", "driver.extension_waiting", "driver.dkms_failed", "audio.no_sound_card"];
    let past: &[(&str, &[&str])] = &[
        ("en", &["was", "were", "had", "wasn", "weren", "couldn", "didn"]),
        ("it", &["era", "erano", "aveva", "avevano", "poteva", "potevano"]),
        ("de", &["war", "waren", "hatte", "hatten", "konnte", "konnten", "wurde", "wurden"]),
        ("ru", &["был", "была", "было", "были", "мог", "могла", "могли"]),
    ];
    for (path, en) in files::RULE_FILES {
        for r in crate::engine::Rules::parse(en).unwrap().rules.iter().filter(|r| !EVENTS.contains(&r.id.as_str())) {
            for (l, words) in past {
                let text = if *l == BASE { r.problem.clone() } else { file(&format!("{l}/rules/{path}")).unwrap()["rule"][&r.id]["problem"].as_str().unwrap_or("").to_string() };
                let hit = text.split(|c: char| !c.is_alphanumeric()).find(|w| words.contains(&w.to_lowercase().as_str()));
                assert!(hit.is_none(), "{l} {path} {}: {text:?} says {hit:?}, not present tense", r.id);
            }
        }
    }
}

#[test]
fn every_locale_file_parses() {
    for (p, text) in files::LOCALE_FILES {
        if let Err(e) = text.parse::<toml::Table>() {
            panic!("locales/{p}: {e}");
        }
    }
}

const RULE_FIELDS: &[&str] = &["title", "problem", "fixed", "resolved", "wait", "ask"];

/// Every English rule text has a translation in every locale, with the same placeholders and as many steps.
#[test]
fn ui_tokens_strip_to_plain_text() {
    let s = "Click the {ui:control_center} Control Center icon, click {ui:bluetooth} Bluetooth and click its name.";
    assert_eq!(plain(s), "Click the Control Center icon, click Bluetooth and click its name.");
    assert_eq!(ui_tokens(s), ["bluetooth", "control_center"]);
    assert_eq!(plain("{ui:wifi} Wi-Fi"), "Wi-Fi");
    assert_eq!(plain("Keep {0}, {name} and {ui:Bad} as they are {ui:"), "Keep {0}, {name} and {ui:Bad} as they are {ui:");
    // Literal text to translation and filling: whole-text matching still works around a placeholder.
    let c = catalog(&[("Open {ui:settings} Settings and switch {names} on.", one("Apri {ui:settings} Impostazioni e attiva {names}."))], "it");
    assert_eq!(c.text("Open {ui:settings} Settings and switch Zoom on."), "Apri {ui:settings} Impostazioni e attiva Zoom.");
    assert_eq!(placeholders("Open {ui:settings} Settings and switch {names} on."), ["names"]);
}

/// The icons the GUI draws for `{ui:NAME}`.
const UI_NAMES: &[&str] = &[
    "apple_menu", "control_center", "menu_bar", "privacy", "settings", // macOS (settings: any OS)
    "start", "quick_settings", "tray_chevron", "device_manager", // Windows
    "system_menu", // Linux GNOME
    "wifi", "bluetooth", "sound", "site_lock", // any OS
];

/// `{ui:NAME}` token names of `s`, sorted.
fn ui_tokens(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.split("{ui:").skip(1).filter_map(|r| r.split_once('}').map(|(n, _)| n.to_string())).collect();
    v.sort();
    v
}

/// Steps whose opening pronoun is justified (it points at something the same sentence names).
const PRONOUN_OK: &[&str] = &[
    "If this is a laptop, the battery may be loose or dead: have it checked by the laptop maker's service or a repair shop.",
    "If this is a desktop computer, unplug the mouse and plug it in again, or try another USB port (for a wireless mouse, check its batteries).",
];

/// Steps show above the problem sentence and each must read on its own: a step or tip names its object ("Switch
/// \"{name}\" off", "If the printer still doesn't print") instead of opening on a pronoun whose referent is elsewhere.
#[test]
fn steps_name_their_object() {
    const PRONOUNS: &[&str] = &["it", "its", "it's", "they", "them", "their", "this", "that", "these", "those"];
    let mut bad = vec![];
    for (path, en) in files::RULE_FILES {
        let t: toml::Table = en.parse().unwrap();
        let list = |v: Option<&toml::Value>| -> Vec<String> { v.and_then(|v| v.as_array()).into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect() };
        let mut texts = list(t.get("healthy_tips"));
        for r in t.get("rule").and_then(|v| v.as_array()).into_iter().flatten() {
            texts.extend(list(r.get("steps")));
        }
        for s in texts.iter().filter(|s| !PRONOUN_OK.contains(&s.as_str())) {
            let w: Vec<String> = s.split_whitespace().take(3).map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\''))
                .map(|w| if w == "IT" { w.to_string() } else { w.to_lowercase() }) // "your IT department" isn't "it"
                .collect();
            // "that" is a pronoun only at the start or after "If" ("If that doesn't help"), not in "Check that the ...".
            if (0..w.len()).any(|i| PRONOUNS.contains(&w[i].as_str()) && (w[i] != "that" || i == 0 || w[i - 1] == "if")) {
                bad.push(format!("rules/{path}: {s}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} steps open on a bare pronoun; name the thing (or add to PRONOUN_OK):\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn rule_texts_are_translated_everywhere() {
    let mut missing = vec![];
    for l in locales().into_iter().filter(|l| *l != BASE) {
        for (path, en) in files::RULE_FILES {
            let en: toml::Table = en.parse().unwrap();
            let Some(tr) = file(&format!("{l}/rules/{path}")) else {
                missing.push(format!("{l}/rules/{path}: no file"));
                continue;
            };
            let str_of = |t: &toml::Table, k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let check = |missing: &mut Vec<String>, at: String, a: &str, b: &str| {
                if !a.is_empty() && b.trim().is_empty() {
                    missing.push(format!("{at}: missing"));
                } else if placeholders(a) != placeholders(b) {
                    missing.push(format!("{at}: placeholders {:?} != {:?}", placeholders(a), placeholders(b)));
                } else if ui_tokens(a) != ui_tokens(b) {
                    missing.push(format!("{at}: ui tokens {:?} != {:?}", ui_tokens(a), ui_tokens(b)));
                }
                for n in ui_tokens(a).iter().chain(&ui_tokens(b)).filter(|n| !UI_NAMES.contains(&n.as_str())) {
                    missing.push(format!("{at}: unknown ui token {n}"));
                }
            };
            check(&mut missing, format!("{l}/rules/{path} healthy"), &str_of(&en, "healthy"), &str_of(&tr, "healthy"));
            let list = |t: &toml::Table, k: &str| -> Vec<String> { t.get(k).and_then(|v| v.as_array()).into_iter().flatten().map(|v| v.as_str().unwrap_or("").to_string()).collect() };
            let (a, b) = (list(&en, "healthy_tips"), list(&tr, "healthy_tips"));
            if a.is_empty() {
                missing.push(format!("rules/{path}: no healthy_tips"));
            }
            if a.len() != b.len() {
                missing.push(format!("{l}/rules/{path} healthy_tips: {} tips, {} translated", a.len(), b.len()));
            }
            for (i, (x, y)) in a.iter().zip(&b).enumerate() {
                check(&mut missing, format!("{l}/rules/{path} healthy_tips[{i}]"), x, y);
            }
            for k in tr.keys().filter(|k| !["healthy", "healthy_tips", "rule"].contains(&k.as_str())) {
                missing.push(format!("{l}/rules/{path}: unknown field {k}"));
            }
            let empty = toml::Table::new();
            let tr_rules = tr.get("rule").and_then(|v| v.as_table()).unwrap_or(&empty);
            let mut ids = BTreeSet::new();
            for r in en["rule"].as_array().unwrap().iter().map(|r| r.as_table().unwrap()) {
                let id = r["id"].as_str().unwrap();
                ids.insert(id);
                let t = tr_rules.get(id).and_then(|v| v.as_table()).unwrap_or(&empty);
                for k in RULE_FIELDS {
                    check(&mut missing, format!("{l}/rules/{path} {id}.{k}"), &str_of(r, k), &str_of(t, k));
                }
                let steps = |t: &toml::Table| -> Vec<String> { t.get("steps").and_then(|v| v.as_array()).into_iter().flatten().map(|v| v.as_str().unwrap_or("").to_string()).collect() };
                let (a, b) = (steps(r), steps(t));
                if a.len() != b.len() {
                    missing.push(format!("{l}/rules/{path} {id}.steps: {} steps, {} translated", a.len(), b.len()));
                } else {
                    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
                        check(&mut missing, format!("{l}/rules/{path} {id}.steps[{i}]"), x, y);
                    }
                }
                for k in t.keys().filter(|k| !RULE_FIELDS.contains(&k.as_str()) && *k != "steps") {
                    missing.push(format!("{l}/rules/{path} {id}: unknown field {k}"));
                }
            }
            for id in tr_rules.keys().filter(|id| !ids.contains(id.as_str())) {
                missing.push(format!("{l}/rules/{path}: rule {id} is not in rules/{path}"));
            }
        }
    }
    assert!(missing.is_empty(), "{} rule texts:\n{}", missing.len(), missing.join("\n"));
}

// ---- Texts built in code ------------------------------------------------------------------------------------------

/// Files with no user-facing text: model prompts and filters (the AI reads English), lab and CLI-only tools, tests.
const SKIP_FILES: &[&str] = &["judge.rs", "psfilter.rs", "shfilter.rs", "sim.rs", "provider.rs", "agent_cmd.rs", "main.rs", "category_rules.rs", "pipe.rs", "unix.rs", "tests.rs"];

/// Strings in other files that look like sentences but are never shown to a user, by prefix: what the AI models
/// read (prompts, tool specs, tool replies, the user's words as passed on to them) and internal markers.
const INTERNAL: &[&str] = &[
    // ui.rs: the takeover guard's note to the model after an unasked destructive press (issue #58)
    "Autoheal pressed \"",
    // space.rs: tool specs and replies to the fix model (issue #48)
    "Not asked: Autoheal never deletes",
    "Offer to move files the user asked",
    "The disk is nearly full, but Autoheal found",
    "The disk is not nearly full: removing",
    // agent.rs: the reply to the model's watch_connection when the user asked to act (issue #45)
    "The user asked Autoheal to do something now",
    // agent.rs: prompts, tool specs and replies to the models
    "COVERS",
    "The user's problem is about",
    "You are the",
    "Every check listed passed",
    "PowerShell is disabled",
    "The shell",
    "{ps} {shell}",
    "Run Autoheal's deterministic",
    "End: the rules",
    "Plain words for the user",
    "Hand over to the repair agent",
    "Run a PowerShell script",
    "Run a bash script",
    "What this checks or fixes",
    "Required for scripts",
    "Only when resubmitting",
    "Only before irreversible",
    "End the repair with",
    "Autoheal already ran its",
    "The user says it's still not working.",
    "The user pressed the",
    "The user wrote:",
    // ui.rs (issue #40): what the fix model reads about another app's popups before a takeover
    "{app} showed this message before Autoheal started",
    "{why} Autoheal never answers that",
    // photos.rs and agent.rs (issue #46): what the models read about the user's photos
    "(The user sent",
    "The user sent photos",
    "Call one of the tools",
    "The checks fixed {what}",
    "Call run_rules first",
    "Continue with a tool call",
    "The user must never see",
    "The user already said yes",
    "The {cat} checks already ran",
    "Empty script.",
    "Do not retry",
    "Scripts that change the system",
    "This script was already refused",
    "Answer the judge's question",
    "The safety judge refused",
    "If deleting this data is truly",
    "Stop investigating",
    "The battery's driver was restarted, the one",
    "No browser blocks the microphone or camera for any website. Unless",
    "The browser's block for that website was handled",
    "The speed was measured and the WiFi checked",
    "You replied without calling",
    "Not run: it is time",
    "Not run: the user asked",
    "Not run: this tool does not do",
    "PREFERENCE is valid",
    "AUDIO is valid",
    "Autoheal can't find this network's router, so it opens no router page: give the user steps.",
    "{host} is not this network's router: it is at {g} (page router:{g}).",
    "FAULT is valid",
    "ASKS_APPS is valid",
    "CANT_DO is valid",
    "GO_AHEAD is valid",
    "SMALL_TALK is valid",
    "ACTION is valid",
    "DELETED is valid",
    "CLEANUP is valid",
    "NAMED is valid",
    "WHICH is valid",
    "PLACES is valid",
    "DEFAULT_WISH is valid",
    "OS_LIMIT is valid",
    "FOREIGN is valid",
    "GLUED is valid",
    "Your text has a garbled word",
    "Autoheal can do this itself with",
    "Several devices are set up",
    "Change how the signed-in user's default printer",
    "Printer name exactly as",
    "Time to answer.",
    "{why} (no usable",
    "The user still has the problem: add",
    // convo.rs and service.rs: the conversation as the models read it, the user's words passed on
    "Yes, go ahead.",
    "No, leave it.",
    "(The user answered",
    "(The user pressed the",
    "Autoheal answered",
    "Autoheal ran its",
    "It told the user",
    "Steps it gave",
    "{n}. The user wrote",
    // file names and settings keys
    "\"permissions.",
    "Autoheal.untrusted",
    "{locale}/",
    "{0}.autoheal-tmp",
    // macOS file paths
    "Library/",
    "Contents/",
    "TCC.db",
    "It's still not working.",
    "(It's still not working",
    "Autoheal's automatic repair did not solve the problem.",
    // agent lib.rs: tool specs
    "Probe {",
    "Fix {",
    "Read-only",
    "Empty = all",
    "Apply one tested",
    "Disable hosts-file lines",
    "Switch Bluetooth on when it is switched off in software",
    "Turn on automatic time (NTP)",
    "Disable one Windows Firewall rule",
    "Go back to the previous version of one device",
    "Device instance id",
    "Remove one browser's block",
    "Browser name as",
    "Website, e.g.",
    "Remove Microsoft Edge proxy policies",
    "When the internet fails through the default route",
    "Turn on the Windows microphone privacy switches",
    "For DNS-over-HTTPS servers",
    "Start the Windows Time service, resync",
    "Switch the camera on: turn on",
    "Turn the built-in screen back to its normal orientation when",
    "Switch off Sticky Keys, Filter Keys",
    "Restart the battery's driver (remove",
    "Restart the Mac's camera services (launchd",
    "Run a read-only command or bash script",
    "Switch the computer's Bluetooth on (",
    "For \"I want to print to the other printer\": ask",
    "Start installing the updates this computer",
    "Open (start) an installed app the user asks",
    "The app as the user named it, e.g.",
    "NOT_APP is valid",
    "OPEN is valid",
    "VERB is valid",
    "The user didn't say whether it is the camera or the microphone",
    "Not run: the user did not ask to open an app.",
    "Not run: the user said they use",
    "Unable to find application",
    // agent updates.rs, agent.rs: the update checks' regexes, the claims guard's reply to the model
    "PAUSE_NAME is valid",
    "UP_TO_DATE is valid",
    "Never say the computer is up to date",
    // claims.rs, agent.rs: the change claims guard and its reply to the model (issue #59)
    "CHANGE is valid",
    "NOT_DONE is valid",
    "Nothing was changed in this run or this conversation",
    // agent caps.rs, claims.rs, repair.rs: the registry and the repairs as the models read them (tool specs, refusals
    // the model gets back, the finish fields), regex checks, and a technical timeout line
    "CAPS intents are valid",
    "CLAIM is valid",
    "CREDENTIALS is valid",
    "SECRET is valid",
    "HARDWARE is valid",
    "OS_LIMITS are valid",
    "PHYSICAL is valid",
    "Called without the user's yes",
    "Check and repair Windows' own",
    "Finish interrupted installs",
    "For the report only",
    "Offer the user one thing",
    "Old name of steps_reason",
    "One short line the user reads",
    "Reinstall one installed app",
    "Repair one installed app",
    "Required with steps_for_user",
    "Restart one stuck or failed",
    "Service name, e.g.",
    "The explanation for the saved report only",
    "The package name exactly as",
    "The tool's arguments, when",
    "{key} is a repair, not an offer",
    "{key} is not a tool Autoheal can offer",
    "{key} is for {0} problems",
    "Autoheal never restarts that service",
    "There is no service",
    "{name} is not installed",
    "{id} is not installed",
    "\"{name}\" is not a valid",
    "\"{id}\" is not a valid",
    "Nothing is broken in how programs",
    "Homebrew is not installed",
    "On a Mac only apps",
    "Not on this computer: NetworkManager",
    "{0} took longer than",
    "Close open apps of the signed-in user",
    "Every app the user named",
    "One app (older form",
    "Call close_app again",
    "The app as the user calls it",
    "Several open apps match",
    "{want} is part of the system",
    "No open app called",
    "Autoheal does not close itself",
    "Autoheal could not see the open apps",
    // ui.rs and service.rs: the ui tool's spec and its replies to the model
    "Operate {0}",
    "{name} has no pages to open by name",
    "System Settings pane id",
    "Start with op open",
    "The step limit of",
    "The time for operating Settings",
    "The user said no to Autoheal operating",
    "Change the setting Autoheal offered",
    "Autoheal's window",
    "A browser is looked into only after",
    "A website opens in a browser",
    "The user did not name",
    "The user did not ask about",
    "The cost limit for looking",
    "{r} was switched already in this task",
    "This exact call already ran twice in a row",
    // agent.rs final_answer: a needs_reboot without grounds, sent back to the model
    "Nothing was changed in this run and no check asks for a restart",
    "The user writes in",
    "Don't hand the user steps for a setting you can reach",
    "The typed checks found no block and the user says it still doesn't work",
    "Not in this look: change the block on the page you read",
    "POINTER_SPEED is valid",
    "QUEUE is valid",
    // agent media.rs: app_media_access's spec, regex checks and replies only the model reads
    "BUNDLE_ID is valid",
    "CAMERA is valid",
    "MIC is valid",
    "NO is valid",
    "Let one app the user names",
    "Linux has no per-app microphone",
    "{want} is no Flatpak app",
    "Permission is not the cause",
    // agent.rs: the web app reply's pattern, the intake's escalation reason, the German address rule (model only)
    "PLAIN_NO is valid",
    "ONLY_YOU is valid",
    "Never say only the user can do it",
    "The user names a call app and its microphone or camera",
    "Address the user formally with Sie",
    // agent.rs: the intake's language field, the cue-word patterns
    "The language of the user's own words",
    "CUES are valid",
    // agent.rs bluetooth_rule's pattern; ui.rs BT_STEP is rules/macos/bluetooth.toml's step, translated with the rules
    "OFF is valid",
    "Click the {ui} Control Center icon in the menu bar (two small switches)",
    // ui.rs HOTSPOT_JOIN is rules/macos/internet.toml's wlan.not_connected step, translated with the rules
    "Click the {ui} Wi-Fi icon at the top right of the screen and choose your network",
    // agent.rs: the ui yes-run's context for the model (ui::named_setting)
    "The setting the user means is",
];

/// Exact strings that are never shown: engine.rs's prefix test, values read from the system (sysfs battery status,
/// xinput, kernel log, a unit name), a test message, the name of the folder recovered files are copied to (one name
/// on disk, kept as is in every language so the sentence names the folder the user sees).
const INTERNAL_EXACT: &[&str] = &[
    // routerlog.rs: the routers' own menu labels, matched on their pages, never shown.
    "Registro eventi", "Log di sistema", "Registro di sistema",
    // The fix model's nudges about another app's Settings page (agent.rs): read by the model only.
    "An option that is not in its menus is usually on the app's own Settings page (its Settings or gear button): look there before giving up.",
    "Before giving up, look on the app's own Settings page: press its Settings button with ui act, read it, and change the option there if it is there.",
    "You chose", "Not charging", "This device is disabled", "Unknown symbol", "NetworkManager.service", "{id} needs a wait line", "Recovered by Autoheal", "DISM.exe", "UsoClient.exe", "InfoPlist.loctable", "{l}.lproj/InfoPlist.strings",
    // ui::Session::popups_first (issue #40): why a takeover stops, for the fix model; a choice's button in [words]
    "{app} shows a message{quoted}, and it could not be closed.", "{app} is waiting for a password or sign in.", "{app} shows a message{quoted}.",
    // repair::save_choice's button: translated in [options] (options_are_buttons_only)
    "Don't save",
    // ui::named_setting: System Settings' own label, for the model (the Mac shows it in its own language)
    "Allow wallpaper tinting in windows", "Updates in the sidebar, then Update All", "Library, then Get updates",
    "Low Data Mode, in the Details of the network the Mac is connected to: switch it on",
    // ui::theme_setting: Windows 11 Settings' own labels, for the model
    "Choose your mode: {mode}",
    "Choose your default app mode: {mode}. Only the apps: when that list is not shown, first set Choose your mode to Custom, and leave Choose your default Windows mode as it is",
    "Choose your default Windows mode: {mode}. Only Windows itself: when that list is not shown, first set Choose your mode to Custom, and leave Choose your default app mode as it is"];

/// Markers of code (PowerShell, SQL, Rust paths, environment lines, file paths) rather than words for a person.
const CODE: &[&str] = &["$", "| ", " -EA", "SELECT ", "INSERT ", "DELETE FROM", "{{", "::", "\\", "Get-", "Set-", "New-", "Remove-", "Enable-", "Disable-", "Stop-", "Start-Service", "Restart-", "Add-", "Invoke-", "=", "/.", "/max_", "}/"];

/// String literals of a Rust source (escapes decoded; raw strings, comments and char literals skipped).
fn literals(src: &str) -> Vec<String> {
    let b = src.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = src[i..].find('\n').map_or(b.len(), |j| i + j),
            b'/' if b.get(i + 1) == Some(&b'*') => i = src[i..].find("*/").map_or(b.len(), |j| i + j + 2),
            b'r' if (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) && matches!(b.get(i + 1), Some(b'"' | b'#')) => {
                let hashes = src[i + 1..].bytes().take_while(|c| *c == b'#').count();
                if b.get(i + 1 + hashes) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let end = format!("\"{}", "#".repeat(hashes));
                let start = i + 2 + hashes;
                i = src[start..].find(&end).map_or(b.len(), |j| start + j + end.len());
            }
            b'\'' => {
                // A char literal ('"', '\'', 'x'); lifetimes ('a) just move on.
                let mut cs = src[i + 1..].chars();
                i += match (cs.next(), cs.next()) {
                    (Some('\\'), _) => 3 + src[i + 3..].find('\'').unwrap_or(0) + 1,
                    (Some(c), Some('\'')) => c.len_utf8() + 2,
                    _ => 1,
                };
            }
            b'"' => {
                let cs: Vec<char> = src[i + 1..].chars().collect();
                let (mut s, mut k, mut used) = (String::new(), 0, 1);
                while k < cs.len() && cs[k] != '"' {
                    used += cs[k].len_utf8();
                    if cs[k] != '\\' {
                        s.push(cs[k]);
                        k += 1;
                        continue;
                    }
                    let e = cs.get(k + 1).copied().unwrap_or(' ');
                    used += e.len_utf8();
                    k += 2;
                    match e {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        '0' => s.push('\0'),
                        // Line continuation: the newline and the next line's indentation are dropped.
                        '\n' => {
                            while k < cs.len() && cs[k].is_whitespace() {
                                used += cs[k].len_utf8();
                                k += 1;
                            }
                        }
                        c => s.push(c),
                    }
                }
                out.push(s);
                i += used + 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// A literal as a catalog key: `{}` / `{:.1}` numbered from 0, `{name:?}` -> `{name}`, `{{` -> `{`; trimmed.
fn key(s: &str) -> String {
    let (mut out, mut auto, mut rest) = (String::new(), 0, s);
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let r = &rest[i..];
        if r.starts_with("{{") || r.starts_with("}}") {
            out.push_str(&r[..1]);
            rest = &r[2..];
        } else if let (true, Some(j)) = (r.starts_with('{'), r.find('}')) {
            let name = r[1..j].split(':').next().unwrap_or("");
            if name.is_empty() {
                out.push_str(&format!("{{{auto}}}"));
                auto += 1;
            } else {
                out.push_str(&format!("{{{name}}}"));
            }
            rest = &r[j + 1..];
        } else {
            out.push_str(&r[..1]);
            rest = &r[1..];
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// Looks like words for a person: a capital (or a placeholder, quote, bracket, a list's bullet) first, no code, two or more words
/// outside placeholders, and not only names ("Google Chrome").
fn user_facing(s: &str) -> bool {
    let bare: String = parts(s).into_iter().filter_map(|p| if let Part::Lit(l) = p { Some(l) } else { None }).collect();
    let words: Vec<&str> = bare.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| w.len() >= 2).collect();
    s.starts_with(|c: char| c.is_ascii_uppercase() || "({\"'•".contains(c))
        && !s.contains('\n')
        && !CODE.iter().any(|c| s.contains(c))
        && words.len() >= 2
        && words.iter().any(|w| w.starts_with(|c: char| c.is_ascii_lowercase()))
        && !INTERNAL.iter().any(|p| s.starts_with(p))
        && !INTERNAL_EXACT.contains(&s)
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") && !SKIP_FILES.contains(&p.file_name().unwrap().to_str().unwrap()) {
            out.push(p);
        }
    }
}

/// The user-facing English texts built in code (crates/{core,agent,cli}/src, test modules left out), as catalog keys.
fn code_texts() -> BTreeSet<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = vec![];
    for c in ["core", "agent", "cli"] {
        rs_files(&root.join(c).join("src"), &mut files);
    }
    let mut out = BTreeSet::new();
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        // Multi-line literals are prompts and transcripts for the models.
        out.extend(literals(code).iter().filter(|s| !s.contains('\n')).map(|s| key(s)).filter(|s| user_facing(s)));
    }
    out
}

#[test]
fn literal_keys() {
    assert_eq!(literals(r#"let a = '"'; f("One {} two {x:?}", '\'', r"raw {}", "a \"q\"\n" /* "c" */); // "d""#), ["One {} two {x:?}", "a \"q\"\n"]);
    assert_eq!(literals("f(\"one \\\n      two\")"), ["one two"]);
    assert_eq!(key("Sound goes to \"{}\", not {:.1} or {name:?}. "), "Sound goes to \"{0}\", not {1} or {name}.");
    assert!(user_facing("The sound is muted.") && user_facing("{b} blocks the microphone for {s}."));
    assert!(!user_facing("Google Chrome") && !user_facing("Get-Service {0}") && !user_facing("{0}: {e}") && !user_facing("audio.no_mic"));
}

/// Every text built in code has a translation in every locale, with the same placeholders (and every plural form the
/// language's counts need); no stale entries. AUTOHEAL_I18N_DUMP=<file> writes the missing keys there.
#[test]
fn code_texts_are_translated_everywhere() {
    let want = code_texts();
    let mut problems = vec![];
    let mut dump = String::new();
    for l in locales().into_iter().filter(|l| *l != BASE) {
        let m = file(&format!("{l}/messages.toml")).unwrap_or_default();
        if m.get("language").and_then(|v| v.as_str()).is_none() {
            problems.push(format!("{l}/messages.toml: no `language`"));
        }
        let empty = toml::Table::new();
        let have = m.get("messages").and_then(|v| v.as_table()).unwrap_or(&empty);
        let pr = PluralRules::create(l.parse::<unic_langid::LanguageIdentifier>().unwrap(), PluralRuleType::CARDINAL).unwrap();
        let cats: BTreeSet<&str> = (0..200u32).map(|n| category_name(pr.select(n).unwrap())).chain(["other"]).collect();
        for en in &want {
            match have.get(en) {
                None => {
                    problems.push(format!("{l}: missing {en:?}"));
                    dump += &format!("{l}\t{}\n", toml::Value::String(en.clone()));
                }
                Some(toml::Value::String(t)) if placeholders(t) != placeholders(en) || t.trim().is_empty() => problems.push(format!("{l}: {en:?} -> {t:?}: placeholders differ")),
                Some(toml::Value::Table(f)) => {
                    for c in &cats {
                        if !f.get(*c).and_then(|v| v.as_str()).is_some_and(|t| placeholders(t) == placeholders(en)) {
                            problems.push(format!("{l}: {en:?} needs the plural form `{c}` with the same placeholders"));
                        }
                    }
                }
                _ => {}
            }
        }
        for k in have.keys().filter(|k| !want.contains(*k)) {
            problems.push(format!("{l}: {k:?} is not in the code any more"));
        }
    }
    if let Some(p) = std::env::var_os("AUTOHEAL_I18N_DUMP") {
        std::fs::write(p, dump).unwrap();
    }
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

/// A dash used as a sentence separator: an em dash anywhere, or an en dash with a space beside it. Ranges ("1–6") pass.
fn separator_dash(s: &str) -> bool {
    s.contains('—') || s.contains(" –") || s.contains("– ")
}

/// No user-facing text uses dashes as separators: rules, locales, texts built in code, and the app's own strings.
#[test]
fn user_texts_use_no_dashes_as_separators() {
    assert!(separator_dash("a — b") && separator_dash("a – b") && separator_dash("a—b") && !separator_dash("1–6 GB"));
    let mut bad: Vec<String> = vec![];
    for (dir, files) in [("rules", files::RULE_FILES), ("locales", files::LOCALE_FILES)] {
        for (p, text) in files {
            bad.extend(text.lines().filter(|l| separator_dash(l)).map(|l| format!("{dir}/{p}: {l}")));
        }
    }
    bad.extend(code_texts().into_iter().filter(|s| separator_dash(s)).map(|s| format!("code: {s}")));
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/lib");
    for f in ["i18n/en.ts", "i18n/it.ts", "i18n/de.ts", "i18n/ru.ts", "demo-content.ts"] {
        let text = std::fs::read_to_string(app.join(f)).unwrap();
        bad.extend(text.lines().filter(|l| separator_dash(l)).map(|l| format!("app/src/lib/{f}: {l}")));
    }
    assert!(bad.is_empty(), "use a period, comma or colon instead of a dash:\n{}", bad.join("\n"));
}

/// The Wi-Fi speed check's texts: the router's 5 GHz name stays as it is inside the translated advice, and the
/// measured numbers inside the translated summary.
#[test]
fn wifi_speed_texts_keep_their_values() {
    let rules = crate::engine::Rules::parse(include_str!("../../../../rules/internet.toml")).unwrap();
    let r = rules.find("wlan.use_5ghz").unwrap().filled(&serde_json::json!({"name": "Casa-5G"}));
    let mut v = serde_json::json!({"tips": [r.problem, r.steps[0]], "findings": [{"summary": "Download 85 Mbps, latency 18 ms."}]});
    localize(&mut v, "de");
    assert!(v["tips"][0].as_str().unwrap().starts_with("Dieser Computer nutzt"), "{v}");
    assert!(v["tips"][1].as_str().unwrap().contains("„Casa-5G“"), "{v}");
    assert_eq!(v["findings"][0]["summary"], "Download 85 Mbit/s, Latenz 18 ms.");
}
