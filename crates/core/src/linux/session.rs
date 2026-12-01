//! The person at the screen: the active graphical logind session on seat0, and programs run as that user with their
//! session's environment (gsettings, wpctl/pactl, gio, ...). The service runs as root, so without this a desktop
//! setting would be read or changed for root, not for the user.
//!
//! Every call goes through `Ctx::run` (argv, no shell), so tests use the fake runner. Sources: `loginctl show-seat` /
//! `show-session` (Key=Value), `getent passwd`, and the environment of the session's own processes (the processes of
//! `session-<id>.scope` in the cgroup v2 tree), because logind's `Display` is empty for GDM's X11 sessions.

use super::Ctx;

/// A program run as the user is killed after this long (a stuck D-Bus call must not hang a repair).
pub const TIMEOUT_SECS: u32 = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// logind session id ("2").
    pub id: String,
    pub uid: u32,
    pub user: String,
    pub home: String,
    /// "x11" or "wayland".
    pub kind: String,
    /// X11: DISPLAY (":0"); Wayland: WAYLAND_DISPLAY ("wayland-0"). None when it couldn't be found.
    pub display: Option<String>,
    /// X11 only: the X cookie file.
    pub xauthority: Option<String>,
}

/// `Key=Value` lines (systemctl/loginctl `show`) as a lookup.
pub fn props(text: &str) -> std::collections::HashMap<&str, &str> {
    text.lines().filter_map(|l| l.split_once('=')).collect()
}

/// The active local graphical session on seat0 (x11 or wayland), None when nobody is signed in at the screen
/// (a text console, a remote or a greeter session doesn't count).
pub fn active(c: &mut Ctx) -> Option<Session> {
    let id = c.run(&["loginctl", "show-seat", "seat0", "-p", "ActiveSession", "--value"]).ok()?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let text = c.run(&["loginctl", "show-session", &id, "-p", "Name", "-p", "User", "-p", "Type", "-p", "Display", "-p", "Active", "-p", "Remote", "-p", "Class"]).ok()?;
    let p = props(&text);
    let kind = p.get("Type").copied().filter(|t| matches!(*t, "x11" | "wayland"))?.to_string();
    if p.get("Active") != Some(&"yes") || p.get("Remote") != Some(&"no") || p.get("Class") != Some(&"user") {
        return None;
    }
    let uid: u32 = p.get("User")?.parse().ok()?;
    let user = p.get("Name").filter(|n| !n.is_empty())?.to_string();
    // passwd: name:x:uid:gid:gecos:home:shell
    let home = c.run(&["getent", "passwd", &uid.to_string()]).ok()?.split(':').nth(5)?.trim().to_string();
    let env = session_env(c, uid, &id);
    let get = |k: &str| env.iter().find_map(|(n, v)| (n == k).then(|| v.clone()));
    let run = format!("/run/user/{uid}");
    let (display, xauthority) = if kind == "x11" {
        let display = get("DISPLAY").or_else(|| p.get("Display").filter(|d| !d.is_empty()).map(|d| d.to_string()));
        let xauth = get("XAUTHORITY").or_else(|| [format!("{run}/gdm/Xauthority"), format!("{home}/.Xauthority")].into_iter().find(|f| c.path(f).exists()));
        (display, xauth)
    } else {
        (get("WAYLAND_DISPLAY").or_else(|| c.path(&format!("{run}/wayland-0")).exists().then(|| "wayland-0".into())), None)
    };
    Some(Session { id, uid, user, home, kind, display, xauthority })
}

/// DISPLAY / XAUTHORITY / WAYLAND_DISPLAY from the first of the session's processes that has them (gnome-session,
/// the compositor). Read as root from /proc/<pid>/environ.
fn session_env(c: &Ctx, uid: u32, id: &str) -> Vec<(String, String)> {
    let procs = c.read(&format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/session-{id}.scope/cgroup.procs"));
    for pid in procs.lines().map(str::trim).filter(|p| p.bytes().all(|b| b.is_ascii_digit()) && !p.is_empty()) {
        let raw = std::fs::read(c.path(&format!("/proc/{pid}/environ"))).unwrap_or_default();
        let vars: Vec<(String, String)> = raw
            .split(|b| *b == 0)
            .filter_map(|kv| std::str::from_utf8(kv).ok()?.split_once('='))
            .filter(|(k, _)| matches!(*k, "DISPLAY" | "XAUTHORITY" | "WAYLAND_DISPLAY"))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        if !vars.is_empty() {
            return vars;
        }
    }
    vec![]
}

impl Session {
    /// The whole environment a program gets as this user (nothing inherited from the service).
    pub fn env(&self) -> Vec<String> {
        let run = format!("/run/user/{}", self.uid);
        let mut env = vec![
            format!("HOME={}", self.home),
            format!("USER={}", self.user),
            format!("LOGNAME={}", self.user),
            "PATH=/usr/local/bin:/usr/bin:/bin".into(),
            "LC_ALL=C".into(),
            format!("XDG_RUNTIME_DIR={run}"),
            format!("DBUS_SESSION_BUS_ADDRESS=unix:path={run}/bus"),
        ];
        match (self.kind.as_str(), &self.display) {
            ("x11", Some(d)) => env.push(format!("DISPLAY={d}")),
            ("wayland", Some(d)) => env.push(format!("WAYLAND_DISPLAY={d}")),
            _ => {}
        }
        env.extend(self.xauthority.iter().map(|x| format!("XAUTHORITY={x}")));
        env
    }

    /// argv that runs `cmd` as this user with `env()`, killed after `secs` (`timeout -k`). As root: `runuser -u`
    /// (util-linux; with -u it runs the command itself, no shell). `admin` false: the caller already is the user.
    /// Journal undo records store this argv as is (`Undo::Exec`), so the undo runs in the same session.
    /// shortcut: the undo keeps DISPLAY/XAUTHORITY of the session it was made in; re-resolve at undo time if a
    /// re-login with a different display ever matters.
    pub fn argv(&self, cmd: &[&str], secs: u32, admin: bool) -> Vec<String> {
        let mut v: Vec<String> = ["timeout", "-k", "2", &secs.to_string()].map(String::from).to_vec();
        if admin {
            v.extend(["runuser", "-u", &self.user, "--"].map(String::from));
        }
        v.extend(["env".to_string(), "-i".to_string()]);
        v.extend(self.env());
        v.extend(cmd.iter().map(|s| s.to_string()));
        v
    }
}

/// Runs `cmd` as the session's user (probes: read-only; fixes: after journaling the undo, built with `Session::argv`).
/// Not root and not that user: refused (another user's session bus wouldn't let us in anyway).
pub fn run_as(c: &mut Ctx, s: &Session, cmd: &[&str]) -> Result<String, String> {
    if !c.admin && my_uid() != Some(s.uid) {
        return Err("needs admin rights to act in another user's session".into());
    }
    let argv = s.argv(cmd, TIMEOUT_SECS, c.admin);
    c.run(&argv.iter().map(String::as_str).collect::<Vec<_>>())
}

/// One GSettings schema of the user at the screen (`gsettings list-recursively <schema>`): key -> value in GVariant
/// text (`true`, `'enabled'`, `uint32 0`, `[('xkb', 'us')]`). Empty when unreadable (no such schema, no session bus).
pub fn gsettings(c: &mut Ctx, s: &Session, schema: &str) -> std::collections::HashMap<String, String> {
    let out = run_as(c, s, &["gsettings", "list-recursively", schema]).unwrap_or_default();
    // Lines are "<schema> <key> <value>"; child schemas (other names) are left out.
    out.lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, ' ');
            (p.next()? == schema).then_some(())?;
            Some((p.next()?.to_string(), p.next()?.trim().to_string()))
        })
        .collect()
}

/// Sets GSettings keys of the user at the screen, `(schema, key, old, new)` with values in GVariant text. The undo
/// (`gsettings set … old` for each, as the user) is journaled first; a journal that can't be written changes nothing.
pub fn set_gsettings(c: &mut Ctx, j: &mut crate::journal::Journal, s: &Session, fix: &str, keys: &[(&str, &str, &str, &str)]) -> Result<(), crate::engine::FixOutcome> {
    use crate::engine::FixOutcome::Failed;
    let undo = keys.iter().map(|(schema, key, old, _)| s.argv(&["gsettings", "set", schema, key, old], TIMEOUT_SECS, c.admin)).collect();
    j.record(fix, crate::journal::Undo::Exec { cmds: undo }).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))?;
    for (schema, key, _, new) in keys {
        run_as(c, s, &["gsettings", "set", schema, key, new]).map_err(|e| Failed(format!("Changing the setting {key} failed: {e}")))?;
    }
    Ok(())
}

/// Effective uid of this process (owner of /proc/self).
fn my_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::linux::tests::Fake;

    const ENV: &str = "env -i HOME=/home/nvidia USER=nvidia LOGNAME=nvidia PATH=/usr/local/bin:/usr/bin:/bin LC_ALL=C XDG_RUNTIME_DIR=/run/user/1000 \
DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus";

    /// The fake runner's key for `cmd` run as the user of `gnome_x11`.
    pub fn as_x11(cmd: &str) -> String {
        format!("timeout -k 2 10 runuser -u nvidia -- {ENV} DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority {cmd}")
    }

    /// The fake runner's key for `cmd` run as the user of `gnome_wayland`.
    pub fn as_wayland(cmd: &str) -> String {
        format!("timeout -k 2 10 runuser -u nvidia -- {ENV} WAYLAND_DISPLAY=wayland-0 {cmd}")
    }

    /// The same user on GNOME Wayland (the socket found by its file).
    pub fn gnome_wayland(f: &Fake) {
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("3\n"));
        f.on(
            "loginctl show-session 3 -p Name -p User -p Type -p Display -p Active -p Remote -p Class",
            Ok("User=1000\nName=nvidia\nDisplay=\nRemote=no\nType=wayland\nClass=user\nActive=yes\n"),
        );
        f.on("getent passwd 1000", Ok("nvidia:x:1000:1000:nvidia,,,:/home/nvidia:/bin/bash\n"));
        f.file("/run/user/1000/wayland-0", "");
    }

    /// The argv prefix `run_as` puts before a command for the `gnome_x11` session (fake-runner keys in other modules).
    pub const AS_USER: &str = "timeout -k 2 10 runuser -u nvidia -- env -i HOME=/home/nvidia USER=nvidia LOGNAME=nvidia PATH=/usr/local/bin:/usr/bin:/bin \
LC_ALL=C XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority";

    /// The Jetson's GDM X11 session of user nvidia (uid 1000) on a fake machine.
    pub fn gnome_x11(f: &Fake) {
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("2\n"));
        f.on(
            "loginctl show-session 2 -p Name -p User -p Type -p Display -p Active -p Remote -p Class",
            Ok("User=1000\nName=nvidia\nDisplay=\nRemote=no\nType=x11\nClass=user\nActive=yes\n"),
        );
        f.on("getent passwd 1000", Ok("nvidia:x:1000:1000:nvidia,,,:/home/nvidia:/bin/bash\n"));
        // GDM X11 on the Jetson: logind's Display is empty; gnome-session-binary carries DISPLAY and XAUTHORITY.
        f.file("/sys/fs/cgroup/user.slice/user-1000.slice/session-2.scope/cgroup.procs", "1463\n2005\n2503\n");
        f.file("/proc/1463/environ", "LANG=C\0");
        f.file("/proc/2503/environ", "LANG=it_IT.UTF-8\0DISPLAY=:0\0XAUTHORITY=/run/user/1000/gdm/Xauthority\0SECRET=x\0");
    }

    #[test]
    fn finds_the_gdm_x11_session_and_its_display() {
        let f = Fake::new("session-x11");
        gnome_x11(&f);
        let s = active(&mut f.ctx()).unwrap();
        assert_eq!((s.uid, s.user.as_str(), s.home.as_str(), s.kind.as_str()), (1000, "nvidia", "/home/nvidia", "x11"));
        assert_eq!((s.display.as_deref(), s.xauthority.as_deref()), (Some(":0"), Some("/run/user/1000/gdm/Xauthority")));
    }

    #[test]
    fn wayland_falls_back_to_the_socket_and_text_sessions_dont_count() {
        let f = Fake::new("session-wl");
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("c1\n"));
        let show = "loginctl show-session c1 -p Name -p User -p Type -p Display -p Active -p Remote -p Class";
        f.on(show, Ok("User=1001\nName=anna\nType=wayland\nDisplay=\nActive=yes\nRemote=no\nClass=user\n"));
        f.on("getent passwd 1001", Ok("anna:x:1001:1001::/home/anna:/bin/bash\n"));
        f.file("/run/user/1001/wayland-0", "");
        let s = active(&mut f.ctx()).unwrap();
        assert_eq!((s.kind.as_str(), s.display.as_deref(), s.xauthority.as_deref()), ("wayland", Some("wayland-0"), None));
        assert!(s.env().contains(&"WAYLAND_DISPLAY=wayland-0".to_string()));
        for bad in ["Type=tty\nActive=yes\nRemote=no\nClass=user", "Type=x11\nActive=no\nRemote=no\nClass=user", "Type=x11\nActive=yes\nRemote=no\nClass=greeter"] {
            f.on(show, Ok(&format!("User=1001\nName=anna\n{bad}\n")));
            assert!(active(&mut f.ctx()).is_none(), "{bad}");
        }
        f.on("loginctl show-seat seat0 -p ActiveSession --value", Ok("\n"));
        assert!(active(&mut f.ctx()).is_none(), "nobody at the screen");
    }

    #[test]
    fn runs_as_the_user_with_a_clean_session_environment_and_a_timeout() {
        let f = Fake::new("session-run");
        gnome_x11(&f);
        let want = "timeout -k 2 10 runuser -u nvidia -- env -i HOME=/home/nvidia USER=nvidia LOGNAME=nvidia PATH=/usr/local/bin:/usr/bin:/bin \
LC_ALL=C XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority \
gsettings get org.gnome.desktop.interface color-scheme";
        f.on(want, Ok("'default'\n"));
        let mut c = f.ctx();
        let s = active(&mut c).unwrap();
        assert_eq!(run_as(&mut c, &s, &["gsettings", "get", "org.gnome.desktop.interface", "color-scheme"]).unwrap(), "'default'\n");
        assert_eq!(f.calls().last().unwrap(), want);
        assert!(!want.contains("SECRET") && !want.contains("it_IT"), "only the display variables come from the session's processes");
        c.admin = false;
        assert!(run_as(&mut c, &s, &["true"]).is_err() || my_uid() == Some(1000), "a normal user can't act in someone else's session");
    }
}
