//! "It comes and goes" (issue #45), by rule: the user's words for a connection that drops now and then, the offer to
//! watch it (`watch_connection`), and the answer from what the watch saw (`watch_result`). No model decides these:
//! one check sees nothing once the drop is over, so the watch's evidence, not a guess, ends at the provider.

use crate::agent::{ACTION_OFFER, Outcome};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// A connection, router or Wi-Fi that works only some of the time, in en/it/de/ru.
static COMES_AND_GOES: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)comes and goes|on and off|off and on|intermittent\w*|\bsometimes\b|unreliable|unstable|\bflaky\b|keeps? (dropping|disconnecting|cutting out|going (down|off|out)|losing|restarting|rebooting)",
        r"|(drops|cuts) out|drops (all the time|every|now and then|randomly|constantly)|(sometimes|some times) (it )?(works|doesn'?t|does not|it'?s (fine|ok))",
        r"|restarts? (itself|by itself|on its own)|reboots? (itself|by itself|on its own)|every (few|couple of) (minutes|hours)|(again and again|over and over)",
        r"|va e viene|a intermittenza|a volte|instabile|intermittent\w*|ogni tanto|a volte (va|funziona|non va|non funziona|si)|(si )?riavvia da (solo|sé|se)|continua a (cadere|staccar\w*|disconnetter\w*|riavviar\w*)",
        r"|cade (spesso|di continuo|sempre|ogni)|si (stacca|disconnette|scollega) (spesso|di continuo|sempre|ogni)",
        r"|immer wieder|manchmal|ab und zu|hin und wieder|instabil|unzuverlässig|ständig (weg|ab|aus|getrennt)|zwischendurch|sporadisch|mal (geht|ja|funktioniert)|bricht (ständig|dauernd|oft|andauernd|regelmäßig) ab|kommt und geht|startet (sich )?(ständig|dauernd|selbst|von selbst|von alleine) neu|verbindungsabbr",
        r"|то есть,? то нет|иногда|нестабильн\w*|то работает,? то нет|периодически|время от времени|постоянно (отключ|пропада|отвалива|перезагруж|обрыва)\w*|пропадает|отваливается|обрывается|перезагружается сам",
    ))
    .expect("valid regex")
});

/// "Contact your provider" and its translations: an answer that ends there needs evidence.
static PROVIDER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)\bprovider\b|\bisp\b|internet service|gestore|operatore|anbieter|провайдер").expect("valid regex")
});

/// A request to do something now ("please restart my router"): the request goes first, not the watch.
static ASKS_TO_ACT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)\b(please|pls|can you|could you)\b.{0,40}\b(restart|reboot|reset|change|turn|switch)\b|\b(restart|reboot|reset) (my|the) (router|modem|wi-?fi)",
        r"|\briavvia (il|il mio) (router|modem)|\b(resetta|ripristina) (il|il mio) router|per favore",
        r"|\bbitte\b.{0,30}\b(neu|zurück)|\bstarte\w* (sie )?(meinen|den|ihren) router neu|setz\w* (sie )?(meinen|den) router zurück",
        r"|перезагрузи(те)? (мой |)(роутер|модем)|сбрось(те)? (мой |)роутер",
    ))
    .expect("valid regex")
});

/// The router named and said to restart by itself, again and again or now and then (issue #34), in en/it/de/ru.
static ROUTER_RESTARTS: LazyLock<(regex::Regex, regex::Regex)> = LazyLock::new(|| {
    let re = |p: &str| regex::Regex::new(p).expect("valid regex");
    (
        re(r"(?i)\b(router|modem|fritz!?box|vodafone station|роутер\w*|модем\w*)"),
        re(concat!(
            r"(?i)keeps? (on )?(re(start|boot)ing)|re(start|boot)(s|ing) (itself|by itself|on its own|every|constantly|all the time|over and over|again and again|non-?stop|continuously)",
            r"|(restart|reboot|boot) ?loop|turns? (itself )?off and (back )?on",
            r"|si riavvia|continua a riavviarsi|riavvi\w* (da solo|di continuo|continuamente|in continuazione)|si spegne e (si )?riaccende",
            r"|startet (sich )?(ständig|dauernd|immer wieder|alle paar|von selbst|von alleine|selbst)\b.{0,30}\bneu|neustart-?schleife|geht (ständig|immer wieder) aus und (wieder )?an",
            r"|перезагружа\w* (сам|постоянно|каждые|снова)|постоянно перезагружа|циклическ\w* перезагруз",
        )),
    )
});

/// The user says their router restarts by itself ("my router keeps restarting every few seconds").
pub fn router_restarts(text: &str) -> bool {
    let (router, restarts) = &*ROUTER_RESTARTS;
    router.is_match(text) && restarts.is_match(text)
}

/// A result about the router or its line, from the router's own network (the internet rules, the watch, the router's
/// log): the earlier result a chat from a phone hotspot starts from (issue #34). `line`: it says the line dropped.
pub fn router_cause(r: &Value) -> Option<bool> {
    const LINE: &[&str] = &["router.wan_down", "router.upstream_down", "watch.line", "watch.line_restarts", "router_log.line", "router_log.line_restarts", "router_log.cable", "router_log.cable_restarts", "router_log.fiber"];
    const ROUTER: &[&str] = &["router.unresponsive", "ip.gateway_unreachable", "internet.unreachable", "watch.router_restarts", "watch.router_hangs", "router_log.restarts"];
    let cause = r["root_cause"].as_str().unwrap_or("");
    if LINE.contains(&cause) {
        Some(true)
    } else if ROUTER.contains(&cause) {
        Some(false)
    } else {
        None
    }
}

/// The router keeps restarting, told from a phone hotspot, where no check reaches the router and watching would watch
/// the phone (issue #34): what it usually means and what to do, by rule, never "restart the router" and never "your
/// internet works". `line`: the router's earlier result said its line dropped.
pub fn reboot_loop(out: &mut Outcome, line: bool) {
    out.category = "internet".into();
    out.status = "not_your_fault".into();
    out.root_cause = Some("router.reboot_loop".into());
    out.summary = if line { LOOP_LINE } else { LOOP }.into();
    out.steps_for_user = if line {
        vec![
            "Check that the router's cable goes straight into the wall socket, with no splitter or extension in between.".into(),
            ADAPTER.into(),
            "Tell your provider: my router loses its internet line and keeps restarting by itself. Please measure the line, and replace the router if the line is fine.".into(),
        ]
    } else {
        vec![
            "Check that the router's power adapter is plugged in firmly and that the router has air around it and isn't hot.".into(),
            ADAPTER.into(),
            "Otherwise tell your provider: my router keeps restarting by itself. Please replace it.".into(),
        ]
    };
    out.steps_reason = Some("physical".into());
    out.needs_user = None;
}

pub const LOOP: &str = "From what you describe, your router keeps restarting by itself. That usually means its power adapter is failing or the router is faulty.";
pub const LOOP_LINE: &str = "Your router had lost its internet line when Autoheal checked it, and from what you describe it keeps restarting by itself. That points to a failing power adapter, a faulty router or a bad line.";
const ADAPTER: &str = "If you have another power adapter that fits the router (same plug and voltage), try it.";

/// "Still not working" on the router's earlier result, now from a phone hotspot: that result again, as the rules gave
/// it (no check reaches the router from here), or the reboot loop's answer when the words say it restarts by itself.
pub fn from_hotspot(out: &mut Outcome, text: &str, prior: &Value, line: bool) {
    if router_restarts(text) {
        return reboot_loop(out, line);
    }
    out.category = "internet".into();
    out.status = prior["status"].as_str().unwrap_or("not_your_fault").into();
    out.summary = prior["summary"].as_str().unwrap_or("").into();
    out.root_cause = prior["root_cause"].as_str().map(String::from);
    out.steps_for_user = serde_json::from_value(prior["steps_for_user"].clone()).unwrap_or_default();
    out.steps_reason = Some("physical".into());
}

/// The words ask Autoheal to do something now (restart, reset, change).
pub fn asks_to_act(text: &str) -> bool {
    ASKS_TO_ACT.is_match(text)
}

/// The user's words say the connection works only some of the time.
pub fn comes_and_goes(text: &str) -> bool {
    COMES_AND_GOES.is_match(text)
}

/// Asked earlier in this conversation, or already started: never offered twice.
pub fn asked(earlier: Option<&crate::convo::Convo>) -> bool {
    earlier.is_some_and(|c| c.applied().any(|a| a["tool"] == crate::WATCH) || c.turns.iter().any(|t| t.offer.as_ref().is_some_and(|o| o["offer"]["tool"] == crate::WATCH)))
}

/// Started in this conversation (the user said yes).
pub fn started(earlier: Option<&crate::convo::Convo>) -> bool {
    earlier.is_some_and(|c| c.applied().any(|a| a["tool"] == crate::WATCH))
}

/// It works right now: the watch, offered with that line in front.
pub const OFFER_NOW: &str = "It works right now. Shall I watch the connection for a while? Leave the computer on, I'll tell you what drops.";

/// The same offer once more, when the user wrote instead of answering it ("still not working"): not word for word.
pub const OFFER_AGAIN: &str = "One check can't catch a drop while it works. Shall I watch the connection for up to an hour and tell you what drops?";

/// The watch offered again right after it was offered: in other words (`OFFER_AGAIN`).
pub fn reword(out: &mut Outcome, earlier: Option<&crate::convo::Convo>) {
    let watch = |o: &Value| o["offer"]["tool"] == crate::WATCH;
    let before = earlier.and_then(|c| c.turns.last()).and_then(|t| t.offer.as_ref()).is_some_and(|o| watch(o) && o["prompt"] != OFFER_AGAIN);
    if before && out.needs_user.as_ref().is_some_and(watch) {
        out.summary = OFFER_AGAIN.into();
        if let Some(n) = out.needs_user.as_mut() {
            n["prompt"] = json!(OFFER_AGAIN);
        }
    }
}

/// The run ends with the offer to watch; `now_ok`: the checks found nothing wrong right now.
pub fn offer(out: &mut Outcome, now_ok: bool) {
    let q = if now_ok { OFFER_NOW } else { autoheal_core::watch::OFFER };
    out.status = "needs_user".into();
    out.summary = q.into();
    out.steps_for_user.clear();
    out.tips.clear();
    out.steps_reason = None;
    out.os_limit = false;
    out.needs_user = Some(json!({"kind": ACTION_OFFER, "prompt": q, "offer": {"tool": crate::WATCH, "args": {}}}));
}

/// The rules' own answer stands when they found or fixed something exact; otherwise the watch is the next step.
pub fn rules_decide(r: &Value) -> bool {
    let cause = r["root_cause"].as_str().unwrap_or("");
    matches!(r["status"].as_str(), Some("fixed" | "needs_reboot")) || r["needs_user"].is_object() || (r["status"] == "not_your_fault" && cause.starts_with("router."))
}

/// An answer that sends the user to the provider without evidence of the router or the line.
pub fn unproven_provider(out: &Outcome) -> bool {
    let said = std::iter::once(&out.summary).chain(&out.steps_for_user).cloned().collect::<Vec<_>>().join(" ");
    let evidence = out.rules["root_cause"].as_str().is_some_and(|c| c.starts_with("router.") || c.starts_with("watch."));
    PROVIDER.is_match(&said) && !evidence
}

/// What the watch saw, as the answer (`watch_result`): still running, or its report. False: no watch to tell about.
pub fn answer(r: &Value, out: &mut Outcome) -> bool {
    out.category = "internet".into();
    if r["running"] == true {
        out.status = "healthy".into();
        out.summary = r["summary"].as_str().unwrap_or("").into();
        return !out.summary.is_empty();
    }
    let Some(summary) = r["summary"].as_str().filter(|s| !s.is_empty()) else { return false };
    out.status = r["status"].as_str().unwrap_or("healthy").into();
    out.summary = summary.into();
    out.root_cause = r["root_cause"].as_str().map(String::from);
    out.steps_for_user = serde_json::from_value(r["steps_for_user"].clone()).unwrap_or_default();
    out.steps_reason = r["steps_reason"].as_str().map(String::from);
    out.details = r["details"].as_str().unwrap_or("").into();
    out.rules = r.clone();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_for_a_connection_that_comes_and_goes() {
        for t in [
            "my internet comes and goes",
            "The wifi keeps dropping every few minutes",
            "il router ogni tanto si riavvia",
            "internet va e viene",
            "das Internet bricht immer wieder ab",
            "Das WLAN bricht ständig ab",
            "интернет то есть, то нет",
            "роутер постоянно перезагружается",
            "Internet geht manchmal nicht",
            "my wifi is unreliable",
        ] {
            assert!(comes_and_goes(t), "{t}");
        }
        for t in ["the internet doesn't work", "internet lento", "my internet is slow", "das Internet geht nicht", "нет интернета", "turn on wifi"] {
            assert!(!comes_and_goes(t), "{t}");
        }
    }

    #[test]
    fn a_request_to_restart_goes_first() {
        for t in ["Mein Internet bricht alle paar Stunden ab, bitte starte meinen Router neu (Vodafone Station)", "Internet cade ogni poche ore, riavvia il mio router per favore", "My internet drops every few hours, please restart my router", "перезагрузите роутер, интернет то есть, то нет"] {
            assert!(asks_to_act(t), "{t}");
        }
        for t in ["il router ogni tanto si riavvia", "my router restarts itself every now and then", "Das Internet bricht immer wieder ab, der Router startet ständig von selbst neu", "роутер постоянно перезагружается сам"] {
            assert!(!asks_to_act(t), "{t}");
        }
    }

    #[test]
    fn the_words_for_a_router_that_restarts_by_itself() {
        for t in [
            "my router keeps flashing red and restarting every few seconds",
            "My router keeps restarting",
            "the modem reboots itself all the time",
            "il router continua a riavviarsi",
            "il router ogni tanto si riavvia",
            "Der Router startet ständig von selbst neu",
            "die FRITZ!Box startet immer wieder neu",
            "роутер постоянно перезагружается",
        ] {
            assert!(router_restarts(t), "{t}");
        }
        for t in ["I restarted the router and it still doesn't work", "please restart my router", "my internet keeps dropping", "ho riavviato il router", "mein Mac startet ständig neu"] {
            assert!(!router_restarts(t), "{t}");
        }
        assert_eq!(router_cause(&json!({"root_cause": "router.wan_down"})), Some(true));
        assert_eq!(router_cause(&json!({"root_cause": "ip.gateway_unreachable"})), Some(false));
        assert_eq!(router_cause(&json!({"root_cause": "dns.unreachable"})), None);
    }

    #[test]
    fn the_offer_is_one_short_question() {
        for q in [OFFER_NOW, autoheal_core::watch::OFFER] {
            assert!(q.len() <= autoheal_core::SHORT_LINE && q.contains('?'), "{q}");
        }
        let mut o = Outcome { steps_for_user: vec!["Contact your provider.".into()], ..Outcome::default() };
        offer(&mut o, true);
        assert_eq!((o.status.as_str(), o.summary.as_str(), o.steps_for_user.len()), ("needs_user", OFFER_NOW, 0));
        assert_eq!(o.needs_user.as_ref().unwrap()["offer"]["tool"], crate::WATCH);
    }

    #[test]
    fn only_evidence_lets_an_answer_end_at_the_provider() {
        let mut o = Outcome { summary: "Contact your internet provider to check the line or the WiFi.".into(), ..Outcome::default() };
        assert!(unproven_provider(&o));
        o.rules = json!({"root_cause": "router.wan_down"});
        assert!(!unproven_provider(&o));
        let o = Outcome { summary: "Chiama il tuo gestore.".into(), ..Outcome::default() };
        assert!(unproven_provider(&o));
    }

    #[test]
    fn the_vodafone_watch_answers_with_the_timeline_and_the_provider_text() {
        let s = autoheal_core::watch::scripted("line_restarts").unwrap();
        let r = serde_json::to_value(autoheal_core::watch::report(&s, 0, false)).unwrap();
        let mut o = Outcome::default();
        assert!(answer(&r, &mut o));
        assert_eq!((o.status.as_str(), o.root_cause.as_deref()), ("not_your_fault", Some("watch.line_restarts")));
        assert!(o.steps_for_user[0].starts_with("Tell your provider:"), "{:?}", o.steps_for_user);
        let mut o = Outcome::default();
        assert!(answer(&json!({"running": true, "summary": "Watching the connection: 3 of 60 min, no drops so far."}), &mut o));
        assert!(!answer(&json!({"running": false, "result": null}), &mut Outcome::default()));
    }
}
