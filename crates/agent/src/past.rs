//! "What did you do to my computer?" (issue #59): Autoheal's own past changes, answered by rule from the saved runs and
//! their undo journal, never by a model. Questions in every language Autoheal speaks; the answer in English, rendered
//! in the user's language on the way out (`i18n`).

use crate::agent::Outcome;
use crate::convo::Convo;
use autoheal_core::journal::{EntryStatus, Journal};
use autoheal_core::{ActionStatus, Report};
use serde_json::json;
use std::path::Path;
use std::sync::LazyLock;

/// Saved runs read for the answer (newest first), and changes listed.
const SCAN: usize = 200;
const SHOWN: usize = 10;

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

pub const NONE: &str = "Autoheal hasn't changed anything on this computer.";
const ONLY_CHECKED: &str = "It only ran checks.";
const CHAT_CHECKED: &str = "In this chat it only ran checks.";
const CHAT_NOTHING: &str = "In this chat Autoheal only ran checks and changed nothing.";
const ONE: &str = "Autoheal made this change on this computer.";
const SOME: &str = "Autoheal made these changes on this computer, newest first.";
const LATEST: &str = "These are the latest changes Autoheal made on this computer, newest first.";
const UNDO: &str = "To put a change back, use Undo in History.";

/// The user asks what Autoheal did or changed on their computer, in any language Autoheal speaks, typos included;
/// never "what can you do", "what should I do" or "what does this do".
// shortcut: cue phrases and the usual typos; upgrade if testers word it otherwise.
pub fn asks(text: &str) -> bool {
    static ASKS: LazyLock<regex::Regex> = LazyLock::new(|| {
        let you = r"(you|u|yuo|yu|ya|autoheal)";
        let done = r"(do|done|did|doing|change\w*|chang|chnag\w*|chaneg\w*|cahng\w*|modif\w*|touch\w*|mess\w*|switch\w*|turn\w*)";
        regex::Regex::new(&format!(
            concat!(
                r"(?i)\b(what|wht|wat|waht|whta|wha)\s+(exactly\s+)?(did|have|has|dit|dd)\s+{you}\s+(just\s+|exactly\s+|actually\s+)?{done}\b",
                r"|\b(did|have|dit|dd)\s+{you}\s+(just\s+)?{done}\s+(anything|something|any\s?thing|some\s?thing|smth|stuff|things|my|on|to|with)\b",
                r"|^\W*(so\s+)?(what|wht|wat|waht)('s|\s+has|\s+is)?\s+changed\W*$|\b(what|wht|wat|waht)('s|\s+has)?\s+changed\s+(on|in|with|to)\s+(my|the|this)\b",
                // Italian
                r"|\b(cosa|che|cos'|che\s+cosa)\s*(mi\s+)?(hai|ahi|hia|ha|avete)\s+(fatt?o|fato|cambiat?o|camb\w*|modificat\w*|toccat\w*|combinat\w*)\b",
                r"|\b(hai|ahi|ha|avete)\s+(fatto|cambiato|modificato|toccato)\s+(qualcosa|qualcos|niente|nulla|delle|modifiche|qualche)",
                r"|^\W*(cosa|che)\s+(è|e'|e)\s+cambiato\W*$",
                // German
                r"|\bwas\s+(hast\s+du|haben\s+sie|hat\s+autoheal|habt\s+ihr)\b[^.?!]{{0,40}}\b(gemacht|getan|angestellt|ge(ä|a|ae)ndert|ver(ä|a|ae)ndert|umgestellt)\b",
                r"|\b(hast\s+du|haben\s+sie|hat\s+autoheal)\s+(etwas|was|irgendwas|irgendetwas)\b[^.?!]{{0,40}}\b(gemacht|ge(ä|a|ae)ndert|ver(ä|a|ae)ndert|umgestellt)\b",
                r"|^\W*was\s+(hat\s+sich|ist)\s+(ge|ver)(ä|a|ae)ndert\W*$",
                // Russian
                r"|(что|чё|шо)\s+(ты|вы|autoheal)\s+(сейчас\s+|только\s+что\s+|там\s+)?(сдела\w*|сдлал\w*|измени(л|ла|ли)\b|поменя(л|ла|ли)\b|натвори\w*|трога\w*)",
                r"|(ты|вы|autoheal)\s+(что-то|что-нибудь|что\s+то|что-либо|чего-то)\s+(измени\w*|поменя\w*|сдела\w*|трога\w*)",
                r"|(ты|вы|autoheal)\s+(измени(л|ла|ли)|поменя(л|ла|ли))\s+(что-то|что-нибудь|что\s+то|что-либо)",
                r"|^\W*что\s+(изменилось|поменялось)\W*$",
            ),
            you = you,
            done = done
        ))
        .expect("past::asks is valid")
    });
    ASKS.is_match(&text.replace('’', "'"))
}

/// The saved runs this user may see (`Report::visible_to`), newest first, with the undo journal's word on each change:
/// put back since (rolled_back), or still undoable (keeps its `journal_id`; none when nothing can put it back).
pub fn saved() -> Vec<Report> {
    let user = autoheal_core::run_user();
    read(&autoheal_core::reports_dir(), &autoheal_core::data_dir().join("journal"), user.as_deref())
}

pub fn read(reports: &Path, journal: &Path, user: Option<&str>) -> Vec<Report> {
    let mut runs = autoheal_core::history(reports, SCAN, |r| r.visible_to(user));
    for r in &mut runs {
        let j = Journal::load(journal.to_path_buf(), &r.run_id).ok();
        for a in &mut r.actions {
            let e = j.as_ref().and_then(|j| j.entries.iter().find(|e| Some(&e.journal_id) == a.journal_id.as_ref()));
            match e.map(|e| e.status) {
                Some(EntryStatus::RolledBack) => a.status = ActionStatus::RolledBack,
                Some(EntryStatus::Applied | EntryStatus::Pending) => {}
                _ => a.journal_id = None,
            }
        }
    }
    runs
}

/// One change for the answer: when (local day, month and time), what, undone since, can still be undone.
struct Change {
    when: Option<(u32, &'static str, String)>,
    what: String,
    undone: bool,
    undo: bool,
}

/// Day, month name and HH:MM in local time of a run id ("2026-12-14T10:32:05Z-ab12"); `offset`: seconds east of UTC.
fn when(run_id: &str, offset: i64) -> Option<(u32, &'static str, String)> {
    let day = crate::updates::day(run_id)?;
    let hms: Vec<u64> = run_id.get(11..19)?.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let secs = i64::try_from(day * 86_400 + hms.first()? * 3600 + hms.get(1)? * 60 + hms.get(2)?).ok()? + offset;
    let local = autoheal_core::utc(u64::try_from(secs).ok()?);
    let (m, d): (usize, u32) = (local.get(5..7)?.parse().ok()?, local.get(8..10)?.parse().ok()?);
    Some((d, MONTHS.get(m.checked_sub(1)?)?, local.get(11..16)?.to_string()))
}

fn line(c: &Change) -> String {
    let what = c.what.trim();
    let what = if what.ends_with(['.', '!', '?']) { what.to_string() } else { format!("{what}.") };
    match (&c.when, c.undone) {
        (Some((day, month, time)), false) => format!("• On {day} {month} at {time}: {what}"),
        (Some((day, month, time)), true) => format!("• On {day} {month} at {time}, since undone: {what}"),
        (None, false) => format!("• In this chat: {what}"),
        (None, true) => format!("• In this chat, since undone: {what}"),
    }
}

/// The answer, by rule: what Autoheal changed on this computer (`runs`: the saved runs, newest first, as `read` gives
/// them), newest first with when and whether it was undone since, or that it changed nothing; what this chat
/// (`earlier`) only checked. No offer: the user asked a question.
pub fn answer(runs: &[Report], earlier: Option<&Convo>, offset: i64, out: &mut Outcome) {
    let shown = |s: &ActionStatus| matches!(s, ActionStatus::Applied | ActionStatus::Pending | ActionStatus::RolledBack);
    let mut changes: Vec<Change> = runs
        .iter()
        .flat_map(|r| r.actions.iter().rev().filter(|a| shown(&a.status) && !a.summary.trim().is_empty()).map(move |a| (r, a)))
        .map(|(r, a)| Change { when: when(&r.run_id, offset), what: a.summary.clone(), undone: a.status == ActionStatus::RolledBack, undo: a.status == ActionStatus::Applied && a.journal_id.is_some() })
        .collect();
    // This chat's changes a saved run doesn't have (the service saves every run, a simulated machine doesn't).
    let turns = earlier.map_or(&[][..], |c| &c.turns[..]);
    let chat: Vec<Change> = turns
        .iter()
        .rev()
        .filter(|t| !runs.iter().any(|r| r.run_id == t.run_id))
        .flat_map(|t| t.changed.iter().rev())
        .filter_map(|c| {
            let (what, status) = c.rsplit_once(" (")?;
            let status = status.trim_end_matches(')');
            ["applied", "pending", "rolled_back"].contains(&status).then(|| Change { when: None, what: what.to_string(), undone: status == "rolled_back", undo: false })
        })
        .filter(|c| !c.what.trim().is_empty())
        .collect();
    changes.splice(0..0, chat);
    let checked_here = turns.iter().any(|t| !t.checks.is_empty() || crate::agent::CATEGORIES.contains(&t.category.as_str()));
    let changed_here = turns.iter().any(|t| t.changed.iter().any(|c| c.ends_with("(applied)") || c.ends_with("(pending)")) || !t.applied.is_empty());
    let mut said: Vec<String> = vec![];
    if changes.is_empty() {
        said.push(NONE.into());
        if checked_here {
            said.push(CHAT_CHECKED.into());
        } else if !runs.is_empty() {
            said.push(ONLY_CHECKED.into());
        }
    } else {
        if checked_here && !changed_here {
            said.push(CHAT_NOTHING.into());
        }
        let more = changes.len() > SHOWN;
        changes.truncate(SHOWN);
        let head = if more { LATEST } else if changes.len() == 1 { ONE } else { SOME };
        // One block for the chat's line (`autoheal_core::fit` splits sentences only before a capital, never before "•");
        // `i18n` translates it line by line.
        said.push(std::iter::once(head.to_string()).chain(changes.iter().map(line)).collect::<Vec<_>>().join("\n"));
        if changes.iter().any(|c| c.undo) {
            said.push(UNDO.into());
        }
    }
    (out.status, out.summary) = ("healthy".into(), said.join(" "));
    out.trace.push(json!({"intent": "past changes", "changes": changes.len(), "undoable": changes.iter().filter(|c| c.undo).count(), "checked_here": checked_here}));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convo::Turn;
    use autoheal_core::{Action, Status};

    fn report(run_id: &str, actions: &[(&str, ActionStatus, Option<&str>)]) -> Report {
        let mut r = autoheal_core::failed_report("internet", "x");
        r.run_id = run_id.into();
        r.status = Status::Fixed;
        r.actions = actions.iter().map(|(s, st, j)| Action { fix: "f".into(), status: *st, journal_id: j.map(String::from), summary: (*s).into() }).collect();
        r
    }

    #[test]
    fn asks_what_autoheal_did_in_every_language() {
        for t in [
            "what did you do with my pc",
            "What did you do to my laptop?",
            "what did you change?",
            "did you change anything?",
            "Did you change something on my computer",
            "what changed?",
            "wat did u do",
            "what did yuo chnage",
            "what have you done to my computer",
            "what did autoheal change",
            "cosa hai fatto al mio pc?",
            "cosa hai cambiato",
            "che hai combinato?",
            "cos'hai fatto",
            "hai cambiato qualcosa?",
            "Was hast du gemacht?",
            "Was haben Sie mit meinem Computer gemacht?",
            "was hast du geändert",
            "was hast du an meinem Laptop verändert",
            "Haben Sie etwas geändert?",
            "что ты сделал с моим компьютером?",
            "Что вы изменили?",
            "ты что-то изменил?",
            "что ты изменил",
        ] {
            assert!(asks(t), "{t}");
        }
        for t in [
            "what can you do?",
            "what should I do?",
            "what does this do?",
            "what do you do",
            "what did I do wrong",
            "what did you find?",
            "my wifi doesn't work",
            "cosa posso fare?",
            "cosa devo fare",
            "cosa fa questo programma?",
            "Was kann ich tun?",
            "Was soll ich machen?",
            "Was macht das?",
            "что мне делать?",
            "что ты умеешь?",
            "что делает эта программа?",
            "the screen changed colour",
        ] {
            assert!(!asks(t), "{t}");
        }
    }

    #[test]
    fn never_changed_says_so_and_what_it_checked() {
        let mut out = Outcome::default();
        answer(&[], None, 0, &mut out);
        assert_eq!((out.status.as_str(), out.summary.as_str()), ("healthy", NONE));
        let mut out = Outcome::default();
        answer(&[report("2026-12-14T10:32:05Z-ab12", &[])], None, 0, &mut out);
        assert_eq!(out.summary, format!("{NONE} {ONLY_CHECKED}"));
        assert!(out.needs_user.is_none());
    }

    #[test]
    fn changes_newest_first_with_when_and_undone() {
        let runs = [
            report("2026-12-14T10:32:05Z-ab12", &[("Switched Bluetooth back on.", ActionStatus::Applied, Some("2026-12-14T10:32:05Z-ab12#1"))]),
            report("2026-12-12T09:10:00Z-cd34", &[("Switched WiFi back on.", ActionStatus::RolledBack, Some("2026-12-12T09:10:00Z-cd34#1")), ("Checked the router", ActionStatus::Skipped, None)]),
        ];
        let mut out = Outcome::default();
        answer(&runs, None, 3600, &mut out);
        assert_eq!(out.summary, format!("{SOME}\n• On 14 December at 11:32: Switched Bluetooth back on.\n• On 12 December at 10:10, since undone: Switched WiFi back on. {UNDO}"));
        // The chat keeps it whole (one line), and every piece of it has its translation.
        let (line, rest) = autoheal_core::fit(&out.summary, false);
        assert_eq!((line.as_str(), rest.as_str()), (out.summary.as_str(), ""));
        for l in ["it", "de", "ru"] {
            let t = autoheal_core::i18n::tr(&out.summary, l);
            assert!(!t.contains("On ") && !t.contains("Undo in History") && !t.contains("December") && !t.contains("Bluetooth back") && !t.contains("WiFi back"), "{l}: {t}");
        }
        // Nothing left to undo: no Undo line.
        let mut out = Outcome::default();
        answer(&runs[1..], None, 0, &mut out);
        assert_eq!(out.summary, format!("{ONE}\n• On 12 December at 09:10, since undone: Switched WiFi back on."));
    }

    #[test]
    fn a_chat_that_only_checked_says_so() {
        let checked = Turn::new("my wifi is slow", &json!({"run_id": "r1", "category": "internet", "status": "healthy", "summary": "Your internet works.", "findings": [{"id": "net.ok", "ok": true, "summary": "Connected"}], "actions": []}));
        let c = Convo { turns: vec![checked] };
        let mut out = Outcome::default();
        answer(&[], Some(&c), 0, &mut out);
        assert_eq!(out.summary, format!("{NONE} {CHAT_CHECKED}"));
        let earlier = [report("2026-12-01T08:00:00Z-aa", &[("Switched WiFi back on.", ActionStatus::Applied, None)])];
        let mut out = Outcome::default();
        answer(&earlier, Some(&c), 0, &mut out);
        assert_eq!(out.summary, format!("{CHAT_NOTHING} {ONE}\n• On 1 December at 08:00: Switched WiFi back on."));
        // A change made in this chat that no saved run has yet.
        let fixed = Turn::new("turn on wifi", &json!({"run_id": "r2", "category": "internet", "status": "fixed", "summary": "Done.", "findings": [], "actions": [{"summary": "Switched WiFi back on.", "status": "applied"}]}));
        let c = Convo { turns: vec![fixed] };
        let mut out = Outcome::default();
        answer(&[], Some(&c), 0, &mut out);
        assert_eq!(out.summary, format!("{ONE}\n• In this chat: Switched WiFi back on."));
    }

    #[test]
    fn the_journal_says_what_was_undone_and_what_still_can_be() {
        let dir = std::env::temp_dir().join(format!("autoheal-past-{}", std::process::id()));
        let (reports, journal) = (dir.join("reports"), dir.join("journal"));
        let id = "2026-12-14T10:32:05Z-ab12";
        let mut j = Journal::new(id, Some(journal.clone()));
        let a = j.record("radio_on", autoheal_core::journal::Undo::Radio { iface: "w".into(), on: false }).unwrap();
        let b = j.record("reset_dns", autoheal_core::journal::Undo::Ps { script: "x".into() }).unwrap();
        j.mark(&a, EntryStatus::Applied);
        j.mark(&b, EntryStatus::RolledBack);
        let mut r = report(id, &[("Switched WiFi on.", ActionStatus::Applied, Some(&a)), ("Reset DNS.", ActionStatus::Applied, Some(&b)), ("Opened Spotify.", ActionStatus::Applied, None)]);
        r.user = Some("S-1".into());
        autoheal_core::save_report(&reports, &r).unwrap();
        let mut other = report("2026-12-15T10:00:00Z-ff", &[("Theirs.", ActionStatus::Applied, None)]);
        other.user = Some("S-2".into());
        autoheal_core::save_report(&reports, &other).unwrap();
        let got = read(&reports, &journal, Some("S-1"));
        assert_eq!(got.len(), 1, "another user's run stays out");
        let st: Vec<(ActionStatus, bool)> = got[0].actions.iter().map(|a| (a.status, a.journal_id.is_some())).collect();
        assert_eq!(st, [(ActionStatus::Applied, true), (ActionStatus::RolledBack, true), (ActionStatus::Applied, false)]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
