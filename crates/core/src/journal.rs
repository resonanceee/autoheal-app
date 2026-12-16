//! Undo journal. Each fix records how to undo itself *before* it changes
//! anything; the file is rewritten on every change so a crash mid-fix still
//! leaves a usable record for `autoheal rollback`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Undo {
    /// PowerShell script that restores the previous state.
    Ps { script: String },
    /// Restore a WLAN profile from its XML (key stays DPAPI-encrypted), or delete it when `xml` is None.
    WlanProfile { iface: String, name: String, xml: Option<String> },
    /// Copy `backup` over `path`.
    File { path: String, backup: String },
    /// Set the software radio of a WLAN interface.
    Radio { iface: String, on: bool },
    /// Set mute and volume (0..1) of a Core Audio endpoint.
    Audio { endpoint: String, muted: bool, volume: f32 },
    /// Install exactly this driver (INF file name + DriverVer version) from the driver store on one device (Windows).
    Driver { device: String, inf: String, version: String },
    /// Put a browser's site permissions back (`saved`: the values unblocking removed), only while `exe` is not running.
    Browser { exe: String, saved: crate::browsers::Saved },
    /// Programs run in order to restore the previous state, each as argv with no shell (Linux, macOS).
    Exec { cmds: Vec<Vec<String>> },
    /// Delete a file Autoheal made for a user (a recovered copy), as that user (`user`: their SID; Windows).
    UserFile { user: String, path: String },
    /// Delete a folder Autoheal copied for a user: exactly these `files` and `dirs` (relative to `path`), then `path`
    /// when empty, as that user (Windows). Anything they added since stays.
    UserTree { user: String, path: String, files: Vec<String>, dirs: Vec<String> },
    /// Put back one control a `ui` act changed in a settings app (`restore`: the app, page, control and its state
    /// before, as `autoheal_a11y`'s driver takes it). Only the GUI in the user's session can do it: the service
    /// undoes these through it before the others (rollback with the GUI's bridge).
    Ui { restore: serde_json::Value },
    /// Put back files Autoheal moved to the user's Trash (Recycle Bin on Windows), as that user (`trash`).
    Trash { user: String, items: Vec<Trashed> },
}

/// One file in the Trash: where it was, where it is now and its Trash record (`.trashinfo` on Linux, `$I` on Windows).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Trashed {
    pub from: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    Pending,
    Applied,
    Failed,
    RolledBack,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub journal_id: String,
    pub fix: String,
    pub undo: Undo,
    pub status: EntryStatus,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Journal {
    pub run_id: String,
    pub entries: Vec<Entry>,
    #[serde(skip)]
    pub path: Option<PathBuf>,
}

impl Journal {
    pub fn new(run_id: &str, dir: Option<PathBuf>) -> Self {
        let path = dir.map(|d| d.join(format!("{}.json", crate::file_id(run_id))));
        Journal { run_id: run_id.into(), entries: vec![], path }
    }

    pub fn load(dir: PathBuf, run_id: &str) -> Result<Self, String> {
        let path = dir.join(format!("{}.json", crate::file_id(run_id)));
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut j: Journal = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        j.path = Some(path);
        Ok(j)
    }

    /// Records the undo (status pending) and persists it. Call before applying.
    pub fn record(&mut self, fix: &str, undo: Undo) -> Result<String, String> {
        let journal_id = format!("{}#{}", self.run_id, self.entries.len() + 1);
        self.entries.push(Entry { journal_id: journal_id.clone(), fix: fix.into(), undo, status: EntryStatus::Pending });
        self.save()?;
        Ok(journal_id)
    }

    pub fn mark(&mut self, journal_id: &str, status: EntryStatus) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.journal_id == journal_id) {
            e.status = status;
        }
        let _ = self.save();
    }

    fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("cannot write journal {}: {e}", path.display()))
    }

    /// Entries to undo, newest first. Pending ones are included: the change may have
    /// partially happened before a crash, and every undo is safe to re-apply.
    pub fn undoable(&self) -> Vec<Entry> {
        self.entries.iter().rev().filter(|e| matches!(e.status, EntryStatus::Applied | EntryStatus::Pending)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_persists_before_apply_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("autoheal-test-{}", std::process::id()));
        let mut j = Journal::new("2026-11-27T15:04:05Z-ab12", Some(dir.clone()));
        let id = j.record("reset_dns", Undo::Ps { script: "x".into() }).unwrap();
        assert_eq!(id, "2026-11-27T15:04:05Z-ab12#1");
        let on_disk = Journal::load(dir.clone(), "2026-11-27T15:04:05Z-ab12").unwrap();
        assert_eq!(on_disk.entries[0].status, EntryStatus::Pending);
        j.record("enable_location", Undo::Radio { iface: "g".into(), on: false }).unwrap();
        j.mark(&id, EntryStatus::RolledBack);
        let back = Journal::load(dir.clone(), "2026-11-27T15:04:05Z-ab12").unwrap();
        assert_eq!(back.undoable().len(), 1);
        assert_eq!(back.undoable()[0].fix, "enable_location");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
