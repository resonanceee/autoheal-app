//! Ask Autoheal gets a deleted file or folder back in the conversation, by rules (no model): it searches for the
//! name the user gave (`find_deleted`: the recovery screen's own search), shows what it found with a preview, asks
//! which one (or, for one, whether to restore it) and copies it to the Desktop after the user's yes
//! (`restore_deleted`, journaled: the answer's Undo removes the copy). No name yet: it asks for one. A Mac without Full
//! Disk Access: it asks to show how to allow it (the app's guide). The fix model gets `find_deleted` too, for
//! phrasings the rules miss; what it found is answered here the same way (`answer`), ending its run.

use crate::agent::{ACTION_OFFER, Machine, Outcome};
use autoheal_core::journal::Journal;
use autoheal_core::{Action, ActionStatus};
use serde_json::{Value, json};

/// "What was it called?": the user's next message is the name (free text).
pub const NAME: &str = "recover_name";
/// Several finds: the answer is the one to restore (its id from the app's button, or typed words: "the second").
pub const CHOICE: &str = "choose_found";
/// macOS without Full Disk Access: yes opens the app's guide, then the app searches again (`NAME` with the query).
pub const FDA: &str = "confirm_fda";
/// The chat shows this many finds; the recovery screen shows them all.
const SHOWN: usize = 5;
/// The folder on the Desktop copies go to (core's `recover_unix::FOLDER`, `win::recover::FOLDER`).
const FOLDER: &str = "Recovered by Autoheal";

/// The model's tool: read-only, the same search as the recovery screen.
pub fn find_spec() -> Value {
    json!({"type": "function", "function": {
        "name": "find_deleted",
        "description": "Read-only: look for a deleted file or folder the user wants back, by part of its name, in the Trash or Recycle Bin, earlier copies (restore points, File History, Time Machine, snapshots) and Dropbox's cache. Autoheal then shows the user what it found and asks which one to restore: call it once with the name the user gave (one or two words, no path) and end there.",
        "parameters": {"type": "object", "properties": {"query": {"type": "string", "description": "part of the file or folder name, e.g. Taxes or budget"}}, "required": ["query"]}
    }})
}

fn ask(out: &mut Outcome, status: &str, line: String, need: Value) {
    out.category = "recover".into();
    out.status = status.into();
    out.summary = line;
    out.steps_for_user = vec![];
    out.steps_reason = None;
    out.needs_user = Some(need).filter(|n| !n.is_null());
}

/// No name given: ask for it.
pub fn ask_name(out: &mut Outcome) {
    let q = "What was it called? Part of a file or folder name is enough.";
    ask(out, "needs_user", q.into(), json!({"kind": NAME, "prompt": q}));
}

/// Searches for `query` and answers with what was found. Returns the trace entry.
pub fn search(m: &mut dyn Machine, query: &str, out: &mut Outcome) -> Value {
    let r = m.call("find_deleted", &json!({"query": query}));
    answer(query, &r, out);
    json!({"tool": "find_deleted", "args": {"query": query}, "result": {"found": r["results"].as_array().map_or(0, Vec::len), "error": r["error"]}})
}

/// The answer to a `find_deleted` result `r` for `query`.
pub fn answer(query: &str, r: &Value, out: &mut Outcome) {
    out.root_cause = Some("recover.found".into());
    if let Some(e) = r["error"].as_str() {
        out.root_cause = Some("recover.error".into());
        return ask(out, "failed", e.into(), Value::Null);
    }
    if r["full_disk_access"] == false {
        let q = "Autoheal needs Full Disk Access to look in the Trash. Show how to allow it?";
        out.root_cause = Some("recover.full_disk_access".into());
        return ask(out, "needs_user", q.into(), json!({"kind": FDA, "prompt": q, "query": query}));
    }
    let finds: Vec<Value> = r["results"].as_array().cloned().unwrap_or_default();
    match finds.len() {
        0 => {
            out.root_cause = Some("recover.none".into());
            ask(out, "failed", format!("Autoheal found nothing called “{query}” among deleted files and earlier copies."), Value::Null);
            // Deleted files of a cloud folder are on its website: the user's own account.
            for (key, step) in [
                ("onedrive", "Look in OneDrive's recycle bin on onedrive.com."),
                ("google_drive", "Look in Google Drive's Trash on drive.google.com."),
                ("dropbox", "Look in Dropbox's deleted files on dropbox.com."),
                ("icloud", "Look in Recently Deleted on iCloud.com."),
            ] {
                if r[key] == true {
                    out.steps_for_user.push(step.into());
                }
            }
            if !out.steps_for_user.is_empty() {
                out.steps_reason = Some("credentials".into());
            }
        }
        1 => {
            let f = &finds[0];
            let name = f["name"].as_str().unwrap_or("");
            let q = if f["kind"] == "folder" { format!("Found the folder “{name}”. Restore a copy to your Desktop?") } else { format!("Found “{name}”. Restore a copy to your Desktop?") };
            ask(out, "needs_user", q.clone(), json!({"kind": ACTION_OFFER, "prompt": q, "finds": [f], "offer": {"tool": "restore_deleted", "args": {"id": f["id"]}}}));
        }
        n => {
            let shown: Vec<Value> = finds.iter().take(SHOWN).cloned().collect();
            let kept: Vec<Value> = shown.iter().map(|f| json!({"id": f["id"], "name": f["name"]})).collect();
            let q = "Which one should Autoheal restore to your Desktop?";
            ask(out, "needs_user", format!("Found {n} that match “{query}”."), json!({"kind": CHOICE, "prompt": q, "finds": shown, "more": n.saturating_sub(SHOWN), "query": query, "offer": {"finds": kept}}));
        }
    }
}

/// The find the user picked from `CHOICE` (`kept`: the finds kept with the question): its id from the app's button,
/// a number or ordinal ("2", "the second", "il secondo", "die zweite", "второй", "the last"), "the newest", or words
/// naming exactly one of them. None: not a pick.
pub fn pick(kept: &Value, answer: &str) -> Option<String> {
    let finds = kept["finds"].as_array()?;
    let ids: Vec<&str> = finds.iter().filter_map(|f| f["id"].as_str()).collect();
    let a = answer.trim().to_lowercase();
    if let Some(id) = ids.iter().find(|id| **id == a) {
        return Some(id.to_string());
    }
    const ORD: &[(usize, &str)] = &[
        (0, r"\b(1|first|newest|latest|most recent|primo|prima|più recente|erste[nrs]?|neueste[nrs]?|первы\w*|самы\w* нов\w*)\b"),
        (1, r"\b(2|second|secondo|seconda|zweite[nrs]?|втор\w*)\b"),
        (2, r"\b(3|third|terzo|terza|dritte[nrs]?|трет\w*)\b"),
        (3, r"\b(4|fourth|quarto|quarta|vierte[nrs]?|четв[её]рт\w*)\b"),
        (4, r"\b(5|fifth|quinto|quinta|fünfte[nrs]?|пят\w*)\b"),
        (usize::MAX, r"\b(last|ultimo|ultima|letzte[nrs]?|последн\w*)\b"),
    ];
    let hits: Vec<usize> = ORD.iter().filter(|(_, p)| regex::Regex::new(&format!("(?i){p}")).is_ok_and(|r| r.is_match(&a))).map(|(i, _)| if *i == usize::MAX { ids.len().saturating_sub(1) } else { *i }).collect();
    if let [i] = hits[..]
        && let Some(id) = ids.get(i)
    {
        return Some(id.to_string());
    }
    let named: Vec<&Value> = finds.iter().filter(|f| f["name"].as_str().is_some_and(|n| !n.is_empty() && a.contains(&n.to_lowercase()))).collect();
    match named[..] {
        [f] => f["id"].as_str().map(String::from),
        _ => None,
    }
}

/// The user's pick from `CHOICE`: that find restored (`agent::answer_action` with `restore_deleted`, as a yes to it).
/// None: the answer names none of them (the caller treats it as a new message).
pub fn choice(m: &mut dyn Machine, kept: Option<&Value>, answer: &str) -> Option<Outcome> {
    let id = pick(kept?, answer)?;
    Some(crate::agent::answer_action(m, Some(&json!({"tool": "restore_deleted", "args": {"id": id}})), "recover"))
}

/// A typed answer to `NAME` that reads like a name (a few words, no question): it is searched for. Anything else is a
/// new message.
pub fn looks_like_name(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().count() <= 60 && t.split_whitespace().count() <= 5 && !t.contains('?')
}

/// The copy's line, as the recovery screen's restore says it.
pub fn copied(name: &str) -> String {
    format!("Copied {} to the folder {FOLDER} on your Desktop.", name)
}

/// `restore_deleted` without the user's yes: the question for that find.
pub fn restore_question(id: &str, name: &str) -> Value {
    let q = format!("Found “{name}”. Restore a copy to your Desktop?");
    json!({"outcome": "needs_user", "summary": q, "needs_user": {"kind": ACTION_OFFER, "prompt": q, "offer": {"tool": "restore_deleted", "args": {"id": id}}}})
}

/// The real computer's `find_deleted` / `restore_deleted`, for the person the service runs this conversation for
/// (`autoheal_core::RUN_USER`); ids are theirs only (`recover::found`). The copy is journaled in the run's journal `j`
/// and listed in `actions`, so the answer's Undo removes it.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn os_call(_: &str, _: &Value, _: &mut Journal, _: &mut Vec<Action>, _: &mut dyn FnMut(&str, Option<u8>)) -> Value {
    json!({"error": "Recovering a file works only through the Autoheal app."})
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub fn os_call(name: &str, args: &Value, j: &mut Journal, actions: &mut Vec<Action>, progress: &mut dyn FnMut(&str, Option<u8>)) -> Value {
    #[cfg(unix)]
    use autoheal_core::recover_unix as rec;
    #[cfg(windows)]
    use autoheal_core::win::recover as rec;
    let Some(sid) = autoheal_core::RUN_USER.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return json!({"error": "Recovering a file works only through the Autoheal app."});
    };
    let now = std::time::Instant::now();
    match name {
        "find_deleted" => {
            match rec::search(&sid, false, args["query"].as_str().unwrap_or(""), None, &autoheal_core::CANCEL) {
                Ok((hits, mut meta)) => {
                    meta["results"] = json!(autoheal_core::recover::found().put(&sid, "search", hits, now));
                    meta
                }
                Err(e) => json!({"error": e}),
            }
        }
        _ => {
            let gone = || json!({"outcome": "failed", "summary": "That file is no longer in the list. Search again."});
            let Some(hit) = args["id"].as_str().and_then(|id| autoheal_core::recover::found().get(&sid, id, now)) else { return gone() };
            if args["agreed"] != true {
                return restore_question(&hit.id, &hit.name);
            }
            match rec::restore_in(&sid, &hit, &autoheal_core::CANCEL, progress, j) {
                Ok((path, jid)) => {
                    let line = copied(&hit.name);
                    actions.push(Action { fix: "recover_copy".into(), status: ActionStatus::Applied, journal_id: Some(jid), summary: line.clone() });
                    json!({"outcome": "applied", "summary": line, "path": path})
                }
                Err(e) => json!({"outcome": "failed", "summary": e}),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(id: &str, name: &str, kind: &str) -> Value {
        json!({"id": id, "name": name, "kind": kind, "from": "/Users/a/Documents", "source": "trash", "when": "2026-12-03T10:00:00Z", "size": 10})
    }

    #[test]
    fn answers_by_how_many_were_found() {
        let mut o = Outcome::default();
        answer("Taxes", &json!({"results": [find("aa", "Taxes", "folder")]}), &mut o);
        let n = o.needs_user.clone().unwrap();
        assert_eq!((o.status.as_str(), n["kind"].as_str(), n["prompt"].as_str()), ("needs_user", Some(ACTION_OFFER), Some("Found the folder “Taxes”. Restore a copy to your Desktop?")));
        assert_eq!(n["offer"], json!({"tool": "restore_deleted", "args": {"id": "aa"}}));
        assert_eq!(n["finds"][0]["name"], "Taxes");

        let mut o = Outcome::default();
        let many: Vec<Value> = (0..7).map(|i| find(&format!("{i:02}"), &format!("Budget {i}.xlsx"), "file")).collect();
        answer("budget", &json!({"results": many}), &mut o);
        let n = o.needs_user.clone().unwrap();
        assert_eq!((o.summary.as_str(), n["kind"].as_str()), ("Found 7 that match “budget”.", Some(CHOICE)));
        assert_eq!((n["finds"].as_array().unwrap().len(), n["more"].as_u64()), (5, Some(2)));
        assert_eq!(n["offer"]["finds"][4], json!({"id": "04", "name": "Budget 4.xlsx"}));

        let mut o = Outcome::default();
        answer("x", &json!({"results": [], "dropbox": true, "onedrive": false}), &mut o);
        assert_eq!((o.status.as_str(), o.needs_user.is_none(), o.steps_for_user.len(), o.root_cause.as_deref()), ("failed", true, 1, Some("recover.none")));

        let mut o = Outcome::default();
        answer("x", &json!({"results": [find("aa", "x", "file")], "full_disk_access": false}), &mut o);
        assert_eq!(o.needs_user.unwrap(), json!({"kind": FDA, "prompt": "Autoheal needs Full Disk Access to look in the Trash. Show how to allow it?", "query": "x"}));
    }

    #[test]
    fn picks_by_button_number_ordinal_or_name() {
        let kept = json!({"finds": [{"id": "a1", "name": "Taxes 2025"}, {"id": "b2", "name": "Taxes 2024"}, {"id": "c3", "name": "Old taxes"}]});
        for (said, want) in [("b2", Some("b2")), ("2", Some("b2")), ("the second one", Some("b2")), ("il terzo", Some("c3")), ("die erste bitte", Some("a1")), ("второй", Some("b2")), ("the last", Some("c3")), ("the newest", Some("a1")), ("Taxes 2024 please", Some("b2")), ("old taxes", Some("c3")), ("taxes", None), ("none of these", None), ("1 or 2", None)] {
            assert_eq!(pick(&kept, said).as_deref(), want, "{said}");
        }
        assert!(looks_like_name("Taxes 2025") && looks_like_name("budget") && !looks_like_name("actually my wifi doesn't work anymore since the update") && !looks_like_name("what?"));
    }
}
