//! Rules request handling shared by the CLI (`--local`) and the service (`autoheal` crate, `service.rs`), which
//! serves it on `\\.\pipe\autoheal` and owns the one-run-at-a-time lock. No lock here on purpose: the agent calls
//! `dispatch` for a category's rules from inside a run the service already holds the lock for.

use super::exe;
use crate::engine::Progress;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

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
        "diagnose" | "fix" if category == crate::health::CATEGORY => {}
        "diagnose" | "fix" if category != "internet" && !super::categories::CATEGORIES.contains(&category) => {
            return to_json(crate::failed_report(
                category,
                "Autoheal can only fix internet, WiFi, sound, printer, slow-computer, touchpad or mouse, Bluetooth, driver, camera, screen, keyboard and battery problems so far. Restarting the computer often helps with other problems.",
            ));
        }
        "diagnose" | "fix" | "rollback" | "vault_drivers" => {}
        _ => return Err(format!("unknown method {method}")),
    }
    secure_data_dir()?;
    match method {
        "diagnose" | "fix" if category == crate::health::CATEGORY => {
            let r = super::health::run(method == "fix", answers);
            let _ = crate::save_report(&reports, &r);
            to_json(r)
        }
        "diagnose" | "fix" if category != "internet" => {
            to_json(super::categories::run(category, method == "fix", answers, progress).ok_or("unknown category")?)
        }
        "diagnose" => to_json(super::run(false, iface, answers, progress)),
        "fix" => to_json(super::run(true, iface, answers, progress)),
        "rollback" => to_json(super::rollback(p["run_id"].as_str().ok_or("run_id missing")?)?),
        _ => Ok(super::vault_drivers(iface)),
    }
}

/// Undo scripts in the journal run as SYSTEM, so only SYSTEM and Administrators may write
/// there (ProgramData lets ordinary users create files in subfolders by default).
pub fn secure_data_dir() -> Result<(), String> {
    let d = crate::data_dir();
    // Any user may create C:\ProgramData\Autoheal before Autoheal does and fill it (a journal whose undo runs as
    // SYSTEM, a powershell.exe beside the service exe, drivers, WiFi profiles), or make it a junction. Resetting
    // the ACL later keeps that content and open handles, so a folder we didn't create is moved out of the way
    // (renaming a junction renames the link; nothing is deleted in case an admin just changed the owner).
    if d.symlink_metadata().is_ok() && !trusted_dir(&d) {
        let aside = d.with_file_name(format!("Autoheal.untrusted-{}", crate::file_id(&crate::new_run_id())));
        std::fs::rename(&d, &aside).map_err(|e| format!("{} was not created by Autoheal and could not be moved aside: {e}", d.display()))?;
    }
    if d.symlink_metadata().is_err() {
        if let Some(p) = d.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        create_protected_dir(&d)?; // fails if someone raced us to the name; the next call removes theirs
    }
    let d = d.to_string_lossy().to_string();
    // SIDs, not names: account names are localized. Owner first, so nobody else keeps implicit WRITE_DAC.
    exe("icacls.exe", &[&d, "/setowner", "*S-1-5-32-544", "/T", "/C", "/Q"]);
    // Root: drop every explicit ACE, then inheritance, then grant SYSTEM + Administrators only.
    let a = exe("icacls.exe", &[&d, "/reset", "/Q"]);
    let b = exe("icacls.exe", &[&d, "/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "/Q"]);
    // Children inherit only the root's ACL. Best effort: fails harmlessly on an empty directory.
    exe("icacls.exe", &[&format!(r"{d}\*"), "/reset", "/T", "/C", "/Q"]);
    if a != 0 || b != 0 {
        return Err(format!("Could not protect {d} (icacls exit {a}/{b})."));
    }
    Ok(())
}

/// A real directory (not a junction or link) owned by SYSTEM or Administrators. Checked on one handle opened on the
/// reparse point itself, so it can't be swapped between the checks.
fn trusted_dir(d: &std::path::Path) -> bool {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows::Win32::Security::{IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinBuiltinAdministratorsSid, WinLocalSystemSid};
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL};
    let Ok(f) = std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(d)
    else {
        return false;
    };
    if !f.metadata().is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0) {
        return false;
    }
    let (mut owner, mut sd) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
    if unsafe { GetSecurityInfo(HANDLE(f.as_raw_handle()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut owner), None, None, None, Some(&mut sd)) } != ERROR_SUCCESS {
        return false;
    }
    let ok = unsafe { IsWellKnownSid(owner, WinLocalSystemSid).as_bool() || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool() };
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    ok
}

/// Creates `d` with SYSTEM + Administrators full control and no inherited ACEs, in one call: no window in which
/// ProgramData's "Users may create" ACE applies to it.
fn create_protected_dir(d: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::CreateDirectoryW;
    use windows::core::{PCWSTR, w};
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), SDDL_REVISION_1, &mut sd, None) }.map_err(|e| e.to_string())?;
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
    let path: Vec<u16> = d.as_os_str().encode_wide().chain(Some(0)).collect();
    let r = unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&sa)) };
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    r.map_err(|e| format!("{}: {e}", d.display()))
}

pub fn online() -> bool {
    use std::net::ToSocketAddrs;
    (super::probes::PROBE_HOST, 80)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .is_some_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_admin_owned_real_dirs_are_trusted() {
        let win = super::super::sys32("").parent().unwrap().to_path_buf(); // owned by TrustedInstaller
        assert!(!super::trusted_dir(&win));
        assert!(!super::trusted_dir(&super::super::sys32("cmd.exe")), "a file is not a directory");
        assert!(!super::trusted_dir(std::path::Path::new(r"C:\no\such\dir")));
    }
}
