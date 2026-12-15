//! Linux and macOS transport: the Unix socket `/run/autoheal/autoheal.sock` (macOS: `/var/run/autoheal/autoheal.sock`;
//! one connection per request, plus event connections, as on the Windows pipe), the caller's uid from SO_PEERCRED
//! (macOS: getpeereid), and the systemd unit (macOS: the launchd daemon) for `service run|install|uninstall`.

use super::{Caller, MAX_INSTANCES, MAX_REQUEST};
#[cfg(target_os = "linux")]
use autoheal_core::linux::{exec, is_root, secure_data_dir};
#[cfg(target_os = "macos")]
use autoheal_core::macos::{dispatch::secure_data_dir, is_root};
use serde_json::{Value, json};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// One socket connection.
pub type Conn = UnixStream;

/// The socket's directory, root-owned 0755, so no other user can put a socket there first. Linux: made by systemd
/// (`RuntimeDirectory=`); macOS: by the service at start (/var/run is emptied at boot), checked by `run_dir`.
#[cfg(target_os = "linux")]
const RUN_DIR: &str = "/run/autoheal";
#[cfg(target_os = "macos")]
const RUN_DIR: &str = "/var/run/autoheal";
pub const SOCKET_NAME: &str = "autoheal";

/// The socket. Lab builds only: `AUTOHEAL_PIPE=<name>` serves and asks `<RUN_DIR>/<name>.sock`, so a console run of a
/// dev build can be tested next to the installed service (as the Windows pipe name). Shipped builds always use the default.
pub fn socket() -> PathBuf {
    #[cfg(feature = "lab")]
    if let Some(n) = std::env::var("AUTOHEAL_PIPE").ok().filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) {
        return Path::new(RUN_DIR).join(format!("{n}.sock"));
    }
    Path::new(RUN_DIR).join(format!("{SOCKET_NAME}.sock"))
}

#[cfg(target_os = "linux")]
const UNIT: &str = "/etc/systemd/system/autoheal.service";
/// Root-owned copy of the exe the unit runs: a root service must not run a file another user can change.
#[cfg(target_os = "linux")]
const EXE: &str = "/usr/local/sbin/autoheal";
#[cfg(target_os = "linux")]
const UNIT_TEXT: &str = "[Unit]
Description=Autoheal: finds and fixes internet problems
After=network.target

[Service]
ExecStart=/usr/local/sbin/autoheal service run
Restart=on-failure
RuntimeDirectory=autoheal
RuntimeDirectoryMode=0755

[Install]
WantedBy=multi-user.target
";
/// A client that stops reading (a full socket buffer) is dropped instead of stalling the watcher's events.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// False once the client end is closed: a peek that finds the end of the stream (or an error other than "nothing
/// waiting"). Never blocks and never takes data.
pub fn connected(c: &Conn) -> bool {
    let mut b = 0u8;
    let n = unsafe { libc::recv(c.as_raw_fd(), (&raw mut b).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
    n > 0 || (n < 0 && matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EAGAIN | libc::EINTR)))
}

/// The request line (without the newline), or None when the client goes away, sends too much or is too slow.
pub fn read_request(c: &Conn, deadline: Duration) -> Option<String> {
    let end = Instant::now() + deadline;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while buf.len() < MAX_REQUEST {
        let left = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        c.set_read_timeout(Some(left)).ok()?;
        let n = (&*c).read(&mut chunk[..(MAX_REQUEST - buf.len()).min(4096)]).ok().filter(|&n| n > 0)?;
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            buf.truncate(i);
            return String::from_utf8(buf).ok();
        }
    }
    None
}

/// The client's uid as the kernel recorded it at connect (SO_PEERCRED). None if it can't be read: refused.
#[cfg(target_os = "linux")]
pub fn caller(c: &Conn) -> Option<Caller> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    let r = unsafe { libc::getsockopt(c.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
    (r == 0 && len as usize == size_of::<libc::ucred>()).then(|| who(cred.uid))
}

/// The client's effective uid as the kernel recorded it at connect (getpeereid(3), LOCAL_PEERCRED). None: refused.
#[cfg(target_os = "macos")]
pub fn caller(c: &Conn) -> Option<Caller> {
    let (mut uid, mut gid) = (0, 0);
    (unsafe { libc::getpeereid(c.as_raw_fd(), &mut uid, &mut gid) } == 0).then(|| who(uid))
}

/// A uid as the caller: history, undo and conversations per uid (where Windows uses the SID); root sees all.
fn who(uid: libc::uid_t) -> Caller {
    Caller { sid: uid.to_string(), admin: uid == 0 }
}

/// CLI side: connects to the service's socket.
pub fn connect() -> Result<Conn, String> {
    UnixStream::connect(socket()).map_err(|_| "The Autoheal service is not running. Install it with `sudo autoheal service install`, or run with sudo and --local.".into())
}

/// Nothing to wait for: the kernel delivers what was written after the socket closes.
pub fn flush(_: &Conn) {}

/// Binds `path` for any local user (the GUI runs unprivileged; each request is tied to its uid). A socket nobody
/// answers on is a leftover of a stopped run and is replaced; one that answers belongs to a running server.
fn listen(path: &Path) -> Result<UnixListener, String> {
    if UnixStream::connect(path).is_ok() {
        return Err(format!("Another program already serves {}.", path.display()));
    }
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(l)
}

/// Frees its connection slot when the client's thread ends, even by a panic.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Accepts clients forever, one thread each, at most `max` at once: more wait in the listen backlog until one ends
/// (Windows: ERROR_PIPE_BUSY until an instance is free).
fn serve_at(l: UnixListener, max: usize) {
    let open = Arc::new(AtomicUsize::new(0));
    loop {
        while open.load(Ordering::SeqCst) >= max {
            std::thread::sleep(Duration::from_millis(20));
        }
        let Ok((c, _)) = l.accept() else { continue };
        let _ = c.set_write_timeout(Some(WRITE_TIMEOUT));
        open.fetch_add(1, Ordering::SeqCst);
        let slot = Slot(open.clone());
        std::thread::spawn(move || {
            let _slot = slot;
            super::client(c);
        });
    }
}

/// The socket's directory: made if missing (systemd makes it on Linux; launchd doesn't, and a console run may not
/// have it), and used only while it is a real directory of root's that only root can write to.
fn run_dir(d: &Path) -> Result<(), String> {
    match std::fs::DirBuilder::new().mode(0o755).create(d) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("{}: {e}", d.display())),
        _ => {}
    }
    let m = std::fs::symlink_metadata(d).map_err(|e| format!("{}: {e}", d.display()))?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err(format!("{} belongs to another user or is not a folder; refusing to use it.", d.display()));
    }
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", d.display()))
}

/// The service: the watcher, quick-check rounds and the socket.
pub fn serve() -> Result<(), String> {
    let path = socket();
    run_dir(path.parent().unwrap_or(Path::new(RUN_DIR)))?;
    let l = listen(&path)?;
    // A dev run beside the installed service (lab `AUTOHEAL_PIPE`) leaves the background repairs and checks to it.
    if path.file_stem().is_some_and(|s| s == SOCKET_NAME) {
        std::thread::spawn(super::watch);
        std::thread::spawn(super::quick_rounds);
        std::thread::spawn(super::auto_brightness);
        #[cfg(target_os = "macos")]
        std::thread::spawn(super::links);
    }
    std::thread::spawn(super::watch_events);
    serve_at(l, MAX_INSTANCES);
    Ok(())
}

/// `autoheal service run`: under systemd or from a root console (debugging), the same foreground server.
pub fn run_service() -> Result<(), String> {
    if !is_root() {
        return Err("The service runs as root: use `sudo autoheal service install` (or sudo for `service run`).".into());
    }
    // Not serving beats serving from a data dir someone else may control (the watcher would use it too).
    secure_data_dir()?;
    serve()
}

/// Root-owned copy of this exe at EXE (root's console, the installer).
fn install_exe() -> Result<(), String> {
    if !is_root() {
        return Err("Installing the service needs admin rights. Run the same command again with sudo in front.".into());
    }
    secure_data_dir()?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me != Path::new(EXE) {
        // A new file renamed over the old one: works while the old exe still runs.
        let tmp = format!("{EXE}.new");
        // A fresh Mac may have no /Library/PrivilegedHelperTools yet (root's umask: 0755).
        std::fs::create_dir_all(Path::new(EXE).parent().unwrap_or(Path::new("/"))).map_err(|e| e.to_string())?;
        std::fs::copy(&me, &tmp).map_err(|e| format!("copy to {tmp}: {e}"))?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, EXE).map_err(|e| format!("{EXE}: {e}"))?;
    }
    Ok(())
}

/// Copies this exe to EXE, writes the unit, enables and (re)starts it.
#[cfg(target_os = "linux")]
pub fn install() -> Result<Value, String> {
    install_exe()?;
    std::fs::write(UNIT, UNIT_TEXT).map_err(|e| format!("{UNIT}: {e}"))?;
    exec(&["systemctl", "daemon-reload"])?;
    exec(&["systemctl", "enable", "autoheal.service"])?;
    exec(&["systemctl", "restart", "autoheal.service"])?;
    Ok(json!({"status": "installed", "summary": "Autoheal is installed and running.", "exe": EXE}))
}

/// Stops and removes the unit and the exe copy; the data dir (history, undo records) stays.
#[cfg(target_os = "linux")]
pub fn uninstall() -> Result<Value, String> {
    if !is_root() {
        return Err("Removing the service needs admin rights. Run the same command again with sudo in front.".into());
    }
    let _ = exec(&["systemctl", "disable", "--now", "autoheal.service"]); // fails when it isn't installed
    for f in [UNIT, EXE] {
        match std::fs::remove_file(f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{f}: {e}")),
            _ => {}
        }
    }
    exec(&["systemctl", "daemon-reload"])?;
    Ok(json!({"status": "uninstalled", "summary": "Autoheal's background service was removed."}))
}

/// macOS: a classic launchd daemon (/Library/LaunchDaemons). SMAppService would need a Developer ID team; see
/// docs/DESIGN.md.
#[cfg(target_os = "macos")]
const LABEL: &str = "com.autoheal.service";
#[cfg(target_os = "macos")]
const PLIST: &str = "/Library/LaunchDaemons/com.autoheal.service.plist";
/// Root-owned copy of the exe the daemon runs (root:wheel, in a folder only root can write).
#[cfg(target_os = "macos")]
const EXE: &str = "/Library/PrivilegedHelperTools/autoheal";
#[cfg(target_os = "macos")]
const LOG: &str = "/var/log/autoheal.log";
/// launchd.plist(5): restarted when it exits with an error (systemd's Restart=on-failure; also starts it at load);
/// AssociatedBundleIdentifiers shows it under the app in Login Items.
#[cfg(target_os = "macos")]
const PLIST_TEXT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>com.autoheal.service</string>
	<key>ProgramArguments</key>
	<array>
		<string>/Library/PrivilegedHelperTools/autoheal</string>
		<string>service</string>
		<string>run</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>StandardErrorPath</key>
	<string>/var/log/autoheal.log</string>
	<key>AssociatedBundleIdentifiers</key>
	<string>com.autoheal.app</string>
</dict>
</plist>
"#;

#[cfg(target_os = "macos")]
fn launchctl(args: &[&str]) -> Result<String, String> {
    autoheal_core::macos::run("/bin/launchctl", args)
}

/// Copies this exe to EXE, writes the daemon's plist and (re)starts it in the system domain.
#[cfg(target_os = "macos")]
pub fn install() -> Result<Value, String> {
    install_exe()?;
    std::fs::write(PLIST, PLIST_TEXT).map_err(|e| format!("{PLIST}: {e}"))?;
    std::fs::set_permissions(PLIST, std::fs::Permissions::from_mode(0o644)).map_err(|e| format!("{PLIST}: {e}"))?;
    let target = format!("system/{LABEL}");
    let _ = launchctl(&["bootout", &target]); // fails when it isn't loaded
    let _ = launchctl(&["enable", &target]); // a past `launchctl disable` would keep it from starting
    // Right after a bootout, bootstrap can fail for a moment ("5: Input/output error") while the old job goes away.
    let mut last = String::new();
    for _ in 0..20 {
        match launchctl(&["bootstrap", "system", PLIST]) {
            Ok(_) => return Ok(json!({"status": "installed", "summary": "Autoheal is installed and running.", "exe": EXE})),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!("launchctl bootstrap {PLIST}: {last}"))
}

/// Stops and removes the daemon, its plist, the exe copy and its log; the data dir (history, undo records) stays.
#[cfg(target_os = "macos")]
pub fn uninstall() -> Result<Value, String> {
    if !is_root() {
        return Err("Removing the service needs admin rights. Run the same command again with sudo in front.".into());
    }
    let _ = launchctl(&["bootout", &format!("system/{LABEL}")]); // fails when it isn't loaded
    for f in [PLIST, EXE, LOG] {
        match std::fs::remove_file(f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{f}: {e}")),
            _ => {}
        }
    }
    Ok(json!({"status": "uninstalled", "summary": "Autoheal's background service was removed."}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    fn line(c: &Conn) -> Value {
        let mut s = String::new();
        BufReader::new(c).read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    /// macOS std marks a new socket close-on-exec only after creating it: a program another test starts in between
    /// inherits it and keeps it answering. Tests that start programs and tests that need a socket closed take turns.
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A private socket path (not the service's).
    fn temp_socket(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("autoheal-sock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("s.sock")
    }

    #[test]
    fn silent_slow_or_oversized_clients_are_dropped() {
        let (server, mut client) = UnixStream::pair().unwrap();
        let t = Instant::now();
        assert_eq!(read_request(&server, Duration::from_millis(300)), None, "connected, never sends");
        assert!(t.elapsed() < Duration::from_secs(2));
        client.write_all(br#"{"id":1,"#).unwrap();
        assert_eq!(read_request(&server, Duration::from_millis(300)), None, "half a line, then silence");
        client.write_all(b"\"method\":\"x\"}\n").unwrap();
        assert_eq!(read_request(&server, Duration::from_secs(2)).as_deref(), Some(r#""method":"x"}"#), "the rest of the line arrives later");
        assert!(connected(&server));
        drop(client);
        assert!(!connected(&server), "peek sees the end of the stream");
        assert_eq!(read_request(&server, Duration::from_secs(2)), None, "client gone");

        let (server, mut client) = UnixStream::pair().unwrap();
        let w = std::thread::spawn(move || {
            let _ = client.write_all(&vec![b'x'; MAX_REQUEST + 10]);
            client
        });
        assert_eq!(read_request(&server, Duration::from_secs(2)), None, "64 KiB without a newline");
        drop(server);
        w.join().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn launchd_plist_is_valid_and_runs_the_root_copy() {
        let f = temp_socket("plist").with_file_name("p.plist");
        std::fs::write(&f, PLIST_TEXT).unwrap();
        let _turn = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let lint = std::process::Command::new("/usr/bin/plutil").arg("-lint").arg(&f).output().unwrap();
        let json = std::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(&f).output().unwrap();
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
        assert!(lint.status.success(), "{}", String::from_utf8_lossy(&lint.stdout));
        let v: Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!((v["Label"].as_str(), v["ProgramArguments"][0].as_str(), v["StandardErrorPath"].as_str()), (Some(LABEL), Some(EXE), Some(LOG)));
        assert_eq!(PLIST, format!("/Library/LaunchDaemons/{LABEL}.plist"));
    }

    #[test]
    fn default_socket_is_the_services() {
        if std::env::var_os("AUTOHEAL_PIPE").is_none() {
            assert_eq!(socket(), Path::new(RUN_DIR).join("autoheal.sock"));
        }
    }

    #[test]
    fn run_dir_must_be_the_services_own_folder() {
        let d = temp_socket("rundir").with_file_name("run");
        run_dir(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o755);
        run_dir(&d).expect("an existing own folder is fine");
        let link = d.with_file_name("link");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(run_dir(&link).unwrap_err().contains("refusing"), "a symlink is never followed");
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    #[test]
    fn peer_uid_is_the_caller() {
        let (server, _client) = UnixStream::pair().unwrap();
        let c = caller(&server).unwrap();
        assert_eq!(c.sid, uid().to_string());
        assert_eq!(c.admin, uid() == 0);
        let (root, user) = (who(0), who(1000));
        assert!(root.admin && root.sid == "0", "root sees every user's runs");
        assert!(!user.admin && user.sid == "1000");
    }

    #[test]
    fn the_shared_protocol_runs_over_the_socket() {
        let _turn = super::super::RUN_USER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (server, mut client) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || super::super::client(server));
        client.write_all(b"{\"id\":7,\"method\":\"nope\"}\n").unwrap();
        assert_eq!(line(&client), json!({"id": 7, "error": "unknown method nope"}));
        t.join().unwrap();
        assert_eq!(autoheal_core::run_user(), Some(uid().to_string()), "the run is recorded for the caller's uid");

        let (server, mut client) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || super::super::client(server));
        client.write_all(b"not json\n").unwrap();
        assert_eq!(line(&client)["id"], Value::Null, "a bad request gets an error line");
        t.join().unwrap();
    }

    #[test]
    fn socket_is_open_to_local_users_and_not_taken_twice() {
        let _turn = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let p = temp_socket("perm");
        let l = listen(&p).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o666);
        assert!(listen(&p).unwrap_err().contains("Another program"), "a live server keeps its socket");
        drop(l);
        listen(&p).expect("a stale socket file is replaced");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn connections_over_the_cap_wait() {
        let _turn = super::super::RUN_USER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let p = temp_socket("cap");
        let l = listen(&p).unwrap();
        std::thread::spawn(move || serve_at(l, 2));
        let idle: Vec<UnixStream> = (0..2).map(|_| UnixStream::connect(&p).unwrap()).collect();
        let mut third = UnixStream::connect(&p).unwrap(); // the kernel queues it; nobody serves it yet
        third.write_all(b"{\"id\":3,\"method\":\"nope\"}\n").unwrap();
        third.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let mut b = [0u8; 1];
        assert!((&third).read(&mut b).is_err(), "no answer while two connections are open");
        drop(idle);
        third.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        assert_eq!(line(&third), json!({"id": 3, "error": "unknown method nope"}), "served once one closed");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
