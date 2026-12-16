//! Ask Autoheal conversations: what a chat already said, checked and changed, so a follow-up ("I already pressed
//! block") continues it instead of starting over. The service keeps these in memory only (never on disk), bounded in
//! turns, size and count, forgotten after `IDLE`; an answer to a question (a WiFi password) is never kept.

use crate::agent::subjects;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Turns kept per conversation (oldest dropped first).
pub const MAX_TURNS: usize = 6;
/// Conversations kept at once (least recently used dropped first).
pub const MAX_CONVOS: usize = 32;
/// A conversation nobody added to for this long is forgotten.
pub const IDLE: Duration = Duration::from_secs(30 * 60);
/// The rendered transcript the models get; oldest turns are left out until it fits.
pub const RENDER_MAX: usize = 8000;
const TEXT_MAX: usize = 400;
const SUMMARY_MAX: usize = 600;
const LINE_MAX: usize = 200;
const LIST_MAX: usize = 12;

/// One check of a run, as the run reported it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub id: String,
    pub ok: bool,
    /// It failed before the run and passes now (the run fixed it).
    #[serde(default)]
    pub was_failing: bool,
    pub summary: String,
}

/// One exchange: what the user said and what Autoheal did and answered.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Turn {
    pub user: String,
    pub run_id: String,
    pub category: String,
    pub status: String,
    pub summary: String,
    pub steps: Vec<String>,
    pub checks: Vec<Check>,
    /// What the run changed: "summary (status)".
    pub changed: Vec<String>,
    /// The yes/no offer this answer asked, while it waits (`needs_user` with what a yes does, as the service keeps
    /// it): a question about it ("Which?") is answered from it (`agent::about_offer`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<Value>,
    /// Offers the user said yes to and that ran (`{tool, args}`, the result's `applied`): never offered again.
    #[serde(default)]
    pub applied: Vec<Value>,
    /// The language the answer was in (the result's `language`: en, it... or `other`; empty: not said). A reply with no
    /// language of its own ("ok", "yes", a number) keeps it (`agent::turn_language`, issue #29).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
}

fn cut(s: &str, max: usize) -> String {
    let s = redact(s.trim());
    if s.chars().count() <= max { s } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

impl Turn {
    /// `user`: the words to keep for the user's side (see `user_words`); `result`: the run's result JSON.
    pub fn new(user: &str, result: &Value) -> Turn {
        let list = |k: &str| result[k].as_array().cloned().unwrap_or_default();
        Turn {
            user: cut(user, TEXT_MAX),
            run_id: cut(str_of(result, "run_id"), 64),
            category: cut(str_of(result, "category"), 32),
            status: cut(str_of(result, "status"), 32),
            summary: cut(str_of(result, "summary"), SUMMARY_MAX),
            // A healthy result's tips are its steps too (the model's own, when it answered).
            steps: [list("steps_for_user"), list("tips")].concat().iter().filter_map(Value::as_str).take(LIST_MAX).map(|s| cut(&autoheal_core::i18n::plain(s), LINE_MAX)).collect(),
            // Problems first: they matter most when the list is cut.
            checks: {
                let mut c: Vec<Check> = list("findings")
                    .iter()
                    .map(|f| Check { id: cut(str_of(f, "id"), 64), ok: f["ok"] != false, was_failing: f["before_ok"] == false, summary: cut(str_of(f, "summary"), LINE_MAX) })
                    .collect();
                c.sort_by_key(|c| (c.ok, !c.was_failing));
                c.truncate(LIST_MAX);
                c
            },
            changed: list("actions").iter().take(LIST_MAX).map(|a| cut(&format!("{} ({})", str_of(a, "summary"), str_of(a, "status")), LINE_MAX)).collect(),
            // A result that carries its offer whole; the service adds the one it kept for the yes.
            offer: offer_of(&result["needs_user"]),
            applied: list("applied").into_iter().filter(|a| a["tool"].is_string() && a["args"].is_object()).take(LIST_MAX).collect(),
            language: cut(str_of(result, "language"), 8),
        }
    }
}

/// A `needs_user` that is a yes/no offer with what the yes does (`Turn::offer`).
pub fn offer_of(n: &Value) -> Option<Value> {
    Some(n).filter(|n| n["kind"].as_str().is_some_and(|k| k.starts_with("confirm_")) && n["offer"].is_object()).cloned()
}

/// `applied` (`{tool, args}`, a result's `applied`) is what `offer` does, whoever agreed to it.
pub fn same_offer(applied: &Value, offer: &Value) -> bool {
    let bare = |a: &Value| {
        let mut a = a.clone();
        a.as_object_mut().map(|o| o.remove("agreed"));
        a
    };
    applied["tool"] == offer["tool"] && bare(&applied["args"]) == bare(&offer["args"])
}

/// The kind of Autoheal's own offer the last reply asked (`ACTION_OFFER`, `ALLOW_OFFER`) when `text`, typed instead of
/// pressing Yes, says yes to it ("do it yourself", "fallo tu", "mach du das", "сделай сам"), or of its "does it work
/// now?" (`WORKS_OFFER`) when it says it works ("now it works", "funziona"): that answer, no model.
pub fn typed_yes<'a>(c: Option<&'a Convo>, text: &str) -> Option<&'a str> {
    static YOURSELF: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)^[\s!.,]*(please |can you |could you |just |ok |okay |then |allora |dann |ну |ок |окей |тогда )*",
            r"(you do it|do it( yourself| for me| then| now)?|(set it up|switch it on|turn it on)( yourself| for me)?|go ahead|yes|yeah|sure|ok|okay|please do",
            r"|fai tu|lo fai tu|puoi farlo tu|fallo( tu| te| pure| allora)?|procedi|vai|s[iì]|va bene",
            r"|mach (du )?(das|es)( du| selbst| für mich| bitte)?|mach du|machs?( selbst| du)?|kannst du (das|es)( selbst| für mich)? (machen|einrichten|erledigen|einschalten)|ja|klar",
            r"|сделай( это)?( сам| за меня| пожалуйста)?|сам сделай|ты сделай|давай|да|хорошо|ок|окей|ладно)",
            r"(,? (go on|continue|vai avanti|avanti|continua|weiter|mach weiter|дальше|продолжай))?( please| per favore| bitte| пожалуйста)?[\s!.,]*$"
        ))
        .expect("YOURSELF")
    });
    let offer = c?.turns.last()?.offer.as_ref()?;
    let kind = offer["kind"].as_str()?;
    // "Can they hear you now?" answered in words: "now it works", "yes".
    if kind == crate::agent::WORKS_OFFER {
        return (reply(text) == Some(Reply::Works) || autoheal_core::is_yes(text.trim_end_matches(['.', '!']))).then_some(kind);
    }
    // "May Autoheal take control…?" and a ui change it asks about are answered the same way: "fallo te" typed instead
    // of Yes got the same question again (owner's beta Mac 0.8.2, 2026-12-11).
    let fixed = [crate::agent::ACTION_OFFER, crate::agent::ALLOW_OFFER, crate::ui::UI_OFFER].contains(&kind);
    YOURSELF.is_match(text).then_some(kind).filter(|_| fixed)
}

/// How the user's reply to a step or question Autoheal left them reports it went (`reply`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// It works now ("now it works", "funziona", "geht wieder", "работает").
    Works,
    /// They did the step ("done", "it is turned on", "è attivo", "ist eingeschaltet", "включено"); whether it works
    /// is still to ask.
    Done,
    /// It didn't help ("still nothing", "it didn't ask"): only this one says a fix failed.
    Fails,
}

/// The reply, by rules (en/it/de/ru); None when no cue word tells: the model reads it.
// shortcut: cue words, not a classifier; a reply with no cue goes to the model as before. Upgrade if evals show gaps.
pub fn reply(text: &str) -> Option<Reply> {
    static WORKS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\b(it )?(works?|working|worked)( now| again| fine)?\b|\b(fixed|solved|resolved|all good|perfect|great)\b|they (can )?(hear|see) me|it'?s fine now",
            r"|\bfunziona|\bva (bene|ora|adesso)\b|\brisolto\b|\bsistemato\b|mi (sentono|vedono)|tutto (ok|a posto)\b|perfetto",
            r"|funktioniert|\bgeht (jetzt|wieder)\b|\b(jetzt|nun) geht'?s\b|\b(jetzt|nun) geht es\b|\bes geht (jetzt|wieder)\b|\bklappt\b|\bgelöst\b|\bbehoben\b|(hören|sehen) mich|alles (gut|ok)\b",
            r"|работает|заработал|получилось|решено|(меня )?(слышно|видно|слышат|видят)|всё (хорошо|ок)|все (хорошо|ок)",
        ))
        .expect("the WORKS regex is valid")
    });
    static DONE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\b(done|did (it|that)|finished|turned (it )?on|switched (it )?on|(it'?s|it is|is) (now )?(on|enabled|allowed|active)|enabled( it)?|allowed( it)?|clicked allow)\b",
            r"|\b(fatto|ok fatto|attivat[oa]|(è|e') (attiv[oa]|acces[oa]|abilitat[oa])|acces[oa]|abilitat[oa]|consentit[oa]|ho cliccato)\b",
            r"|\b(erledigt|gemacht|fertig|eingeschaltet|aktiviert|ist (jetzt )?an|erlaubt|zugelassen)\b",
            r"|готово|сделал|сделано|включил|включено|включён|включен\b|разрешил|разрешено|нажал",
        ))
        .expect("the DONE regex is valid")
    });
    // It worked before, not now: "ieri funzionavano" was read as "it works now" (Jetson lab, 2026-12-12). Past forms
    // that say so ("used to work", "funzionava", "funktionierte", "работало") and "worked" with a time before now.
    static BEFORE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)\bused to work|\b(was|were) working\b|\bstopped working\b|\bworked\b.*\b(yesterday|before|earlier|until|last (week|night|time|month)|this morning)\b|\b(yesterday|earlier|last (week|night|time|month)|this morning)\b.*\bwork(ed|ing)\b",
            r"|\bfunzionav\w*|\b(andava|andavano)\b|\bsmess[oa] di funzionare|\b(ieri|stamattina|l'altro giorno|la settimana scorsa|fino a)\b.*\bfunzion|\bfunzionat[oaie]\b.*\b(ieri|fino a)\b",
            r"|\bfunktionierte\w*|\baufgehört\b|\b(gestern|vorher|früher|heute morgen|letzte woche)\b.*\b(funktioniert|ging|lief|klappte)\w*|\b(ging|lief|klappte)\b",
            r"|\bработал[аои]?\b|\bперестал\w*|\b(вчера|раньше|до этого|утром)\b.*работа",
        ))
        .expect("the BEFORE regex is valid")
    });
    // A negation wins: "it doesn't work", "non funziona", "it's on but they still can't hear me", "it didn't ask??".
    // Otherwise a question ("how does it work?") reports nothing.
    if crate::media::not_fixed(text) || BEFORE.is_match(text) {
        Some(Reply::Fails)
    } else if text.trim_end().ends_with(['?', '？']) {
        None
    } else if WORKS.is_match(text) {
        Some(Reply::Works)
    } else {
        DONE.is_match(text).then_some(Reply::Done)
    }
}

/// The user's side of a `fix` request, safe to keep: an answer to a question is never kept (a WiFi password), only
/// that it was given; a yes/no to a `confirm_*` question is kept as yes or no.
pub fn user_words(p: &Value) -> String {
    if let Some((kind, v)) = p["answer"].as_object().and_then(|a| a.iter().next()) {
        return if kind.starts_with("confirm_") {
            if autoheal_core::is_yes(v.as_str().unwrap_or("")) { "Yes, go ahead." } else { "No, leave it." }.into()
        } else {
            "(The user answered Autoheal's question; the answer is not kept.)".into()
        };
    }
    if p["escalate"] == true {
        return "It's still not working.".into();
    }
    // The photos stay out of the conversation's memory: only that there were some.
    format!("{}{}", str_of(p, "text").trim(), crate::photos::note(p["images"].as_array().map_or(0, Vec::len)))
}

/// Hides what looks like a secret the user typed into a message ("my password is hunter2", an API key).
pub fn redact(text: &str) -> String {
    static RES: std::sync::LazyLock<[regex::Regex; 2]> = std::sync::LazyLock::new(|| {
        [
            // shortcut: needs "is", "=" or ":" after the word ("password hunter2" stays); upgrade if chat logs show leaks.
            regex::Regex::new(r"(?i)\b(password|passwd|passcode|pass ?phrase|pwd|pin|wi-?fi key|network key|security key|api key|product key)\b(\s*(?:is|was|=|:)\s*)[^\s,;.!?]+").unwrap(),
            // Long token-like strings (API keys, recovery keys).
            regex::Regex::new(r"\b(sk-[\w-]{12,}|[A-Za-z0-9_\-]*\d[A-Za-z0-9_\-]*[A-Za-z][A-Za-z0-9_\-]{22,})\b").unwrap(),
        ]
    });
    let s = RES[0].replace_all(text, "$1$2[hidden]");
    RES[1].replace_all(&s, "[hidden]").into_owned()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Convo {
    pub turns: Vec<Turn>,
}

impl Convo {
    pub fn push(&mut self, t: Turn) {
        self.turns.push(t);
        if self.turns.len() > MAX_TURNS {
            self.turns.drain(..self.turns.len() - MAX_TURNS);
        }
    }

    pub fn has_run(&self, run_id: &str) -> bool {
        !run_id.is_empty() && self.turns.iter().any(|t| t.run_id == run_id)
    }

    /// The category the conversation is about: the newest turn that ran a real category's checks.
    pub fn category(&self) -> Option<&str> {
        self.turns.iter().rev().map(|t| t.category.as_str()).find(|c| crate::agent::CATEGORIES.contains(c))
    }

    /// The language the conversation's latest answer was in (`Turn::language`).
    pub fn language(&self) -> Option<&str> {
        self.turns.iter().rev().map(|t| t.language.as_str()).find(|l| !l.is_empty())
    }

    /// Offers the user said yes to in this conversation, oldest first.
    pub fn applied(&self) -> impl Iterator<Item = &Value> {
        self.turns.iter().flat_map(|t| t.applied.iter())
    }

    /// `offer` (`{tool, args}`) was already done in this conversation.
    pub fn was_applied(&self, offer: &Value) -> bool {
        self.applied().any(|a| same_offer(a, offer))
    }

    /// What the conversation is about: subjects the user named, and the categories that ran.
    pub fn subjects(&self) -> Vec<&'static str> {
        let mut s: Vec<&'static str> = self.turns.iter().flat_map(|t| subjects(&t.user)).collect();
        s.extend(self.turns.iter().filter_map(|t| crate::agent::CATEGORIES.iter().find(|c| **c == t.category).copied()));
        s
    }

    fn render_turn(n: usize, t: &Turn) -> String {
        let mut s = format!("{n}. The user wrote: \"{}\"\n", t.user);
        if !t.category.is_empty() {
            s += &format!("   Autoheal ran its {} checks (run {}), outcome {}.\n", t.category, t.run_id, t.status);
        }
        if !t.checks.is_empty() {
            s += "   Checked:\n";
            for c in &t.checks {
                let mark = if !c.ok { "PROBLEM" } else if c.was_failing { "fixed now" } else { "ok" };
                s += &format!("   - [{mark}] {}: {}\n", c.id, c.summary);
            }
        }
        s += &if t.changed.is_empty() { "   Changed: nothing.\n".to_string() } else { format!("   Changed: {}\n", t.changed.join("; ")) };
        for a in &t.applied {
            s += &format!("   Done with the user's yes (never offer it again): {} {}\n", a["tool"].as_str().unwrap_or(""), a["args"]);
        }
        s += &format!("   Autoheal answered: \"{}\"\n", t.summary);
        if let Some(w) = t.offer.as_ref().and_then(|o| o["offer"]["which"].as_str()) {
            s += &format!("   What that offer is about: {w}\n");
        }
        if !t.steps.is_empty() {
            s += &format!("   Steps it gave: {}\n", t.steps.iter().enumerate().map(|(i, x)| format!("{}) {x}", i + 1)).collect::<Vec<_>>().join(" "));
        }
        s
    }

    /// The transcript for the models, oldest first, at most `RENDER_MAX` characters (oldest turns left out first).
    pub fn render(&self) -> String {
        let head = "Earlier in this conversation (oldest first; check results are from then):\n";
        let parts: Vec<String> = self.turns.iter().enumerate().map(|(i, t)| Self::render_turn(i + 1, t)).collect();
        let mut from = 0;
        while from + 1 < parts.len() && head.len() + parts[from..].iter().map(String::len).sum::<usize>() > RENDER_MAX {
            from += 1;
        }
        let body = parts[from..].concat();
        let out = format!("{head}{}{body}", if from > 0 { "(older turns left out)\n" } else { "" });
        if out.len() <= RENDER_MAX { out } else { out.chars().take(RENDER_MAX).collect() }
    }
}

/// Follow-up intake: a new message continues the conversation's problem unless it clearly names a different one (it
/// names a subject, and none of what it names is what the conversation was about). "I already pressed block" names
/// nothing: same problem. "now the printer won't print" after a camera problem: a new one.
pub fn same_problem(text: &str, c: &Convo) -> bool {
    if c.turns.is_empty() {
        return false;
    }
    let named = subjects(text);
    let earlier = c.subjects();
    named.is_empty() || named.iter().any(|s| earlier.contains(s))
}

/// A conversation id from the GUI: short, plain characters only.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Conversations by (owner, id): the owner is the pipe caller's SID, so nobody reads another user's chat.
#[derive(Default)]
pub struct Store {
    map: HashMap<(String, String), (Convo, Instant)>,
}

impl Store {
    fn sweep(&mut self, now: Instant) {
        self.map.retain(|_, (_, at)| now.saturating_duration_since(*at) < IDLE);
    }

    /// The conversation so far (None: new, or forgotten after `IDLE`).
    pub fn get(&mut self, owner: &str, id: &str, now: Instant) -> Option<Convo> {
        self.sweep(now);
        self.map.get(&(owner.into(), id.into())).map(|(c, _)| c.clone())
    }

    pub fn record(&mut self, owner: &str, id: &str, t: Turn, now: Instant) {
        self.sweep(now);
        let key = (owner.to_string(), id.to_string());
        if !self.map.contains_key(&key) && self.map.len() >= MAX_CONVOS
            && let Some(old) = self.map.iter().min_by_key(|(_, (_, at))| *at).map(|(k, _)| k.clone())
        {
            self.map.remove(&old);
        }
        let e = self.map.entry(key).or_insert_with(|| (Convo::default(), now));
        e.0.push(t);
        e.1 = now;
    }

    /// Drops a conversation (the GUI's "New chat", or the app closing). Idempotent: true only when one was there.
    pub fn forget(&mut self, owner: &str, id: &str) -> bool {
        self.map.remove(&(owner.to_string(), id.to_string())).is_some()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meet_result() -> Value {
        json!({"run_id": "2026-11-28T10:00:00Z-ab12", "category": "camera", "status": "needs_user",
            "summary": "The camera works in Windows. Google Meet is not allowed to use it in the browser.",
            "findings": [{"id": "camera.device", "ok": true, "summary": "A camera is connected and switched on."},
                         {"id": "camera.privacy", "ok": true, "summary": "Apps may use the camera."}],
            "actions": [], "steps_for_user": ["In Meet, click the camera button at the bottom.", "Choose your camera."]})
    }

    fn turn(user: &str) -> Turn {
        Turn::new(user, &meet_result())
    }

    #[test]
    fn turns_are_bounded() {
        let mut c = Convo::default();
        for i in 0..MAX_TURNS + 3 {
            c.push(turn(&format!("message {i}")));
        }
        assert_eq!(c.turns.len(), MAX_TURNS);
        assert_eq!(c.turns[0].user, "message 3", "oldest dropped first");
        let long = "x ".repeat(5000);
        let t = Turn::new(&long, &json!({"summary": long, "findings": (0..50).map(|i| json!({"id": format!("f{i}"), "ok": true, "summary": long})).collect::<Vec<_>>()}));
        assert!(t.user.chars().count() <= TEXT_MAX + 1 && t.summary.chars().count() <= SUMMARY_MAX + 1);
        assert_eq!(t.checks.len(), LIST_MAX);
        let mut c = Convo::default();
        for _ in 0..MAX_TURNS {
            c.push(t.clone());
        }
        let r = c.render();
        assert!(r.len() <= RENDER_MAX && r.contains("older turns left out"), "{}", r.len());
    }

    #[test]
    fn problems_come_first_when_checks_are_cut() {
        let mut f: Vec<Value> = (0..20).map(|i| json!({"id": format!("ok{i}"), "ok": true, "summary": "fine"})).collect();
        f.push(json!({"id": "bad", "ok": false, "summary": "broken"}));
        f.push(json!({"id": "res", "ok": true, "before_ok": false, "summary": "was broken · fixed"}));
        let t = Turn::new("x", &json!({"findings": f}));
        assert_eq!((t.checks[0].id.as_str(), t.checks[1].id.as_str(), t.checks[1].was_failing), ("bad", "res", true));
    }

    #[test]
    fn conversations_expire_and_are_capped_per_owner() {
        let mut s = Store::default();
        let t0 = Instant::now();
        s.record("S-1", "a", turn("hi"), t0);
        assert!(s.get("S-1", "a", t0 + IDLE / 2).is_some());
        assert!(s.get("S-2", "a", t0).is_none(), "another user never sees it");
        assert!(s.get("S-1", "a", t0 + IDLE + Duration::from_secs(1)).is_none(), "forgotten after inactivity");
        assert!(s.is_empty());
        // Activity keeps it alive.
        s.record("S-1", "b", turn("one"), t0);
        s.record("S-1", "b", turn("two"), t0 + IDLE - Duration::from_secs(5));
        assert_eq!(s.get("S-1", "b", t0 + IDLE + Duration::from_secs(5)).map(|c| c.turns.len()), Some(2));
        for i in 0..MAX_CONVOS + 5 {
            s.record("S-1", &format!("c{i}"), turn("x"), t0 + IDLE + Duration::from_secs(10 + i as u64));
        }
        assert_eq!(s.len(), MAX_CONVOS);
        assert!(s.get("S-1", "b", t0 + IDLE + Duration::from_secs(100)).is_none(), "least recently used dropped");
    }

    /// Gate do-it-yourself-windows: "do it yourself" while Autoheal's offer waits is the yes to it, in every language.
    #[test]
    fn typed_yes_to_the_waiting_offer() {
        let mut c = Convo::default();
        c.push(turn("people can't hear me in Zoom"));
        assert_eq!(typed_yes(Some(&c), "do it yourself"), None, "no offer waiting");
        c.turns[0].offer = Some(serde_json::json!({"kind": crate::agent::ACTION_OFFER, "prompt": "Allow it?", "offer": {"tool": "app_media_access"}}));
        for yes in ["do it yourself", "Do it yourself!", "fallo tu", "Fallo tu.", "mach du das", "mach es selbst", "сделай сам", "Сделай это сам", "you do it", "ok", "sì", "ок", "Окей", "ладно"] {
            assert_eq!(typed_yes(Some(&c), yes), Some(crate::agent::ACTION_OFFER), "{yes}");
        }
        for not in ["do it yourself?", "ok wait", "don't do it", "non farlo", "why do it yourself", "the mic still doesn't work", "how do I do it myself"] {
            assert_eq!(typed_yes(Some(&c), not), None, "{not}");
        }
        // "May Autoheal take control…?" (owner's beta Mac 0.8.2: "fallo te" got the same question again).
        c.turns[0].offer = Some(serde_json::json!({"kind": crate::ui::UI_OFFER, "prompt": crate::ui::QUESTION, "offer": {"app": "system_settings", "page": "com.apple.Internet-Accounts-Settings.extension"}}));
        for yes in ["fallo te", "fallo tu", "do it yourself", "sì"] {
            assert_eq!(typed_yes(Some(&c), yes), Some(crate::ui::UI_OFFER), "{yes}");
        }
        assert_eq!(typed_yes(Some(&c), "non trovo l'opzione"), None);
        c.turns[0].offer.as_mut().unwrap()["kind"] = serde_json::json!(crate::agent::WORKS_OFFER);
        assert_eq!(typed_yes(Some(&c), "do it yourself"), None, "not an offer to do something");
        for yes in ["now it works", "yes", "funziona", "es geht wieder", "работает"] {
            assert_eq!(typed_yes(Some(&c), yes), Some(crate::agent::WORKS_OFFER), "{yes}");
        }
        assert_eq!(typed_yes(Some(&c), "it still doesn't work"), None);
    }

    #[test]
    fn replies_to_a_step_say_how_it_went() {
        for (text, want) in [
            ("it is turned on", Some(Reply::Done)),
            ("done", Some(Reply::Done)),
            ("è attivo", Some(Reply::Done)),
            ("ist eingeschaltet", Some(Reply::Done)),
            ("включено", Some(Reply::Done)),
            ("now it works", Some(Reply::Works)),
            ("funziona!", Some(Reply::Works)),
            ("es funktioniert jetzt", Some(Reply::Works)),
            ("теперь работает", Some(Reply::Works)),
            ("it didn't ask", Some(Reply::Fails)),
            ("it is turned on but they still can't hear me", Some(Reply::Fails)),
            ("non funziona", Some(Reply::Fails)),
            ("всё ещё ничего", Some(Reply::Fails)),
            // Worked before, not now (Jetson lab 2026-12-12: "Bene, ora funziona." with no sound).
            ("Le casse sono collegate al jack audio e ieri funzionavano", Some(Reply::Fails)),
            ("ieri funzionava", Some(Reply::Fails)),
            ("fino a ieri ha funzionato", Some(Reply::Fails)),
            ("prima andava benissimo", Some(Reply::Fails)),
            ("ha smesso di funzionare", Some(Reply::Fails)),
            ("it worked yesterday", Some(Reply::Fails)),
            ("it used to work fine", Some(Reply::Fails)),
            ("it was working this morning", Some(Reply::Fails)),
            ("the speakers stopped working", Some(Reply::Fails)),
            ("gestern funktionierte es noch", Some(Reply::Fails)),
            ("es hat gestern funktioniert", Some(Reply::Fails)),
            ("vorher ging es", Some(Reply::Fails)),
            ("вчера работало", Some(Reply::Fails)),
            ("раньше всё работало", Some(Reply::Fails)),
            ("перестал работать звук", Some(Reply::Fails)),
            // Still "it works now".
            ("it worked!", Some(Reply::Works)),
            ("ha funzionato, grazie", Some(Reply::Works)),
            ("funzionano", Some(Reply::Works)),
            ("es hat funktioniert", Some(Reply::Works)),
            ("заработало", Some(Reply::Works)),
            ("which one?", None),
            ("how does it work?", None),
            ("ok", None),
        ] {
            assert_eq!(reply(text), want, "{text}");
        }
    }

    #[test]
    fn forget_is_per_owner_and_idempotent() {
        let mut s = Store::default();
        let t0 = Instant::now();
        s.record("S-1", "a", turn("hi"), t0);
        s.record("S-2", "a", turn("hi"), t0);
        assert!(!s.forget("S-2", "b"), "nothing to forget");
        assert!(s.forget("S-1", "a"));
        assert!(!s.forget("S-1", "a"), "a second call is fine and finds nothing");
        assert!(s.get("S-1", "a", t0).is_none());
        assert!(s.get("S-2", "a", t0).is_some(), "another user's conversation with the same id stays");
    }

    #[test]
    fn no_secrets_are_kept() {
        // A WiFi password goes in `answer`: only that an answer was given is kept.
        let words = user_words(&json!({"category": "internet", "text": "wifi broken", "answer": {"wifi_password": "hunter2-secret"}}));
        assert!(!words.contains("hunter2"), "{words}");
        assert_eq!(user_words(&json!({"answer": {"confirm_close_app": "yes"}})), "Yes, go ahead.");
        assert_eq!(user_words(&json!({"answer": {"confirm_close_app": "no"}})), "No, leave it.");
        // Typed into a message by mistake.
        for t in ["my wifi password is hunter2 but it fails", "Password: hunter2", "the key sk-or-v1-0123456789abcdef0123 stopped", "pin = 4321"] {
            let r = redact(t);
            assert!(!r.contains("hunter2") && !r.contains("0123456789abcdef") && !r.contains("4321"), "{t} -> {r}");
            assert!(r.contains("[hidden]"), "{r}");
        }
        for t in ["I already pressed block", "my shift key is stuck", "Nobody can see me on the google meet call"] {
            assert_eq!(redact(t), t, "ordinary text unchanged");
        }
        let t = Turn::new("my password is hunter2", &json!({"summary": "ok", "findings": [], "actions": []}));
        assert!(!format!("{t:?}").contains("hunter2"));
        // Evidence (SSIDs, keys a probe might carry) is never kept, only id/ok/summary.
        let t = Turn::new("x", &json!({"findings": [{"id": "wlan.x", "ok": false, "summary": "s", "evidence": {"key": "SECRETKEY"}}]}));
        assert!(!format!("{t:?}").contains("SECRETKEY"));
    }

    #[test]
    fn follow_up_intake_decision() {
        let mut c = Convo::default();
        assert!(!same_problem("I already pressed block", &c), "no conversation yet: a new problem");
        c.push(turn("Nobody can see me on the google meet call"));
        for t in ["I already pressed block", "it still says blocked", "that didn't help", "I did that already, now what?", "the camera light is on but they see black"] {
            assert!(same_problem(t, &c), "{t}");
        }
        for t in ["now the printer won't print", "also my internet is down", "my battery does not charge"] {
            assert!(!same_problem(t, &c), "{t}");
        }
        assert_eq!(c.category(), Some("camera"));
    }

    #[test]
    fn transcript_carries_findings_answers_and_runs() {
        let mut c = Convo::default();
        c.push(turn("Nobody can see me on the google meet call"));
        let r = c.render();
        for want in ["Nobody can see me", "camera checks", "2026-11-28T10:00:00Z-ab12", "[ok] camera.device", "not allowed to use it in the browser", "1) In Meet", "Changed: nothing"] {
            assert!(r.contains(want), "{want} missing from {r}");
        }
        assert!(valid_id("3f2a-9b_x") && !valid_id("") && !valid_id("a/b") && !valid_id(&"a".repeat(65)));
    }
}
