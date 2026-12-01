//! Rules request handling for the CLI (`--local`); same methods and results as the Windows dispatch.
//! Diagnose works as any user (some checks say they need administrator); fix and rollback need root.

use crate::engine::Progress;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

pub fn dispatch(method: &str, p: &Value, progress: Progress) -> Result<Value, String> {
    let iface = p["iface"].as_str().map(String::from);
    let answers: HashMap<String, String> =
        p["answer"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
    let category = p["category"].as_str().unwrap_or("internet");
    let to_json = |r: crate::Report| serde_json::to_value(r).map_err(|e| e.to_string());
    let reports = crate::reports_dir();
    match method {
        "report" => {
            return match p["run_id"].as_str() {
                Some(id) => to_json(crate::load_report(&reports, id)?),
                None => Ok(json!(crate::history(&reports, 50, |_| true))),
            };
        }
        "diagnose" | "fix" if category != "internet" && category != crate::health::CATEGORY && !super::categories::CATEGORIES.contains(&category) => {
            return to_json(crate::failed_report(
                category,
                "Autoheal can only fix internet, WiFi, sound, printer, slow-computer, touchpad or mouse, Bluetooth, driver, camera, screen, keyboard and battery problems so far. Restarting the computer often helps with other problems.",
            ));
        }
        "diagnose" => {
            // Without root the report can't be saved in the system folder; the check itself still runs.
            let _ = secure_data_dir();
        }
        "fix" | "rollback" => {
            if !super::is_root() {
                return Err("Autoheal needs administrator rights to change settings: run it with sudo.".into());
            }
            secure_data_dir()?;
        }
        _ => return Err(format!("unknown method {method}")),
    }
    match method {
        "diagnose" | "fix" if category != "internet" => {
            to_json(super::categories::run(category, method == "fix", answers, progress).ok_or("unknown category")?)
        }
        "diagnose" => to_json(super::run_internet(false, iface, answers, progress)),
        "fix" => to_json(super::run_internet(true, iface, answers, progress)),
        _ => to_json(super::rollback(p["run_id"].as_str().ok_or("run_id missing")?)?),
    }
}

/// Journal undo records run as root, so only the owner may touch the data folder.
pub fn secure_data_dir() -> Result<(), String> {
    let d = crate::data_dir();
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let m = std::fs::metadata(&d).map_err(|e| e.to_string())?;
    if m.uid() != unsafe { libc::geteuid() } {
        return Err(format!("{} belongs to another user; refusing to use it.", d.display()));
    }
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("Could not protect {}: {e}", d.display()))
}
