//! Use detection on Windows: a real-time ETW session on Microsoft-Windows-DNS-Client, running only while the service
//! believes the computer is offline (`start` / `stop` from its watcher), so it costs nothing while online. Each failed
//! lookup (event 3008, emitted by dnsapi inside the asking process) by a browser in a user's session calls the
//! service back with the browser's name (`usedetect` decides). Only the event's process id and query status are
//! read; the name being looked up never is.

use crate::usedetect;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS};
use windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, OpenTraceW, PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, ProcessTrace, StartTraceW, TRACE_LEVEL_VERBOSE,
    WNODE_FLAG_TRACED_GUID,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{GUID, PCWSTR, PWSTR};

/// Microsoft-Windows-DNS-Client.
const DNS_CLIENT: GUID = GUID::from_u128(0x1c95126e_7eea_49a9_a3fe_a378b03ddb4d);
/// "Query completed": QueryName, QueryType, QueryOptions, QueryStatus, QueryResults (checked on 26200).
const COMPLETED: u16 = 3008;
/// Lab builds use their own session, so a lab service never stops the installed service's.
const NAME: &str = if cfg!(feature = "lab") { "AutohealUseDetectLab" } else { "AutohealUseDetect" };

static RUNNING: AtomicBool = AtomicBool::new(false);
static ON_ATTEMPT: Mutex<Option<fn(&'static str)>> = Mutex::new(None);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// EVENT_TRACE_PROPERTIES with room after it for the session name, as StartTraceW and ControlTraceW want it.
#[repr(C)]
struct Props {
    p: EVENT_TRACE_PROPERTIES,
    name: [u16; 64],
}

fn props() -> Box<Props> {
    // SAFETY: plain data; all-zero is a valid EVENT_TRACE_PROPERTIES.
    let mut b: Box<Props> = Box::new(unsafe { std::mem::zeroed() });
    b.p.Wnode.BufferSize = size_of::<Props>() as u32;
    b.p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    b.p.Wnode.ClientContext = 1; // QueryPerformanceCounter timestamps
    b.p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
    b.p.FlushTimer = 1; // seconds: at a few events a minute a buffer never fills, and 0 means "deliver when full"
    b.p.LoggerNameOffset = std::mem::offset_of!(Props, name) as u32;
    b
}

/// Starts watching (idempotent); `on_attempt` gets the browser's name for every failed lookup until `stop`.
pub fn start(on_attempt: fn(&'static str)) {
    *ON_ATTEMPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_attempt);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let _ = run();
        RUNNING.store(false, Ordering::SeqCst);
    });
}

/// Ends the session; the watching thread then returns. A no-op when not running.
pub fn stop() {
    if RUNNING.load(Ordering::SeqCst) {
        stop_session();
    }
}

pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

fn stop_session() {
    let name = wide(NAME);
    let mut p = props();
    // SAFETY: `p` is a correctly sized properties buffer; the name is NUL-terminated.
    unsafe {
        let _ = ControlTraceW(CONTROLTRACE_HANDLE::default(), PCWSTR(name.as_ptr()), &mut p.p, EVENT_TRACE_CONTROL_STOP);
    }
}

/// Session, provider, consumer; blocks in ProcessTrace until `stop`. Err: the Win32 error of the step that failed.
fn run() -> Result<(), u32> {
    let name = wide(NAME);
    let mut h = CONTROLTRACE_HANDLE::default();
    let mut p = props();
    // SAFETY: as in stop_session; `h` receives the session handle.
    let mut e = unsafe { StartTraceW(&mut h, PCWSTR(name.as_ptr()), &mut p.p) };
    if e == ERROR_ALREADY_EXISTS {
        stop_session(); // left over by a service that didn't stop cleanly
        p = props();
        e = unsafe { StartTraceW(&mut h, PCWSTR(name.as_ptr()), &mut p.p) };
    }
    if e != ERROR_SUCCESS {
        return Err(e.0);
    }
    // All keywords at verbose level: the DNS client writes a handful of events per lookup, and only while offline.
    let e = unsafe { EnableTraceEx2(h, &DNS_CLIENT, EVENT_CONTROL_CODE_ENABLE_PROVIDER.0, TRACE_LEVEL_VERBOSE as u8, u64::MAX, 0, 0, None) };
    if e != ERROR_SUCCESS {
        stop_session();
        return Err(e.0);
    }
    let mut log = EVENT_TRACE_LOGFILEW::default();
    log.LoggerName = PWSTR(name.as_ptr() as *mut u16);
    log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    log.Anonymous2.EventRecordCallback = Some(on_event);
    // SAFETY: `log` and `name` outlive the trace, which is closed below.
    let t = unsafe { OpenTraceW(&mut log) };
    if t.Value == u64::MAX {
        stop_session();
        return Err(u32::MAX);
    }
    unsafe {
        let _ = ProcessTrace(&[t], None, None);
        let _ = CloseTrace(t);
    }
    Ok(())
}

unsafe extern "system" fn on_event(r: *mut EVENT_RECORD) {
    // SAFETY: ETW passes a valid record for the duration of the call.
    let Some(r) = (unsafe { r.as_ref() }) else { return };
    let h = &r.EventHeader;
    if h.ProviderId != DNS_CLIENT || h.EventDescriptor.Id != COMPLETED || r.UserData.is_null() {
        return;
    }
    // SAFETY: UserData points at UserDataLength bytes.
    let data = unsafe { std::slice::from_raw_parts(r.UserData as *const u8, r.UserDataLength as usize) };
    if !usedetect::completed_status(data).is_some_and(usedetect::lookup_failed) {
        return;
    }
    let Some(browser) = attempt(h.ProcessId) else { return };
    if let Some(f) = *ON_ATTEMPT.lock().unwrap_or_else(|e| e.into_inner()) {
        f(browser);
    }
}

fn attempt(pid: u32) -> Option<&'static str> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session) }.ok()?;
    if session == 0 {
        return None;
    }
    usedetect::is_attempt(session, &image(pid)?)
}

fn image(pid: u32) -> Option<String> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    let r = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) };
    unsafe {
        let _ = CloseHandle(h);
    }
    r.ok()?;
    Some(String::from_utf16_lossy(&buf[..n as usize]))
}
