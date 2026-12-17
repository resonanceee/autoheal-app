//! Ask Autoheal on the phone: the hosted proxy (`Hosted`: the signed-in account, else the device pass) with the phone's
//! state as context. The model only answers in words (a short line and steps); it never drives the phone (Play's
//! AccessibilityService policy forbids AI-driven actions; "do it for me" stays the rules' recipes).

use crate::{Env, Phone, report};
use autoheal_agent::provider::{CODE_DISABLED, Hosted, INVITE_REQUIRED, LIMIT_REACHED, Provider, SIGN_IN_REQUIRED, UPDATE_REQUIRED};
use autoheal_core::{Report, Status};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Conversations of this app session: id -> messages so far (user and assistant turns).
static CONVOS: Mutex<Option<HashMap<String, Vec<Value>>>> = Mutex::new(None);
/// The last `(why, account)` and when: the GUI asks often (start, focus), the proxy needn't hear it every time.
static STATE: Mutex<Option<(Instant, String, Value)>> = Mutex::new(None);

const UNAVAILABLE: &str = "To look further, Autoheal's assistant needs the internet, and it isn't available right now. Nothing was changed.";

/// `("ready", account)`, or why Ask Autoheal can't run: "sign_in_required" | "invite_required" | "code_disabled" |
/// "update_required" | "limit_reached" | "paused" | "unreachable". `account`: the signed-in account
/// (`Hosted::account`), Null when signed out. Registers this device for its pass the first time.
pub fn assistant_state(api_url: &str) -> (String, Value) {
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, why, acc)) = s.as_ref().filter(|(at, ..)| at.elapsed() < Duration::from_secs(60)) {
        return (why.clone(), acc.clone());
    }
    let (why, acc) = match Hosted::connect(api_url) {
        Err(_) => ("unreachable".to_string(), Value::Null),
        Ok(h) => {
            let why = match (h.update_required(), h.invite_blocked(), h.limit_reached(), h.paused()) {
                (true, ..) => UPDATE_REQUIRED,
                (_, Some(code), ..) => code,
                (_, _, Some(_), _) => LIMIT_REACHED,
                (.., Some(_)) => "paused",
                _ => "ready",
            };
            (why.to_string(), h.account())
        }
    };
    // Only a definite answer is kept; "unreachable" is asked again next time.
    *s = (why != "unreachable").then(|| (Instant::now(), why.clone(), acc.clone()));
    (why, acc)
}

/// After signing in or out: ask the proxy again.
pub fn forget_state() {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// "New chat" / the app closing: every conversation of this session goes.
pub fn forget_all() {
    *CONVOS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn blocked(code: &str) -> Report {
    let (summary, step) = if code == CODE_DISABLED {
        ("This invite code no longer works.", "Sign in with another account in Ask Autoheal.")
    } else {
        ("Autoheal's assistant needs you to sign in.", "Sign in in Ask Autoheal.")
    };
    let mut r = report("freeform", Status::Failed, summary.into());
    r.root_cause = Some(format!("assistant.{code}"));
    r.steps_for_user = vec![step.into()];
    r
}

/// What the phone's model does with photos (issue #46).
const PHOTOS: &str = " If the person attached photos (router lights and cables, an error on screen), read them first and say what you see and what it means in the summary. Never repeat a password or WiFi key you see in a photo.";

pub fn ask(phone: &dyn Phone, params: &Value, env: &Env) -> Report {
    let text = params["text"].as_str().unwrap_or("").trim().to_string();
    let conv = params["conversation_id"].as_str().unwrap_or("").to_string();
    let h = match Hosted::connect(env.api_url) {
        Ok(h) => h,
        Err(e) => {
            let mut r = report("freeform", Status::Failed, UNAVAILABLE.into());
            r.details = e;
            return r;
        }
    };
    if let Some(code) = h.invite_blocked() {
        return blocked(code);
    }
    // What the phone looks like right now, for the model (never shown as is). Before the reply format, which comes last:
    // with the facts JSON last, GLM echoed it back as the reply to 5 of 8 follow-ups ("I can't find the option").
    let facts = json!({"network": phone.call("snapshot", json!({})).unwrap_or_default(), "device": phone.call("device", json!({})).unwrap_or_default()});
    let lang = autoheal_core::i18n::language(env.locale);
    // The iPad (issue #66) is named as one, with its own Settings ("iPad Storage"); the device facts say "iPad" too.
    let ipad = env.ios && crate::ios::ipad(phone);
    let (device, screen, it, settings) = match (env.ios, ipad) {
        (true, true) => ("iPad", "a tablet screen", "iPad", "the iPad's own (iPadOS: General, iPad Storage)"),
        (true, false) => ("iPhone", "a phone screen", "phone", "this phone's brand"),
        _ => ("Android phone", "a phone screen", "phone", "this phone's brand"),
    };
    let system = format!(
        "You are Autoheal, a helper for people who are not technical, on their {device}. Answer in {lang}, kindly and very briefly: {screen}. Never use dashes between clauses; use a period or a comma. In German address the person as Sie, as the app does. \
         You cannot change anything on the {it} yourself: give the steps the person can do, naming the exact Settings screens of {settings}. \
         What the {it} reports right now, for you only (never repeat it): {facts} \
         Every reply, also to a follow-up, is this JSON only: {{\"summary\": \"one short sentence\", \"steps\": [\"short step\", ...]}} (at most 4 steps of at most 12 words each; steps may be empty)."
    );
    // Photos (issue #46): only this request carries them; the conversation keeps that there were some.
    let images = match autoheal_agent::photos::from_request(params) {
        Ok(i) => i,
        Err(e) => return report("freeform", Status::Failed, e),
    };
    let mut convos = CONVOS.lock().unwrap_or_else(|e| e.into_inner());
    let turns = convos.get_or_insert_with(HashMap::new).entry(conv.clone()).or_default();
    turns.push(json!({"role": "user", "content": format!("{text}{}", autoheal_agent::photos::note(images.len()))}));
    let mut messages = vec![json!({"role": "system", "content": system + PHOTOS})];
    messages.extend(turns.iter().cloned());
    if !images.is_empty() {
        *messages.last_mut().expect("the user's message") = autoheal_agent::photos::user_message(&text, &images);
    }
    const HAIKU: &str = "anthropic/claude-haiku-5.5";
    // A photo goes to Haiku only, as on the computer (`Config::vision_model`).
    let models = [if env.locale == "en" && images.is_empty() { "z-ai/glm-5.3-flash" } else { HAIKU }, HAIKU];
    drop(convos);
    // A reply that is no answer (empty, or JSON without one: the phone's facts echoed back) is asked once more, of
    // Haiku, and is never shown as is. English asks a faster model first.
    let mut answer = None;
    for m in models {
        let body = json!({"model": m, "messages": messages, "response_format": {"type": "json_object"}, "max_tokens": 1000, "temperature": 0.2});
        let resp = h.chat(&body);
        // Asking counts a question (or meets the limit, a pause, a sign-out): the account's numbers are asked anew.
        forget_state();
        let resp = match resp {
            Ok(v) => v,
            Err(e) if [SIGN_IN_REQUIRED, INVITE_REQUIRED, CODE_DISABLED].contains(&e.as_str()) => return blocked(&e),
            Err(e) => {
                let mut r = report("freeform", Status::Failed, UNAVAILABLE.into());
                r.details = e;
                return r;
            }
        };
        let content = resp["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().to_string();
        if let Some(a) = parse_answer(&content) {
            answer = Some((resp, content, a));
            break;
        }
    }
    let Some((resp, content, (summary, mut steps))) = answer else {
        let mut r = report("freeform", Status::Failed, UNAVAILABLE.into());
        r.details = "no answer".into();
        return r;
    };
    // Cut off by the token budget: the last step is unfinished ("Restart the phone and che"), so it is left out.
    if resp["choices"][0]["finish_reason"] == "length" && steps.len() > 1 {
        steps.pop();
    }
    if let Some(t) = CONVOS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.get_mut(&conv)) {
        t.push(json!({"role": "assistant", "content": content}));
    }
    let mut r = report("freeform", if steps.is_empty() { Status::Healthy } else { Status::NeedsUser }, summary);
    r.steps_for_user = steps;
    r
}

/// The model's JSON answer; plain text when it wrote none. None: no answer (empty, or JSON without a summary).
pub fn parse_answer(content: &str) -> Option<(String, Vec<String>)> {
    let body = content.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    match serde_json::from_str::<Value>(body) {
        Ok(v) if v["summary"].as_str().is_some_and(|s| !s.trim().is_empty()) => {
            let steps = v["steps"].as_array().into_iter().flatten().filter_map(|s| s.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            Some((v["summary"].as_str().unwrap_or("").trim().to_string(), steps))
        }
        Ok(v) if !v.is_string() => None,
        _ if body.is_empty() => None,
        _ => Some((content.trim().to_string(), vec![])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_parse_with_or_without_json() {
        assert_eq!(parse_answer("```json\n{\"summary\": \"Turn it on.\", \"steps\": [\"Open Settings\", \"\"]}\n```"), Some(("Turn it on.".into(), vec!["Open Settings".to_string()])));
        assert_eq!(parse_answer("Just restart the phone."), Some(("Just restart the phone.".into(), vec![])));
        // The phone's facts echoed back (seen on the Oppo after "I can't find the option"), or nothing: no answer.
        assert_eq!(parse_answer("{\"device\": {\"brand\": \"OPPO\"}, \"network\": {\"vpn\": false}}"), None);
        assert_eq!(parse_answer("  "), None);
    }

    #[test]
    fn a_signed_out_phone_is_told_to_sign_in() {
        let r = blocked(SIGN_IN_REQUIRED);
        assert_eq!((r.status, r.root_cause.as_deref()), (Status::Failed, Some("assistant.sign_in_required")));
        let mut v = serde_json::to_value(&r).unwrap();
        autoheal_core::i18n::localize(&mut v, "de");
        assert_ne!(v["summary"], r.summary, "the sentence is in the catalog");
    }
}
