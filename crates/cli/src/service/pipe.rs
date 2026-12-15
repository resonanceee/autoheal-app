//! Windows transport: the named pipe `\\.\pipe\autoheal` (one instance per connection), the caller's identity from
//! impersonation, and the service control manager (`service run|install|uninstall`).

use super::{Caller, MAX_INSTANCES, MAX_REQUEST};
use autoheal_core::win::dispatch as rules;
use autoheal_core::win::{exe, ps, q};
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, ImpersonateNamedPipeClient, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
use windows::Win32::System::Services::*;
use windows::core::{PCWSTR, PWSTR};

/// One pipe connection.
pub type Conn = File;

pub const PIPE: &str = r"\\.\pipe\autoheal";

/// Lab builds only: `AUTOHEAL_PIPE=<name>` serves and asks `\\.\pipe\<name>`, so a console run of a dev build can be
/// tested next to the installed service. Shipped builds always use `PIPE`.
fn pipe() -> String {
    #[cfg(feature = "lab")]
    if let Some(n) = std::env::var("AUTOHEAL_PIPE").ok().filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) {
        return format!(r"\\.\pipe\{n}");
    }
    PIPE.into()
}
const NAME: &str = "autoheal";
/// Owner/Administrators/SYSTEM full; interactive users read/write so the GUI works without elevation.
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

/// False once the client end is closed (PeekNamedPipe fails with ERROR_BROKEN_PIPE).
pub fn connected(pipe: &File) -> bool {
    unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, None, None) }.is_ok()
}

/// The request line (without the newline), or None when the client goes away, sends too much or is too slow.
/// Never blocks: it only reads what PeekNamedPipe says is waiting, so the deadline holds on this synchronous handle.
pub fn read_request(pipe: &File, deadline: Duration) -> Option<String> {
    let end = Instant::now() + deadline;
    let mut buf = Vec::new();
    while Instant::now() < end && buf.len() < MAX_REQUEST {
        let mut avail = 0u32;
        unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, Some(&mut avail), None) }.ok()?;
        if avail == 0 {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let mut chunk = vec![0; (avail as usize).min(MAX_REQUEST - buf.len())];
        let n = (&*pipe).read(&mut chunk).ok()?;
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            buf.truncate(i);
            return String::from_utf8(buf).ok();
        }
    }
    None
}

/// The pipe client's identity, from impersonating it (needs a request read first). None when it can't be known
/// (an anonymous client): such a request is refused.
pub fn caller(pipe: &File) -> Option<Caller> {
    unsafe { ImpersonateNamedPipeClient(HANDLE(pipe.as_raw_handle())) }.ok()?;
    let c = thread_caller();
    // A thread left impersonating would run the next steps with the client's identity: never continue then.
    if unsafe { RevertToSelf() }.is_err() {
        std::process::abort();
    }
    c
}

/// SID and elevation of the token this thread is impersonating.
fn thread_caller() -> Option<Caller> {
    let mut h = HANDLE::default();
    // OpenAsSelf: a client connected at SecurityIdentification level can't open its token otherwise.
    unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut h) }.ok()?;
    let token = unsafe { OwnedHandle::from_raw_handle(h.0) };
    let mut buf = [0u64; 64]; // TOKEN_USER + the SID (at most 68 bytes), aligned
    let mut len = 0;
    unsafe { GetTokenInformation(HANDLE(token.as_raw_handle()), TokenUser, Some(buf.as_mut_ptr().cast()), size_of_val(&buf) as u32, &mut len) }.ok()?;
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    let mut s = windows::core::PWSTR::null();
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut s) }.ok()?;
    let sid = unsafe { s.to_string() };
    unsafe { LocalFree(Some(HLOCAL(s.0.cast()))) };
    let mut admins = [0u64; 9]; // SECURITY_MAX_SID_SIZE = 68 bytes
    let mut n = size_of_val(&admins) as u32;
    unsafe { CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(PSID(admins.as_mut_ptr().cast())), &mut n) }.ok()?;
    let mut admin = windows::core::BOOL(0);
    // The token itself, not None: None reopens the thread token without OpenAsSelf, which fails for a client at
    // SecurityIdentification level (the GUI's tokio client). A deny-only (UAC-filtered) Administrators SID counts as no.
    unsafe { CheckTokenMembership(Some(HANDLE(token.as_raw_handle())), PSID(admins.as_mut_ptr().cast()), &mut admin) }.ok()?;
    Some(Caller { sid: sid.ok()?, admin: admin.as_bool() })
}

/// CLI side: opens the pipe, waiting a moment while every instance is busy.
pub fn connect() -> Result<File, String> {
    let mut tries = 0;
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(pipe()) {
            Err(e) if e.raw_os_error() == Some(231) && tries < 40 => tries += 1, // ERROR_PIPE_BUSY
            Err(_) => return Err("The Autoheal service is not running. Install it with `autoheal service install`, or run as administrator with --local.".into()),
            Ok(p) => return Ok(p),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// After the last reply: FlushFileBuffers waits until the client has read it all before the pipe closes.
pub fn flush(pipe: &File) {
    let _ = pipe.sync_all();
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Accepts clients forever, one thread each.
pub fn serve() -> Result<(), String> {
    let pipe_name = pipe();
    std::thread::spawn(super::watch_events);
    // A dev run beside the installed service (lab `AUTOHEAL_PIPE`) leaves the background repairs and checks to it.
    if pipe_name == PIPE {
        std::thread::spawn(super::watch);
        std::thread::spawn(super::quick_rounds);
        std::thread::spawn(super::auto_brightness);
        std::thread::spawn(super::links);
    } else if cfg!(feature = "lab") && std::env::var_os("AUTOHEAL_LAB_WATCH").is_some() {
        // Lab: the watcher on a dev pipe, to test use detection (`use-offline` in LAB_LOCK).
        std::thread::spawn(super::watch);
    }
    if pipe_name != PIPE && cfg!(feature = "lab") && std::env::var_os("AUTOHEAL_LAB_ROUNDS").is_some() {
        // Lab: quick rounds and automatic brightening on a dev pipe, for a GUI started with the same AUTOHEAL_PIPE.
        std::thread::spawn(super::quick_rounds);
        std::thread::spawn(super::auto_brightness);
    }
    let sddl = wide(PIPE_SDDL);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None) }.map_err(|e| e.to_string())?;
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
    let name = wide(&pipe_name);
    // The first instance must be ours: refuses to start if another process already squats the name.
    let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE;
    loop {
        // At MAX_INSTANCES open connections this fails and new clients wait (ERROR_PIPE_BUSY) until one closes.
        let h = unsafe { CreateNamedPipeW(PCWSTR(name.as_ptr()), flags, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, MAX_INSTANCES as u32, 65536, 65536, 0, Some(&sa)) };
        if h.is_invalid() {
            if flags != PIPE_ACCESS_DUPLEX {
                return Err(format!("Another program already owns {pipe_name}."));
            }
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        flags = PIPE_ACCESS_DUPLEX;
        let pipe = unsafe { File::from_raw_handle(h.0) };
        match unsafe { ConnectNamedPipe(h, None) } {
            Err(e) if e.code() != ERROR_PIPE_CONNECTED.to_hresult() => continue, // drops (closes) the instance
            _ => {
                std::thread::spawn(move || super::client(pipe));
            }
        }
    }
}

static STATUS: AtomicIsize = AtomicIsize::new(0);

fn set_state(state: SERVICE_STATUS_CURRENT_STATE) {
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        ..Default::default()
    };
    let _ = unsafe { SetServiceStatus(SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as _), &st) };
}

unsafe extern "system" fn handler(ctrl: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    if ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN {
        // Fixes journal before they act, so stopping mid-fix still leaves a usable undo record.
        set_state(SERVICE_STOPPED);
        std::process::exit(0);
    }
    0 // NO_ERROR (also answers SERVICE_CONTROL_INTERROGATE)
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let name = wide(NAME);
    let Ok(h) = (unsafe { RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(handler), None) }) else { return };
    STATUS.store(h.0 as isize, Ordering::SeqCst);
    // Not serving beats serving from a data dir someone else may control (the watcher would use it too).
    if rules::secure_data_dir().is_ok() {
        set_state(SERVICE_RUNNING);
        let _ = serve();
    }
    set_state(SERVICE_STOPPED);
}

/// `autoheal service run`: under the SCM, run as the service; from a console, serve the pipe in the foreground (debugging).
pub fn run_service() -> Result<(), String> {
    let mut name = wide(NAME);
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) }, SERVICE_TABLE_ENTRYW::default()];
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => Ok(()),
        // ERROR_FAILED_SERVICE_CONTROLLER_CONNECT: started from a console, not by the SCM.
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_FAILED_SERVICE_CONTROLLER_CONNECT.to_hresult() => serve(),
        Err(e) => Err(e.to_string()),
    }
}

/// Copies this exe into the protected data dir (a SYSTEM service must not run a user-writable file) and registers it.
pub fn install() -> Result<Value, String> {
    let _ = ps(&format!("Stop-Service {NAME} -EA SilentlyContinue"));
    rules::secure_data_dir()?;
    let bin = autoheal_core::data_dir().join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let target = bin.join("autoheal.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    // The stopped service's process can hold its exe for a moment after Stop-Service returns.
    let mut tries = 0;
    while me != target {
        match std::fs::copy(&me, &target) {
            Ok(_) => break,
            Err(e) if tries == 20 => return Err(format!("copy to {}: {e}", target.display())),
            Err(_) => tries += 1,
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let path = q(&format!("\"{}\" service run", target.display()));
    ps(&format!(
        "if (-not (Get-Service {NAME} -EA SilentlyContinue)) {{ New-Service -Name {NAME} -DisplayName 'Autoheal' -Description 'Finds and fixes internet problems.' -BinaryPathName {path} -StartupType Automatic | Out-Null }}
Start-Service {NAME}"
    ))?;
    Ok(json!({"status": "installed", "summary": "Autoheal is installed and running.", "exe": target}))
}

pub fn uninstall() -> Result<Value, String> {
    // A service stopped mid-fix skips the `finally` that unregisters fixes::as_user's one-shot task.
    let _ = ps(&format!("Stop-Service {NAME} -EA SilentlyContinue; Get-ScheduledTask -TaskPath '\\' -EA SilentlyContinue | ? TaskName -like 'autoheal-settings*' | Unregister-ScheduledTask -Confirm:$false -EA SilentlyContinue"));
    match exe("sc.exe", &["delete", NAME]) {
        0 | 1060 => Ok(json!({"status": "uninstalled", "summary": "Autoheal's background service was removed."})), // 1060: not installed
        code => Err(format!("Could not remove the service (sc.exe exit {code}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::{BufRead, BufReader, Write};

    /// A connected server/client pair on a private pipe name (not the service's).
    fn pipe_pair(tag: &str) -> (File, File) {
        pipe_pair_qos(tag, None)
    }

    /// `qos`: the client's SECURITY_SQOS flags (None: the default, impersonation level).
    fn pipe_pair_qos(tag: &str, qos: Option<u32>) -> (File, File) {
        use std::os::windows::fs::OpenOptionsExt;
        let name = format!(r"\\.\pipe\autoheal-test-{tag}-{}", std::process::id());
        let w = wide(&name);
        let h = unsafe { CreateNamedPipeW(PCWSTR(w.as_ptr()), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 65536, 65536, 0, None) };
        assert!(!h.is_invalid());
        let mut o = std::fs::OpenOptions::new();
        o.read(true).write(true);
        if let Some(f) = qos {
            o.security_qos_flags(f);
        }
        let client = o.open(&name).unwrap();
        let _ = unsafe { ConnectNamedPipe(h, None) }; // ERROR_PIPE_CONNECTED: the client is already there
        (unsafe { File::from_raw_handle(h.0) }, client)
    }

    #[test]
    fn silent_or_slow_clients_are_dropped() {
        let (server, mut client) = pipe_pair("slow");
        let t = Instant::now();
        assert_eq!(read_request(&server, Duration::from_millis(300)), None, "connected, never sends");
        assert!(t.elapsed() < Duration::from_secs(2));
        client.write_all(br#"{"id":1,"#).unwrap();
        assert_eq!(read_request(&server, Duration::from_millis(300)), None, "half a line, then silence");
        client.write_all(b"\"method\":\"x\"}\n").unwrap();
        assert_eq!(read_request(&server, Duration::from_secs(2)).as_deref(), Some(r#""method":"x"}"#), "the rest of the line arrives later");
        drop(client);
        assert_eq!(read_request(&server, Duration::from_secs(2)), None, "client gone");
    }

    #[test]
    fn requests_are_answered_for_an_identified_caller() {
        let _turn = super::super::RUN_USER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (server, mut client) = pipe_pair("caller");
        let t = std::thread::spawn(move || super::super::client(server));
        client.write_all(b"{\"id\":7,\"method\":\"nope\"}\n").unwrap();
        let mut line = String::new();
        BufReader::new(&client).read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), json!({"id": 7, "error": "unknown method nope"}));
        t.join().unwrap();
        assert!(autoheal_core::run_user().is_some_and(|s| s.starts_with("S-1-5-")), "the run is recorded for the caller");
    }

    fn answer(tag: &str, qos: u32) -> Value {
        let (server, mut client) = pipe_pair_qos(tag, Some(qos));
        let t = std::thread::spawn(move || super::super::client(server));
        client.write_all(b"{\"id\":8,\"method\":\"nope\"}\n").unwrap();
        let mut line = String::new();
        BufReader::new(&client).read_line(&mut line).unwrap();
        t.join().unwrap();
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn identification_level_clients_are_identified_anonymous_ones_refused() {
        let _turn = super::super::RUN_USER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        // SECURITY_IDENTIFICATION (SecurityIdentification << 16): tokio's named-pipe client default, so the GUI's.
        assert_eq!(answer("ident", 1 << 16), json!({"id": 8, "error": "unknown method nope"}));
        // SECURITY_ANONYMOUS
        assert_eq!(answer("anon", 0), json!({"id": 8, "error": "Autoheal could not tell which user is asking."}));
    }
}
