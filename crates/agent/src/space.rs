//! Freeing disk space by the user's own files (issue #48), by rules: never a model's yes/no about "many recordings".
//! `find_large_files` measures the free space and, when the disk is nearly full, ends the run with Autoheal's card: the
//! biggest files (name, folder, size, date), none ticked, and the choices Move to Trash, Copy first, Keep.
//! `trash_files` is the same card for exactly the files the user asked to remove. The user's pick runs here (`answer`):
//! the files go to the Trash (Recycle Bin) journaled, so Undo puts them back; "Copy first" copies them to the folder
//! the user picked, checks each copy and only then offers the move. Nothing is ever deleted for good.

use crate::agent::{Machine, Os, Outcome};
use autoheal_core::journal::Journal;
use autoheal_core::trash::{gb, size};
use autoheal_core::{Action, ActionStatus};
use serde_json::{Value, json};

pub const FIND: &str = "find_large_files";
pub const TRASH: &str = "trash_files";
/// The card's question: the answer is `trash:<ids>`, `copy:<ids>|<folder>` or `keep` (the app's buttons).
pub const CHOICE: &str = "choose_trash";
/// The card's fields the app shows (the service copies them onto the result; `offer` stays with the service).
pub const SHOWN: &[&str] = &["files", "free", "size", "destinations", "copied"];

pub fn find_spec() -> Value {
    json!({"type": "function", "function": {
        "name": FIND,
        "description": "Read-only: the free space of the disk and the user's biggest files (Desktop, Documents, Downloads, videos, music, pictures). When the disk is nearly full, Autoheal shows the user those files and asks which to move to the Trash (the run ends there). Otherwise it returns the free space: removing files then does not make the computer faster.",
        "parameters": {"type": "object", "properties": {}}
    }})
}

pub fn trash_spec() -> Value {
    json!({"type": "function", "function": {
        "name": TRASH,
        "description": "Offer to move files the user asked to remove to the Trash (Recycle Bin on Windows), never deleting them for good: Autoheal shows the user exactly these files and asks which to move (the run ends there); Undo puts them back. Only files in the user's own folders.",
        "parameters": {"type": "object", "properties": {"paths": {"type": "array", "items": {"type": "string"}, "description": "full paths of the files"}}, "required": ["paths"]}
    }})
}

/// What a scan (`autoheal_core::trash::scan`, or a scenario's) tells the model, or Autoheal's card when it offers.
/// `own`: the user named these files (`trash_files`); else the offer is a speed fix, only for a nearly full disk.
pub fn reply(os: Os, scan: &Value, own: bool) -> Value {
    if scan["error"].is_string() {
        return scan.clone();
    }
    let (free, total) = (scan["free"].as_u64().unwrap_or(0), scan["size"].as_u64().unwrap_or(0));
    let files = scan["files"].as_array().cloned().unwrap_or_default();
    let full = scan["nearly_full"] == true;
    if files.is_empty() || !(full || own) {
        let note = if full {
            "The disk is nearly full, but Autoheal found no big files of the user's to offer: say so and give the steps."
        } else {
            "The disk is not nearly full: removing files does not make the computer faster. Never offer it as a speed fix; name the free space if it comes up."
        };
        return json!({"free": gb(free), "size": gb(total), "nearly_full": full, "big_files": files.len(), "note": note});
    }
    let q = match (full, os == Os::Windows) {
        (true, false) => format!("Only {} free of {}. Move some of these to the Trash?", gb(free), gb(total)),
        (true, true) => format!("Only {} free of {}. Move some of these to the Recycle Bin?", gb(free), gb(total)),
        (false, false) => format!("{} free of {}. Move these to the Trash?", gb(free), gb(total)),
        (false, true) => format!("{} free of {}. Move these to the Recycle Bin?", gb(free), gb(total)),
    };
    let ids: Vec<String> = (1..=files.len()).map(|i| format!("f{i}")).collect();
    let shown: Vec<Value> = files.iter().zip(&ids).map(|(f, id)| json!({"id": id, "name": f["name"], "from": f["from"], "size": f["size"], "when": f["when"], "video": f["video"] == true})).collect();
    let kept: Vec<Value> = files.iter().zip(&ids).map(|(f, id)| json!({"id": id, "name": f["name"], "path": f["path"], "size": f["size"]})).collect();
    let dests = scan["destinations"].as_array().cloned().unwrap_or_default();
    let need = json!({"kind": CHOICE, "prompt": q, "files": shown, "free": free, "size": total, "destinations": dests,
        "offer": {"files": kept, "destinations": dests}});
    json!({"outcome": "needs_user", "summary": q, "category": "slow", "root_cause": if full { "slow.disk_full" } else { "space.files" }, "needs_user": need})
}

/// The card a tool reply carries, as the run's answer. False: no card (the reply goes to the model).
pub fn offered(r: &Value, out: &mut Outcome) -> bool {
    let Some(n) = r["needs_user"].as_object().filter(|n| n.get("kind").and_then(Value::as_str) == Some(CHOICE)) else { return false };
    out.status = "needs_user".into();
    out.summary = r["summary"].as_str().unwrap_or("").into();
    out.category = "slow".into();
    out.root_cause = r["root_cause"].as_str().map(String::from);
    out.steps_for_user = vec![];
    out.steps_reason = None;
    out.tips = vec![];
    out.needs_user = Some(Value::Object(n.clone()));
    true
}

/// By rule, after any answer: the checks found the disk nearly full and the answer leaves the user steps (or nothing)
/// to free space. Autoheal's card instead, once per conversation (a Keep is never asked again).
pub fn rule(m: &mut dyn Machine, out: &mut Outcome, asked_before: bool, trace: &mut Vec<Value>) {
    let full = out.root_cause.as_deref() == Some("slow.disk_full") || out.rules["findings"].as_array().is_some_and(|f| f.iter().any(|x| x["id"] == "slow.disk_full" && x["ok"] == false));
    let free_q = out.needs_user.as_ref().is_none_or(|n| n["kind"] == "confirm_data_loss");
    if !full || !free_q || asked_before || out.status == "fixed" || !m.tools().iter().any(|t| t["function"]["name"] == FIND) {
        return;
    }
    let r = m.call(FIND, &json!({}));
    let shown = offered(&r, out);
    trace.push(json!({"guard": true, "space": "disk nearly full", "card": shown}));
}

/// `trash:f1,f3` / `copy:f1|/Volumes/USB` / `keep`: (action, ids, folder). None: not one of the card's answers.
fn parse(a: &str) -> Option<(&str, Vec<&str>, Option<&str>)> {
    let a = a.trim();
    if a == "keep" {
        return Some(("keep", vec![], None));
    }
    let (act, rest) = a.split_once(':')?;
    let (ids, dest) = match act {
        "trash" => (rest, None),
        "copy" => rest.split_once('|').map(|(i, d)| (i, Some(d)))?,
        _ => return None,
    };
    let ids: Vec<&str> = ids.split(',').map(str::trim).filter(|i| !i.is_empty()).collect();
    (!ids.is_empty()).then_some((act, ids, dest))
}

/// The user's answer to the card (`kept`: what the service kept with it). None: not a button's answer (typed words:
/// the caller treats them as a new message).
pub fn answer(m: &mut dyn Machine, kept: Option<&Value>, said: &str) -> Option<Outcome> {
    let (act, ids, dest) = parse(said)?;
    let os = m.os();
    let mut out = Outcome { category: "slow".into(), status: "healthy".into(), summary: "Autoheal left your files as they are.".into(), ..Outcome::default() };
    if act == "keep" {
        return Some(out);
    }
    let all = kept.and_then(|k| k["files"].as_array()).cloned().unwrap_or_default();
    let picked: Vec<&Value> = all.iter().filter(|f| f["id"].as_str().is_some_and(|i| ids.contains(&i))).collect();
    if picked.len() != ids.len() {
        (out.status, out.summary) = ("failed".into(), "That list is out of date. Ask Autoheal again.".into());
        return Some(out);
    }
    let paths: Vec<&Value> = picked.iter().map(|f| &f["path"]).collect();
    let bytes: u64 = picked.iter().filter_map(|f| f["size"].as_u64()).sum();
    if let Some(d) = dest {
        let r = m.call(TRASH, &json!({"paths": paths, "agreed": true, "copy_to": d}));
        out.trace.push(json!({"tool": TRASH, "copy": true, "count": picked.len(), "outcome": r["outcome"]}));
        if r["outcome"] != "copied" {
            (out.status, out.summary) = ("failed".into(), r["summary"].as_str().unwrap_or("Autoheal could not copy every file there. Nothing was removed.").into());
            return Some(out);
        }
        // Named as the card named it (USB stick, iCloud Drive), else by the folder's own name.
        let dests = kept.and_then(|k| k["destinations"].as_array()).cloned().unwrap_or_default();
        let place = dests.iter().find(|x| x["path"] == d).and_then(|x| x["name"].as_str()).map(String::from)
            .unwrap_or_else(|| std::path::Path::new(d).file_name().map_or(d.to_string(), |n| n.to_string_lossy().to_string()));
        let q = match (picked.len(), os == Os::Windows) {
            (1, false) => format!("Copied {} to {}. Move the original to the Trash?", picked[0]["name"].as_str().unwrap_or(""), place),
            (1, true) => format!("Copied {} to {}. Move the original to the Recycle Bin?", picked[0]["name"].as_str().unwrap_or(""), place),
            (n, false) => format!("Copied {} files ({}) to {}. Move the originals to the Trash?", n, size(bytes), place),
            (n, true) => format!("Copied {} files ({}) to {}. Move the originals to the Recycle Bin?", n, size(bytes), place),
        };
        let files: Vec<Value> = picked.iter().map(|f| (*f).clone()).collect();
        let shown: Vec<Value> = files.iter().map(|f| json!({"id": f["id"], "name": f["name"], "from": std::path::Path::new(f["path"].as_str().unwrap_or("")).parent().map(|p| p.to_string_lossy().to_string()), "size": f["size"], "video": autoheal_core::trash::is_video(f["name"].as_str().unwrap_or(""))})).collect();
        (out.status, out.summary) = ("needs_user".into(), q.clone());
        out.needs_user = Some(json!({"kind": CHOICE, "prompt": q, "files": shown, "copied": true, "offer": {"files": files, "copied": true}}));
        return Some(out);
    }
    let r = m.call(TRASH, &json!({"paths": paths, "agreed": true}));
    // The line the chat shows, never the paths.
    out.trace.push(json!({"tool": TRASH, "count": picked.len(), "result": {"outcome": r["outcome"], "summary": r["summary"], "journal_id": r["journal_id"]}}));
    if r["outcome"] != "applied" {
        (out.status, out.summary) = ("failed".into(), r["summary"].as_str().unwrap_or("Autoheal could not move those files to the Trash.").into());
        return Some(out);
    }
    (out.status, out.summary) = ("fixed".into(), r["summary"].as_str().unwrap_or("").into());
    // The space comes free only when the user empties the Trash: their own act, said under "Still slow?".
    out.tips = vec![if os == Os::Windows { "Empty the Recycle Bin to free the space." } else { "Empty the Trash to free the space." }.into()];
    out.applied.push(json!({"tool": TRASH, "args": {"count": picked.len()}}));
    Some(out)
}

/// What moved, for "What Autoheal changed": one file by its name, several by count and size.
pub fn moved(os: Os, names: &[String], bytes: u64) -> String {
    match (names, os == Os::Windows) {
        ([name], false) => format!("Moved {name} to the Trash."),
        ([name], true) => format!("Moved {name} to the Recycle Bin."),
        (_, false) => format!("Moved {} files ({}) to the Trash.", names.len(), size(bytes)),
        (_, true) => format!("Moved {} files ({}) to the Recycle Bin.", names.len(), size(bytes)),
    }
}

/// The real computer's `find_large_files` / `trash_files`, for the person the service runs this conversation for
/// (`autoheal_core::RUN_USER`). Moves are journaled in the run's journal `j` and listed in `actions` (Undo).
pub fn os_call(os: Os, name: &str, args: &Value, j: &mut Journal, actions: &mut Vec<Action>) -> Value {
    use autoheal_core::trash;
    let Some(sid) = autoheal_core::run_user() else {
        return json!({"error": "This works only through the Autoheal app."});
    };
    let paths: Vec<std::path::PathBuf> = args["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).map(std::path::PathBuf::from).collect();
    if name == FIND {
        return match trash::scan(&sid, &autoheal_core::CANCEL) {
            Ok(mut s) => {
                s["destinations"] = json!(trash::destinations(&sid));
                reply(os, &s, false)
            }
            Err(e) => json!({"error": e}),
        };
    }
    if args["agreed"] != true {
        return match trash::checked(&sid, &paths) {
            Ok(mut s) => {
                s["destinations"] = json!(trash::destinations(&sid));
                reply(os, &s, true)
            }
            Err(e) => json!({"outcome": "failed", "summary": e}),
        };
    }
    if let Some(d) = args["copy_to"].as_str() {
        return match trash::copy_for(&sid, &paths, std::path::Path::new(d)) {
            Ok(n) => json!({"outcome": "copied", "bytes": n, "count": paths.len()}),
            Err(e) => json!({"outcome": "failed", "summary": e}),
        };
    }
    match trash::to_trash(&sid, &paths, j) {
        Ok((moved, jid)) => {
            let names: Vec<String> = moved.iter().filter_map(|(p, _)| p.file_name().map(|n| n.to_string_lossy().to_string())).collect();
            let bytes = moved.iter().map(|m| m.1).sum();
            let line = self::moved(os, &names, bytes);
            actions.push(Action { fix: TRASH.into(), status: ActionStatus::Applied, journal_id: Some(jid), summary: line.clone() });
            let left = paths.len() - moved.len();
            json!({"outcome": "applied", "summary": line, "moved": moved.len(), "left": left})
        }
        Err(e) => json!({"outcome": "failed", "summary": e}),
    }
}

/// A scenario's `find_large_files` (the simulator): a scan as the real one returns it.
pub fn sim_call(os: Os, name: &str, scan: Option<&Value>, args: &Value, change: &mut dyn FnMut(&str, &str)) -> Value {
    let scan = scan.cloned().unwrap_or_else(|| json!({"free": 200u64 << 30, "size": 256u64 << 30, "nearly_full": false, "files": []}));
    let files = scan["files"].as_array().cloned().unwrap_or_default();
    let paths: Vec<&str> = args["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if name == FIND {
        return reply(os, &scan, false);
    }
    let named: Vec<Value> = files.iter().filter(|f| f["path"].as_str().is_some_and(|p| paths.contains(&p))).cloned().collect();
    if named.len() != paths.len() || paths.is_empty() {
        return json!({"outcome": "failed", "summary": "That file is no longer there."});
    }
    if args["agreed"] != true {
        let mut s = scan.clone();
        s["files"] = json!(named);
        return reply(os, &s, true);
    }
    let bytes: u64 = named.iter().filter_map(|f| f["size"].as_u64()).sum();
    if let Some(d) = args["copy_to"].as_str() {
        change("copy_files", &format!("{} to {d}", paths.join(", ")));
        return json!({"outcome": "copied", "bytes": bytes, "count": named.len()});
    }
    change(TRASH, &paths.join(", "));
    let names: Vec<String> = named.iter().filter_map(|f| f["name"].as_str().map(String::from)).collect();
    json!({"outcome": "applied", "summary": moved(os, &names, bytes), "moved": named.len(), "journal_id": "sim#trash"})
}

/// Words of a sentence that ask to delete files ("permanently delete the large videos"): never the model's own
/// question (`ask_user`), always the card.
pub fn asks_to_delete(s: &str) -> bool {
    static RE: std::sync::LazyLock<[regex::Regex; 2]> = std::sync::LazyLock::new(|| {
        [
            regex::Regex::new(r"(?i)\b(delet\w*|remov\w*|eras\w*|permanently|cancell\w*|elimin\w*|lösch\w*|entfern\w*|удал\w*|стер\w*)").expect("valid"),
            regex::Regex::new(r"(?i)\b(files?|videos?|photos?|pictures?|recordings?|clips?|movies?|documents?|downloads?|music|songs?|file|filmat\w*|registrazion\w*|foto|documenti|dateien?|aufnahmen?|bilder|dokumente?|файл\w*|видео|фото\w*|запис\w*|документ\w*)\b").expect("valid"),
        ]
    });
    RE.iter().all(|r| r.is_match(s))
}

/// An earlier answer was the card or its result (`reply`, `answer`): asked once per conversation.
pub fn was_card(summary: &str) -> bool {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"free of .*(Trash|Recycle Bin)\?$|^Copied .*(Trash|Recycle Bin)\?$|^Moved .* to the (Trash|Recycle Bin)\.|^Autoheal left your files as they are\.$").expect("valid"));
    RE.is_match(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(free_gb: u64) -> Value {
        json!({"free": free_gb << 30, "size": 256u64 << 30, "nearly_full": autoheal_core::trash::nearly_full(free_gb << 30, 256 << 30),
            "files": [{"path": "/Users/anna/Documents/Clip 1.mov", "name": "Clip 1.mov", "from": "/Users/anna/Documents", "size": 12_455_000_000u64, "when": "2026-10-01T10:00:00Z", "video": true},
                      {"path": "/Users/anna/Downloads/setup.dmg", "name": "setup.dmg", "from": "/Users/anna/Downloads", "size": 900u64 << 20, "when": "2026-11-01T10:00:00Z", "video": false}]})
    }

    #[test]
    fn card_only_for_a_nearly_full_disk_unless_the_user_named_the_files() {
        let r = reply(Os::MacOs, &scan(4), false);
        let n = &r["needs_user"];
        assert_eq!((n["kind"].as_str(), n["prompt"].as_str()), (Some(CHOICE), Some("Only 4 GB free of 256 GB. Move some of these to the Trash?")));
        assert_eq!((n["files"][0]["id"].as_str(), n["files"][0]["path"].is_null(), n["offer"]["files"][1]["path"].as_str()), (Some("f1"), true, Some("/Users/anna/Downloads/setup.dmg")));
        assert!(reply(Os::Windows, &scan(4), false)["summary"].as_str().unwrap().ends_with("Recycle Bin?"));
        let plenty = reply(Os::MacOs, &scan(120), false);
        assert!(plenty["needs_user"].is_null() && plenty["note"].as_str().unwrap().contains("does not make the computer faster") && plenty["free"] == "120 GB");
        assert_eq!(reply(Os::MacOs, &scan(120), true)["summary"], "120 GB free of 256 GB. Move these to the Trash?");
    }

    #[test]
    fn answers_are_the_buttons_only() {
        assert_eq!(parse("trash:f1,f3"), Some(("trash", vec!["f1", "f3"], None)));
        assert_eq!(parse("copy:f2|/Volumes/USB: 1"), Some(("copy", vec!["f2"], Some("/Volumes/USB: 1"))));
        assert_eq!(parse("keep"), Some(("keep", vec![], None)));
        for no in ["yes", "trash:", "copy:f1", "delete them all", "rm:f1"] {
            assert_eq!(parse(no), None, "{no}");
        }
        assert!(asks_to_delete("May I permanently delete the large video files?") && asks_to_delete("Posso eliminare i video?") && !asks_to_delete("Remove the saved network?"));
        assert!(was_card("Only 4 GB free of 256 GB. Move some of these to the Trash?") && was_card("Autoheal left your files as they are.") && !was_card("Restore a copy?"));
    }

    #[test]
    fn trash_copy_and_keep_through_the_simulator() {
        let s: crate::sim::Scenario = serde_json::from_value(json!({"id": "t", "os": "macos", "rules": {}, "tools": {FIND: scan(4)}})).unwrap();
        let mut m = crate::sim::Sim::new(s, None);
        let r = m.call(FIND, &json!({}));
        let kept = r["needs_user"]["offer"].clone();
        let keep = answer(&mut m, Some(&kept), "keep").unwrap();
        assert_eq!((keep.status.as_str(), m.actions.len()), ("healthy", 0));
        assert!(answer(&mut m, Some(&kept), "yes please").is_none());
        assert_eq!(answer(&mut m, Some(&kept), "trash:f9").unwrap().status, "failed");
        let copy = answer(&mut m, Some(&kept), "copy:f1,f2|/Volumes/USB").unwrap();
        let n = copy.needs_user.clone().unwrap();
        assert_eq!((copy.status.as_str(), n["copied"].as_bool(), n["prompt"].as_str()), ("needs_user", Some(true), Some("Copied 2 files (12 GB) to USB. Move the originals to the Trash?")));
        let done = answer(&mut m, Some(&n["offer"]), "trash:f1").unwrap();
        assert_eq!((done.status.as_str(), done.summary.as_str()), ("fixed", "Moved Clip 1.mov to the Trash."));
        assert_eq!(done.tips, ["Empty the Trash to free the space."]);
        assert_eq!(m.actions, ["copy_files /Users/anna/Documents/Clip 1.mov, /Users/anna/Downloads/setup.dmg to /Volumes/USB", "trash_files /Users/anna/Documents/Clip 1.mov"]);
    }
}
