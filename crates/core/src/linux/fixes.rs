//! Fixes. Each records its undo in the journal before changing anything. Fixes with
//! nothing persistent to undo (rescan, loading a driver, DHCP renew) don't journal.
//! NetworkManager settings change through `nmcli connection modify` on the profile the
//! probes picked (`Ctx::conn`), then `connection up` to apply.

use super::probes::{self, HOSTS, NM_UNIT};
use super::{Ctx, Manager};
use crate::engine::{Fix, FixOutcome};
use crate::journal::{Journal, Undo};
use crate::NeedsUser;
use serde_json::{Value, json};
use FixOutcome::*;

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "rescan_devices", description: "Look for network hardware again", run: rescan_devices },
    Fix { name: "load_driver", description: "Load the WiFi driver", run: load_driver },
    Fix { name: "radio_on", description: "Switch the WiFi radio on", run: radio_on },
    Fix { name: "start_network_manager", description: "Start NetworkManager and set it to start automatically", run: start_network_manager },
    Fix { name: "bring_link_up", description: "Switch the network connection on", run: bring_link_up },
    Fix { name: "manage_device", description: "Let NetworkManager manage the network connection again", run: manage_device },
    Fix { name: "set_autoconnect", description: "Make the saved WiFi network connect automatically and connect now", run: set_autoconnect },
    Fix { name: "connect_wifi", description: "Connect to the WiFi network, asking for the password if needed", run: connect_wifi },
    Fix { name: "use_dhcp", description: "Replace a wrong fixed IP address with an automatic one (DHCP)", run: use_dhcp },
    Fix { name: "renew_dhcp", description: "Ask the router for a new network address", run: renew_dhcp },
    Fix { name: "remove_bad_routes", description: "Remove network routes that hijack internet traffic", run: remove_bad_routes },
    Fix { name: "disable_block_rules", description: "Remove firewall rules that block the internet", run: disable_block_rules },
    Fix { name: "reset_dns", description: "Set name lookup (DNS) back to what the router provides", run: reset_dns },
    Fix { name: "use_public_dns", description: "Use public DNS servers (1.1.1.1, 8.8.8.8)", run: use_public_dns },
    Fix { name: "disable_proxy", description: "Turn off a proxy that does not work (backup kept)", run: disable_proxy },
    Fix { name: "clean_hosts", description: "Disable hosts file lines that redirect important websites (backup kept)", run: clean_hosts },
];

/// Journal first; a journal we can't write means we don't touch the machine.
macro_rules! record {
    ($j:expr, $fix:expr, $cmds:expr) => {
        if let Err(e) = $j.record($fix, Undo::Exec { cmds: $cmds }) {
            return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
        }
    };
}

fn cmd(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|s| s.to_string()).collect()
}

fn run(c: &mut Ctx, argv: &[String]) -> Result<String, String> {
    let a: Vec<&str> = argv.iter().map(String::as_str).collect();
    c.run(&a)
}

fn dev(c: &Ctx) -> Result<String, FixOutcome> {
    c.dev.clone().ok_or_else(|| Failed("No network connection found.".into()))
}

/// The NetworkManager profile to change, or why there is none.
fn nm_conn(c: &Ctx) -> Result<String, FixOutcome> {
    if c.manager != Manager::NetworkManager {
        return Err(Skipped("Autoheal can only change this setting through NetworkManager so far.".into()));
    }
    c.conn.clone().ok_or_else(|| Failed("No saved network settings found for this connection.".into()))
}

/// The connection's DNS servers were set by hand (NetworkManager `ipv4.dns`, or the router's ignored), not from DHCP.
pub(super) fn manual_dns(c: &mut Ctx) -> bool {
    let Ok(conn) = nm_conn(c) else { return false };
    let v = nm_get(c, &conn, &["ipv4.dns", "ipv4.ignore-auto-dns"], false);
    !v[0].is_empty() || v[1] == "yes"
}

/// Profile settings by name (`ipv4.dns`, ...); `-s` shows secrets (root only).
fn nm_get(c: &mut Ctx, conn: &str, fields: &[&str], secrets: bool) -> Vec<String> {
    let f = fields.join(",");
    let mut argv = vec!["nmcli", "-t"];
    if secrets {
        argv.push("-s");
    }
    argv.extend(["-f", &f, "connection", "show", "id", conn]);
    let m = probes::nm_fields(&c.run(&argv).unwrap_or_default());
    fields.iter().map(|k| probes::nm_first(&m, k)).collect()
}

fn up(conn: &str) -> Vec<String> {
    cmd(&["nmcli", "-w", "30", "connection", "up", "id", conn])
}

/// `connection modify <conn> k1 v1 k2 v2 ...`
fn modify(conn: &str, kv: &[(&str, &str)]) -> Vec<String> {
    let mut a = cmd(&["nmcli", "connection", "modify", "id", conn]);
    for (k, v) in kv {
        a.extend([k.to_string(), v.to_string()]);
    }
    a
}

/// Changes profile settings (journaling the old values) and re-activates the profile.
fn change_profile(c: &mut Ctx, j: &mut Journal, fix: &str, conn: &str, kv: &[(&str, &str)]) -> Result<(), FixOutcome> {
    let keys: Vec<&str> = kv.iter().map(|(k, _)| *k).collect();
    let old = nm_get(c, conn, &keys, false);
    let old_kv: Vec<(&str, &str)> = keys.iter().copied().zip(old.iter().map(String::as_str)).collect();
    if let Err(e) = j.record(fix, Undo::Exec { cmds: vec![modify(conn, &old_kv), up(conn)] }) {
        return Err(Failed(format!("Could not save the undo record, so nothing was changed ({e}).")));
    }
    run(c, &modify(conn, kv)).map_err(|e| Failed(format!("Could not change the network settings: {e}")))?;
    run(c, &up(conn)).map(|_| ()).map_err(|e| Failed(format!("The network did not come back with the new settings: {e}")))
}

fn rescan_devices(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    if let Err(e) = std::fs::write(c.path("/sys/bus/pci/rescan"), "1") {
        return Failed(format!("Could not look for hardware again: {e}"));
    }
    c.sleep(2);
    Applied("Looked for network hardware again.".into())
}

fn load_driver(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let aliases: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    // modprobe resolves a device's modalias to its driver module (and honours blacklists).
    let loaded = aliases.iter().filter(|a| !a.is_empty() && c.run(&["modprobe", a]).is_ok()).count();
    if loaded == 0 {
        return Failed("No driver for the WiFi hardware could be loaded.".into());
    }
    c.sleep(2);
    Applied("Loaded the WiFi driver.".into())
}

fn radio_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let bad = c.bad.clone();
    let soft: Vec<String> = bad["rfkill"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    for n in &soft {
        let Some(id) = n.strip_prefix("rfkill").filter(|id| !id.is_empty() && id.chars().all(|ch| ch.is_ascii_digit())) else {
            continue;
        };
        // Undo re-blocks by rfkill id: plain argv, no shell, since the journal runs as root.
        record!(j, "radio_on", vec![cmd(&["rfkill", "block", id])]);
        if let Err(e) = std::fs::write(c.path(&format!("/sys/class/rfkill/{n}/soft")), "0") {
            return Failed(format!("Could not switch WiFi on: {e}"));
        }
    }
    if bad["nm_wifi_off"] == true {
        record!(j, "radio_on", vec![cmd(&["nmcli", "radio", "wifi", "off"])]);
        if let Err(e) = c.run(&["nmcli", "radio", "wifi", "on"]) {
            return Failed(format!("Could not switch WiFi on: {e}"));
        }
    }
    c.sleep(3);
    Applied("Switched WiFi on.".into())
}

fn start_network_manager(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let unit = c.bad["unit"].as_str().unwrap_or(NM_UNIT).to_string();
    let undo = if c.bad["enabled"] == "enabled" { cmd(&["systemctl", "stop", &unit]) } else { cmd(&["systemctl", "disable", "--now", &unit]) };
    record!(j, "start_network_manager", vec![undo]);
    if let Err(e) = c.run(&["systemctl", "enable", "--now", &unit]) {
        return Failed(format!("Could not start NetworkManager: {e}"));
    }
    c.sleep(5);
    Applied("Started NetworkManager.".into())
}

fn bring_link_up(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let d = match dev(c) {
        Ok(d) => d,
        Err(o) => return o,
    };
    record!(j, "bring_link_up", vec![cmd(&["ip", "link", "set", "dev", &d, "down"])]);
    if let Err(e) = c.run(&["ip", "link", "set", "dev", &d, "up"]) {
        return Failed(format!("Could not switch the network connection on: {e}"));
    }
    if c.manager == Manager::NetworkManager {
        let _ = c.run(&["nmcli", "-w", "30", "device", "connect", &d]); // transient: nothing to undo
    }
    c.sleep(2);
    Applied(format!("Switched {d} on."))
}

fn manage_device(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let d = match dev(c) {
        Ok(d) => d,
        Err(o) => return o,
    };
    record!(j, "manage_device", vec![cmd(&["nmcli", "device", "set", &d, "managed", "no"])]);
    if let Err(e) = c.run(&["nmcli", "device", "set", &d, "managed", "yes"]) {
        return Failed(format!("Could not hand {d} back to NetworkManager: {e}"));
    }
    c.sleep(3);
    Applied(format!("NetworkManager looks after {d} again."))
}

fn set_autoconnect(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let conn = match nm_conn(c) {
        Ok(x) => x,
        Err(o) => return o,
    };
    record!(j, "set_autoconnect", vec![modify(&conn, &[("connection.autoconnect", "no")])]);
    if let Err(e) = run(c, &modify(&conn, &[("connection.autoconnect", "yes")])) {
        return Failed(format!("Could not change the WiFi settings: {e}"));
    }
    let _ = run(c, &up(&conn)); // the next check tells whether it connected
    Applied(format!("\"{conn}\" now connects by itself."))
}

fn ask(ssid: &str) -> FixOutcome {
    NeedsUser(NeedsUser { router: None, kind: "wifi_password".into(), options: vec![], ssid: Some(ssid.into()), query: None, prompt: format!("Type the WiFi password for {ssid}") })
}

/// Activates `conn` with the WiFi key in a 0600 passwd-file (nmcli(1) `connection up ... passwd-file`),
/// removed right after: the key never shows in the process list.
fn up_with_key(c: &mut Ctx, j: &Journal, conn: &str, key: &str) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = c.data.join("backup");
    let f = dir.join(format!("wifi-{}.passwd", crate::file_id(&j.run_id)));
    let _ = std::fs::remove_file(&f);
    let written = std::fs::create_dir_all(&dir).and_then(|_| {
        let mut w = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&f)?;
        w.write_all(format!("802-11-wireless-security.psk:{key}\n").as_bytes())
    });
    let r = match written {
        Ok(()) => c.run(&["nmcli", "-w", "30", "connection", "up", "id", conn, "passwd-file", &f.to_string_lossy()]),
        Err(e) => Err(format!("Could not hand the password to NetworkManager: {e}")),
    };
    let _ = std::fs::remove_file(&f);
    r
}

fn connect_wifi(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let d = match dev(c) {
        Ok(d) => d,
        Err(o) => return o,
    };
    if c.manager != Manager::NetworkManager {
        return Failed("Autoheal can only connect to WiFi through NetworkManager so far.".into());
    }
    let pw = c.answers.get("wifi_password").cloned();
    let target = c.target.clone();
    let secured = target.as_ref().is_none_or(|t| t.secured);
    let ssid = target.as_ref().map(|t| t.ssid.clone()).or(c.conn.clone()).unwrap_or_default();
    // The new password never goes on the command line: `connection up` reads it from a passwd-file, and
    // NetworkManager saves secrets it gets that way to the profile.
    let result = match (c.conn.clone(), pw) {
        (Some(conn), Some(pw)) => {
            // shortcut: the undo puts the old key back as an nmcli argument (briefly in the process list), only on a rollback.
            let old = nm_get(c, &conn, &["802-11-wireless-security.psk"], true).remove(0);
            record!(j, "connect_wifi", vec![modify(&conn, &[("802-11-wireless-security.psk", &old)])]);
            up_with_key(c, j, &conn, &pw)
        }
        (Some(conn), None) => run(c, &up(&conn)),
        (None, _) if ssid.is_empty() => return Failed("No WiFi network to connect to is in range.".into()),
        (None, None) if secured => return ask(&ssid),
        (None, pw) => {
            // The new profile is named after the network.
            record!(j, "connect_wifi", vec![cmd(&["nmcli", "connection", "delete", "id", &ssid])]);
            match pw {
                None => run(c, &cmd(&["nmcli", "-w", "30", "device", "wifi", "connect", &ssid, "ifname", &d])),
                // shortcut: wpa-psk covers WPA/WPA2 and WPA2/3 mixed networks; WPA3-only (SAE) needs key-mgmt sae.
                Some(pw) => run(c, &cmd(&["nmcli", "connection", "add", "type", "wifi", "ifname", &d, "con-name", &ssid, "ssid", &ssid, "wifi-sec.key-mgmt", "wpa-psk"]))
                    .and_then(|_| up_with_key(c, j, &ssid, &pw)),
            }
        }
    };
    match result {
        Ok(_) => Applied(format!("Connected to \"{ssid}\".")),
        Err(_) if secured => ask(&ssid),
        Err(e) => Failed(format!("Could not connect to \"{ssid}\": {e}")),
    }
}

fn use_dhcp(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let conn = match nm_conn(c) {
        Ok(x) => x,
        Err(o) => return o,
    };
    match change_profile(c, j, "use_dhcp", &conn, &[("ipv4.addresses", ""), ("ipv4.gateway", ""), ("ipv4.method", "auto")]) {
        Ok(()) => Applied("Set the network connection to get its address automatically.".into()),
        Err(o) => o,
    }
}

fn renew_dhcp(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let d = match dev(c) {
        Ok(d) => d,
        Err(o) => return o,
    };
    let r = match (c.manager, c.conn.clone()) {
        (Manager::NetworkManager, Some(conn)) => run(c, &up(&conn)),
        (Manager::NetworkManager, None) => c.run(&["nmcli", "-w", "30", "device", "connect", &d]),
        (Manager::Networkd, _) => c.run(&["networkctl", "renew", &d]),
        (Manager::Other, _) => return Skipped("Autoheal can't ask for a new address with this network setup yet.".into()),
    };
    match r {
        Ok(_) => {
            c.sleep(2);
            Applied("Asked the router for a new network address.".into())
        }
        Err(e) => Failed(format!("Could not ask the router for a new address: {e}")),
    }
}

/// `[type] dst [via gw] [dev d] [metric m]`: selects a route for `ip route del` and recreates it for `add`.
pub fn route_spec(r: &Value) -> Vec<String> {
    let mut a = vec![];
    if let Some(t) = r["type"].as_str() {
        a.push(t.to_string());
    }
    a.push(r["dst"].as_str().unwrap_or("").to_string());
    for (k, f) in [("via", "gateway"), ("dev", "dev")] {
        if let Some(v) = r[f].as_str() {
            a.extend([k.to_string(), v.to_string()]);
        }
    }
    if let Some(m) = r["metric"].as_u64() {
        a.extend(["metric".to_string(), m.to_string()]);
    }
    a
}

fn remove_bad_routes(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let routes = c.bad.as_array().cloned().unwrap_or_default();
    for r in &routes {
        let spec = route_spec(r);
        let with = |verb: &str| [cmd(&["ip", "route", verb]), spec.clone()].concat();
        record!(j, "remove_bad_routes", vec![with("add")]);
        if let Err(e) = run(c, &with("del")) {
            return Failed(format!("Could not remove the route {}: {e}", spec.join(" ")));
        }
    }
    Applied(format!("Removed {} network route(s) that sent internet traffic to a dead end.", routes.len()))
}

/// nft JSON command file (`nft -j -f`), kept next to the journal for the undo.
fn nft_file(c: &Ctx, j: &Journal, n: usize, what: &str, v: &Value) -> Result<String, String> {
    let dir = c.data.join("backup");
    let f = dir.join(format!("nft-{}-{n}-{what}.json", crate::file_id(&j.run_id)));
    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&f, v.to_string())).map_err(|e| e.to_string())?;
    Ok(f.to_string_lossy().into_owned())
}

fn disable_block_rules(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let bad = c.bad.as_array().cloned().unwrap_or_default();
    for (n, b) in bad.iter().enumerate() {
        let (undo, apply): (Vec<String>, Vec<String>) = if let Some(r) = b.get("nft_rule") {
            let add = json!({"nftables": [{"add": {"rule": {"family": r["family"], "table": r["table"], "chain": r["chain"], "expr": r["expr"]}}}]});
            let Ok(f) = nft_file(c, j, n, "undo", &add) else { return Failed("Could not save a copy of the firewall rule, so it was left alone.".into()) };
            let h = r["handle"].to_string();
            let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
            (cmd(&["nft", "-j", "-f", &f]), cmd(&["nft", "delete", "rule", &s("family"), &s("table"), &s("chain"), "handle", &h]))
        } else if let Some(ch) = b.get("nft_chain") {
            let with = |policy: &str| json!({"nftables": [{"add": {"chain": {"family": ch["family"], "table": ch["table"], "name": ch["name"], "type": ch["type"], "hook": ch["hook"], "prio": ch["prio"], "policy": policy}}}]});
            let (Ok(u), Ok(a)) = (nft_file(c, j, n, "undo", &with("drop")), nft_file(c, j, n, "apply", &with("accept"))) else {
                return Failed("Could not save a copy of the firewall setting, so it was left alone.".into());
            };
            (cmd(&["nft", "-j", "-f", &u]), cmd(&["nft", "-j", "-f", &a]))
        } else if let Some(line) = b["iptables_rule"].as_str() {
            let rest: Vec<&str> = line.split_whitespace().skip(2).collect(); // drop "-A OUTPUT"
            ([cmd(&["iptables", "-I", "OUTPUT"]), cmd(&rest)].concat(), [cmd(&["iptables", "-D", "OUTPUT"]), cmd(&rest)].concat())
        } else if b.get("iptables_policy").is_some() {
            (cmd(&["iptables", "-P", "OUTPUT", "DROP"]), cmd(&["iptables", "-P", "OUTPUT", "ACCEPT"]))
        } else {
            continue;
        };
        record!(j, "disable_block_rules", vec![undo]);
        if let Err(e) = run(c, &apply) {
            return Failed(format!("Could not remove the firewall rule: {e}"));
        }
    }
    Applied("Removed the firewall setting that blocked the internet.".into())
}

fn reset_dns(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let conn = match nm_conn(c) {
        Ok(x) => x,
        Err(o) => return o,
    };
    if !manual_dns(c) {
        return Skipped("Name lookup (DNS) already comes from the router.".into());
    }
    match change_profile(c, j, "reset_dns", &conn, &[("ipv4.dns", ""), ("ipv4.ignore-auto-dns", "no")]) {
        Ok(()) => Applied("Set name lookup (DNS) back to what the router provides.".into()),
        Err(o) => o,
    }
}

fn use_public_dns(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let conn = match nm_conn(c) {
        Ok(x) => x,
        Err(o) => return o,
    };
    match change_profile(c, j, "use_public_dns", &conn, &[("ipv4.dns", "1.1.1.1,8.8.8.8"), ("ipv4.ignore-auto-dns", "yes")]) {
        Ok(()) => Applied("Switched name lookup (DNS) to public servers 1.1.1.1 and 8.8.8.8.".into()),
        Err(o) => o,
    }
}

/// Copies `path` to the backup folder and journals the restore. Err = leave the file alone.
pub(crate) fn backup(c: &Ctx, j: &mut Journal, fix: &str, path: &str, text: &str) -> Result<String, FixOutcome> {
    let dir = c.data.join("backup");
    let name = path.trim_start_matches('/').replace('/', "_");
    let b = dir.join(format!("{name}-{}.bak", crate::file_id(&j.run_id)));
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&b, text)).is_err() {
        return Err(Failed(format!("Could not back up {path}, so it was left alone.")));
    }
    let undo = Undo::File { path: c.path(path).to_string_lossy().into(), backup: b.to_string_lossy().into() };
    j.record(fix, undo).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))?;
    Ok(b.display().to_string())
}

/// Comments out matching lines of a config file, keeping a backup.
pub(crate) fn comment_out(c: &Ctx, j: &mut Journal, fix: &str, path: &str, bad: impl Fn(&str) -> bool) -> Result<String, FixOutcome> {
    let text = std::fs::read_to_string(c.path(path)).map_err(|e| Failed(format!("Could not read {path}: {e}")))?;
    let b = backup(c, j, fix, path, &text)?;
    let cleaned: Vec<String> = text.lines().map(|l| if bad(l) { format!("# [autoheal disabled] {l}") } else { l.to_string() }).collect();
    std::fs::write(c.path(path), cleaned.join("\n") + "\n").map_err(|e| Failed(format!("Could not update {path}: {e}")))?;
    Ok(b)
}

fn disable_proxy(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let dead: Vec<String> = c.bad.as_array().into_iter().flatten().filter(|p| p["source"] == "/etc/environment").filter_map(|p| p["var"].as_str().map(String::from)).collect();
    if dead.is_empty() {
        return Skipped("The broken proxy is set only for this session, so Autoheal left it alone.".into());
    }
    let is_dead = |l: &str| probes::env_file_proxies(l).iter().any(|(k, _)| dead.contains(k));
    match comment_out(c, j, "disable_proxy", "/etc/environment", is_dead) {
        Ok(b) => Applied(format!("Turned off the broken proxy in /etc/environment (backup: {b}). It takes effect at the next login.")),
        Err(o) => o,
    }
}

fn clean_hosts(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    match comment_out(c, j, "clean_hosts", HOSTS, crate::net::hijacked_line) {
        Ok(b) => Applied(format!("Removed hosts file entries that redirected important websites (backup: {b}).")),
        Err(o) => o,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fake;
    use super::*;
    use crate::journal::EntryStatus;

    fn journal() -> Journal {
        Journal::new("2026-11-27T15:04:05Z-ab12", None)
    }

    #[test]
    fn radio_on_journals_then_unblocks() {
        let f = Fake::new("radio");
        f.file("/sys/class/rfkill/rfkill1/soft", "1").on("nmcli radio wifi on", Ok(""));
        let mut c = f.ctx();
        c.bad = json!({"rfkill": ["rfkill1"], "nm_wifi_off": true});
        let mut j = journal();
        assert!(matches!(radio_on(&mut c, &mut j), Applied(_)));
        assert_eq!(std::fs::read_to_string(f.dir.join("sys/class/rfkill/rfkill1/soft")).unwrap(), "0");
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![cmd(&["rfkill", "block", "1"])] });
        assert_eq!(j.entries[1].undo, Undo::Exec { cmds: vec![cmd(&["nmcli", "radio", "wifi", "off"])] });
        assert_eq!(f.calls(), ["nmcli radio wifi on"]);
    }

    #[test]
    fn dns_reset_restores_old_values_on_undo() {
        let f = Fake::new("dns");
        f.on("nmcli -t -f ipv4.dns,ipv4.ignore-auto-dns connection show id Home", Ok("ipv4.dns:10.9.9.9\nipv4.ignore-auto-dns:yes\n"))
            .on("nmcli connection modify id Home ipv4.dns  ipv4.ignore-auto-dns no", Ok(""))
            .on("nmcli -w 30 connection up id Home", Ok(""));
        let mut c = f.ctx();
        (c.manager, c.conn) = (Manager::NetworkManager, Some("Home".into()));
        let mut j = journal();
        assert!(matches!(reset_dns(&mut c, &mut j), Applied(_)), "{:?}", f.calls());
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0], cmd(&["nmcli", "connection", "modify", "id", "Home", "ipv4.dns", "10.9.9.9", "ipv4.ignore-auto-dns", "yes"]));
        assert_eq!(cmds[1], cmd(&["nmcli", "-w", "30", "connection", "up", "id", "Home"]));
        // Already automatic: nothing to do.
        f.on("nmcli -t -f ipv4.dns,ipv4.ignore-auto-dns connection show id Home", Ok("ipv4.dns:\nipv4.ignore-auto-dns:no\n"));
        assert!(matches!(reset_dns(&mut c, &mut journal()), Skipped(_)));
        // Not NetworkManager: skipped, not failed.
        c.manager = Manager::Networkd;
        assert!(matches!(reset_dns(&mut c, &mut journal()), Skipped(_)));
    }

    #[test]
    fn use_dhcp_failure_reports_failed_with_undo_recorded() {
        let f = Fake::new("dhcp");
        f.on("nmcli -t -f ipv4.addresses,ipv4.gateway,ipv4.method connection show id W", Ok("ipv4.addresses:10.0.0.5/24\nipv4.gateway:10.0.0.254\nipv4.method:manual\n"));
        let mut c = f.ctx();
        (c.manager, c.conn) = (Manager::NetworkManager, Some("W".into()));
        let mut j = journal();
        assert!(matches!(use_dhcp(&mut c, &mut j), Failed(_)), "modify is not mocked, so it fails");
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        assert_eq!(cmds[0], cmd(&["nmcli", "connection", "modify", "id", "W", "ipv4.addresses", "10.0.0.5/24", "ipv4.gateway", "10.0.0.254", "ipv4.method", "manual"]));
    }

    #[test]
    fn routes_removed_with_matching_add_undo() {
        let f = Fake::new("routes");
        f.on("ip route del 0.0.0.0/1 via 10.0.0.66 dev wlan0", Ok("")).on("ip route del blackhole 128.0.0.0/1", Ok(""));
        let mut c = f.ctx();
        c.bad = json!([{"dst": "0.0.0.0/1", "gateway": "10.0.0.66", "dev": "wlan0"}, {"type": "blackhole", "dst": "128.0.0.0/1"}]);
        let mut j = journal();
        assert!(matches!(remove_bad_routes(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![cmd(&["ip", "route", "add", "0.0.0.0/1", "via", "10.0.0.66", "dev", "wlan0"])] });
        assert_eq!(j.entries[1].undo, Undo::Exec { cmds: vec![cmd(&["ip", "route", "add", "blackhole", "128.0.0.0/1"])] });
    }

    #[test]
    fn firewall_rules_and_policies_removed_with_undo() {
        let f = Fake::new("fw");
        f.on("nft delete rule inet filter output handle 7", Ok("")).on("iptables -D OUTPUT -o wlan0 -j DROP", Ok("")).on("iptables -P OUTPUT ACCEPT", Ok(""));
        let mut c = f.ctx();
        c.bad = json!([
            {"nft_rule": {"family": "inet", "table": "filter", "chain": "output", "handle": 7, "expr": [{"drop": null}]}},
            {"iptables_rule": "-A OUTPUT -o wlan0 -j DROP"},
            {"iptables_policy": "DROP"},
        ]);
        let mut j = journal();
        assert!(matches!(disable_block_rules(&mut c, &mut j), Applied(_)), "{:?}", f.calls());
        let Undo::Exec { cmds } = &j.entries[0].undo else { panic!() };
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&cmds[0][3]).unwrap()).unwrap();
        assert_eq!(saved["nftables"][0]["add"]["rule"]["expr"], json!([{"drop": null}]));
        assert_eq!(j.entries[1].undo, Undo::Exec { cmds: vec![cmd(&["iptables", "-I", "OUTPUT", "-o", "wlan0", "-j", "DROP"])] });
        assert_eq!(j.entries[2].undo, Undo::Exec { cmds: vec![cmd(&["iptables", "-P", "OUTPUT", "DROP"])] });
    }

    #[test]
    fn hosts_cleaned_with_backup_and_restorable() {
        use crate::engine::Host;
        let f = Fake::new("hosts");
        let orig = "127.0.0.1 localhost\n10.0.0.1 www.msftconnecttest.com\n";
        f.file("/etc/hosts", orig);
        let mut c = f.ctx();
        let mut j = journal();
        assert!(matches!(clean_hosts(&mut c, &mut j), Applied(_)));
        let now = std::fs::read_to_string(f.dir.join("etc/hosts")).unwrap();
        assert_eq!(now, "127.0.0.1 localhost\n# [autoheal disabled] 10.0.0.1 www.msftconnecttest.com\n");
        c.undo(&j.entries[0].undo.clone()).unwrap();
        assert_eq!(std::fs::read_to_string(f.dir.join("etc/hosts")).unwrap(), orig);
        assert_eq!(j.entries[0].status, EntryStatus::Pending, "engine marks it; fix only records");
    }

    #[test]
    fn proxy_only_etc_environment_is_changed() {
        let f = Fake::new("proxy");
        f.file("/etc/environment", "PATH=\"/usr/bin\"\nhttp_proxy=\"http://127.0.0.1:9\"\n");
        let mut c = f.ctx();
        c.bad = json!([{"source": "environment", "var": "https_proxy", "value": "x:1"}]);
        assert!(matches!(disable_proxy(&mut c, &mut journal()), Skipped(_)));
        c.bad = json!([{"source": "/etc/environment", "var": "http_proxy", "value": "http://127.0.0.1:9"}]);
        assert!(matches!(disable_proxy(&mut c, &mut journal()), Applied(_)));
        let now = std::fs::read_to_string(f.dir.join("etc/environment")).unwrap();
        assert_eq!(now, "PATH=\"/usr/bin\"\n# [autoheal disabled] http_proxy=\"http://127.0.0.1:9\"\n");
    }

    #[test]
    fn connect_wifi_asks_for_password_and_backs_up_old_key() {
        let f = Fake::new("wifi");
        let mut c = f.ctx();
        (c.manager, c.dev) = (Manager::NetworkManager, Some("wlan0".into()));
        c.target = Some(super::super::Net { ssid: "Home".into(), secured: true });
        // No profile, no password yet: ask.
        assert_eq!(connect_wifi(&mut c, &mut journal()), ask("Home"));
        // Profile exists, password given: old key journaled, new one handed over in a passwd-file, never as an argument.
        c.conn = Some("Home".into());
        c.answers.insert("wifi_password".into(), "secret".into());
        let pf = f.dir.join("data/backup/wifi-2026-11-27T150405Z-ab12.passwd");
        let up_key = format!("nmcli -w 30 connection up id Home passwd-file {}", pf.display());
        f.on("nmcli -t -s -f 802-11-wireless-security.psk connection show id Home", Ok("802-11-wireless-security.psk:oldkey\n")).on(&up_key, Ok(""));
        let mut j = journal();
        assert!(matches!(connect_wifi(&mut c, &mut j), Applied(_)), "{:?}", f.calls());
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![modify("Home", &[("802-11-wireless-security.psk", "oldkey")])] });
        assert!(!pf.exists(), "passwd-file removed right after");
        // Wrong password: activation fails on a secured network -> ask again (engine backs the key out).
        f.on(&up_key, Err("exit 4: secrets were required"));
        assert_eq!(connect_wifi(&mut c, &mut journal()), ask("Home"));
        // No profile yet: one is added without the key, then activated with the passwd-file.
        c.conn = None;
        f.on("nmcli connection add type wifi ifname wlan0 con-name Home ssid Home wifi-sec.key-mgmt wpa-psk", Ok("")).on(&up_key, Ok(""));
        let mut j = journal();
        assert!(matches!(connect_wifi(&mut c, &mut j), Applied(_)), "{:?}", f.calls());
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![cmd(&["nmcli", "connection", "delete", "id", "Home"])] });
        assert!(f.calls().iter().all(|a| !a.contains("secret")), "the key is never an argument: {:?}", f.calls());
    }

    #[test]
    fn passwd_file_is_private_and_well_formed() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fake::new("pwfile");
        let pf = f.dir.join("data/backup/wifi-2026-11-27T150405Z-ab12.passwd");
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let mut c = f.ctx();
        let s = seen.clone();
        let p = pf.clone();
        c.exec = Box::new(move |_| {
            *s.borrow_mut() = Some((std::fs::read_to_string(&p).unwrap(), std::fs::metadata(&p).unwrap().permissions().mode() & 0o777));
            Ok(String::new())
        });
        up_with_key(&mut c, &journal(), "Home", "p4ss: word").unwrap();
        assert_eq!(seen.borrow().clone().unwrap(), ("802-11-wireless-security.psk:p4ss: word\n".to_string(), 0o600));
        assert!(!pf.exists());
    }

    #[test]
    fn start_network_manager_undo_matches_previous_state() {
        let f = Fake::new("nm");
        f.on("systemctl enable --now NetworkManager.service", Ok(""));
        let mut c = f.ctx();
        c.bad = json!({"unit": "NetworkManager.service", "enabled": "disabled"});
        let mut j = journal();
        assert!(matches!(start_network_manager(&mut c, &mut j), Applied(_)));
        assert_eq!(j.entries[0].undo, Undo::Exec { cmds: vec![cmd(&["systemctl", "disable", "--now", "NetworkManager.service"])] });
    }
}
