//! Internet fixes. Each records its undo in the journal before changing anything; network settings go
//! through `networksetup` (exit code only), the same tool System Settings' changes map to.

use super::probes::{self, HOSTS, PROXY_KINDS};
use super::{Ctx, argv, run, run_all, sc, wifi};
use crate::engine::{Fix, FixOutcome};
use crate::journal::{Journal, Undo};
use crate::NeedsUser;
use FixOutcome::*;
use std::time::Duration;

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "add_wifi_service", description: "Add Wi-Fi back to the Network settings", run: add_wifi_service },
    Fix { name: "enable_wifi_service", description: "Switch the Wi-Fi network service back on", run: enable_wifi_service },
    Fix { name: "radio_on", description: "Switch Wi-Fi on", run: radio_on },
    Fix { name: "connect_wifi", description: "Join the saved Wi-Fi network, asking for the password if needed", run: connect_wifi },
    Fix { name: "use_dhcp", description: "Set Wi-Fi to get its network address automatically (DHCP)", run: use_dhcp },
    Fix { name: "renew_dhcp", description: "Ask the router for a new network address", run: renew_dhcp },
    Fix { name: "remove_bad_routes", description: "Remove network routes that hijack internet traffic", run: remove_bad_routes },
    Fix { name: "disable_packet_filter", description: "Turn off the packet filter (pf) that blocks the internet", run: disable_packet_filter },
    Fix { name: "reset_dns", description: "Set Wi-Fi name lookup (DNS) back to automatic", run: reset_dns },
    Fix { name: "use_public_dns", description: "Use public DNS servers (1.1.1.1, 8.8.8.8) on Wi-Fi", run: use_public_dns },
    Fix { name: "disable_proxy", description: "Turn off a proxy that does not work", run: disable_proxy },
    Fix { name: "clean_hosts", description: "Disable hosts file lines that redirect important websites (backup kept)", run: clean_hosts },
];

fn wait(secs: u64) {
    std::thread::sleep(Duration::from_secs(secs));
}

/// Journal first; a journal we can't write means we don't touch the machine.
macro_rules! record {
    ($j:expr, $fix:expr, $undo:expr) => {
        if let Err(e) = $j.record($fix, $undo) {
            return Failed(format!("Could not save the undo record, so nothing was changed ({e})."));
        }
    };
}

/// Runs argv lists; Applied(done) or Failed naming what failed.
fn apply(cmds: &[Vec<String>], what: &str, done: &str) -> FixOutcome {
    match run_all(cmds) {
        Ok(()) => Applied(done.into()),
        Err(e) => Failed(format!("{what} failed: {e}")),
    }
}

fn ns(args: &[&str]) -> Vec<String> {
    let mut v = argv(&["networksetup"]);
    v.extend(args.iter().map(|s| s.to_string()));
    v
}

fn flush_dns() {
    let _ = run("dscacheutil", &["-flushcache"]);
    let _ = run("killall", &["-HUP", "mDNSResponder"]);
}

fn add_wifi_service(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Ok(w) = c.wifi().cloned() else { return Failed("Wi-Fi hardware not found.".into()) };
    if w.service.is_some() {
        return Skipped("Wi-Fi is already in the Network settings.".into());
    }
    record!(j, "add_wifi_service", Undo::Exec { cmds: vec![ns(&["-removenetworkservice", "Wi-Fi"])] });
    apply(&[ns(&["-createnetworkservice", "Wi-Fi", &w.name])], "Adding Wi-Fi to the Network settings", "Added Wi-Fi back to the Network settings.")
}

fn enable_wifi_service(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let s = match c.service() {
        Ok(s) if !s.enabled => s.clone(),
        Ok(_) => return Skipped("The Wi-Fi network service is already on.".into()),
        Err(e) => return Failed(e),
    };
    record!(j, "enable_wifi_service", Undo::Exec { cmds: vec![ns(&["-setnetworkserviceenabled", &s.name, "off"])] });
    let r = apply(&[ns(&["-setnetworkserviceenabled", &s.name, "on"])], "Switching the Wi-Fi service on", "Switched the Wi-Fi network service back on.");
    wait(5);
    r
}

fn radio_on(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Ok(name) = c.wifi().map(|w| w.name.clone()) else { return Failed("Wi-Fi hardware not found.".into()) };
    record!(j, "radio_on", Undo::Radio { iface: name.clone(), on: false });
    if let Err(e) = wifi::set_power(&name, true) {
        return Failed(format!("Switching Wi-Fi on failed: {e}"));
    }
    wait(5); // lets auto-join pick a saved network
    Applied("Switched Wi-Fi on.".into())
}

fn associated(name: &str, secs: u64) -> bool {
    (0..secs).any(|_| {
        wait(1);
        wifi::info(Some(name)).is_some_and(|i| i.associated)
    })
}

fn connect_wifi(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Ok(name) = c.wifi().map(|w| w.name.clone()) else { return Failed("Wi-Fi hardware not found.".into()) };
    let Some(ssid) = c.target.clone() else { return Skipped("No saved Wi-Fi network to join.".into()) };
    let ask = |prompt: String| NeedsUser(NeedsUser { router: None, kind: "wifi_password".into(), options: vec![], ssid: Some(ssid.clone()), query: None, prompt });
    match c.answers.get("wifi_password").cloned() {
        None => {
            // Joins with the password in the System keychain (exit code says little; the state says it all).
            let _ = run("networksetup", &["-setairportnetwork", &name, &ssid]);
            if associated(&name, 15) {
                Applied(format!("Joined the Wi-Fi network \"{ssid}\"."))
            } else {
                ask(format!("Type the Wi-Fi password for \"{ssid}\""))
            }
        }
        Some(pw) => {
            // A new network becomes a saved one; undo forgets it again. A replaced password can't be put back.
            if !wifi::preferred(&name).contains(&ssid) {
                record!(j, "connect_wifi", Undo::Exec { cmds: vec![ns(&["-removepreferredwirelessnetwork", &name, &ssid])] });
            }
            match wifi::associate(&name, &ssid, &pw) {
                Ok(()) if associated(&name, 15) => Applied(format!("Saved the new password and joined \"{ssid}\".")),
                Err(code) if wifi::is_auth_failure(code) => ask(format!("That password was not accepted. Type the Wi-Fi password for \"{ssid}\" again")),
                Ok(()) => Failed(format!("Joined \"{ssid}\" but the connection dropped again.")),
                Err(code) => Failed(format!("Joining \"{ssid}\" failed (CoreWLAN error {code}).")),
            }
        }
    }
}

/// networksetup commands that restore the Wi-Fi service's current IPv4 configuration.
pub fn ipv4_restore(svc: &str, setup: &serde_json::Value) -> Vec<Vec<String>> {
    let first = |k: &str| setup[k].as_array().and_then(|a| a.first()).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match setup["ConfigMethod"].as_str() {
        Some("Manual") => {
            let router = setup["Router"].as_str().map(String::from).unwrap_or_else(|| first("Addresses"));
            vec![ns(&["-setmanual", svc, &first("Addresses"), &first("SubnetMasks"), &router])]
        }
        Some("INFORM") => vec![ns(&["-setmanualwithdhcprouter", svc, &first("Addresses")])],
        Some("BOOTP") => vec![ns(&["-setbootp", svc])],
        Some("DHCP") => vec![ns(&["-setdhcp", svc])],
        _ => vec![ns(&["-setv4off", svc])],
    }
}

fn use_dhcp(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let s = match c.service() {
        Ok(s) => s.clone(),
        Err(e) => return Failed(e),
    };
    let setup = sc::get(&format!("Setup:/Network/Service/{}/IPv4", s.id));
    if setup["ConfigMethod"] == "DHCP" {
        return Skipped("Wi-Fi already gets its address automatically.".into());
    }
    record!(j, "use_dhcp", Undo::Exec { cmds: ipv4_restore(&s.name, &setup) });
    let r = apply(&[ns(&["-setdhcp", &s.name])], "Switching to an automatic address", "Set Wi-Fi to get its network address automatically.");
    wait(5);
    r
}

/// Nothing to journal: a renewed lease is what the router hands out anyway.
fn renew_dhcp(c: &mut Ctx, _: &mut Journal) -> FixOutcome {
    let Ok(name) = c.wifi().map(|w| w.name.clone()) else { return Failed("Wi-Fi hardware not found.".into()) };
    let r = apply(&[argv(&["ipconfig", "set", &name, "DHCP"])], "Asking for a new address", "Asked the router for a new address.");
    wait(5);
    r
}

fn remove_bad_routes(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let routes: Vec<probes::Route> = serde_json::from_value(c.bad.clone()).unwrap_or_default();
    if routes.is_empty() {
        return Skipped("No bad routes on Wi-Fi.".into());
    }
    let cmd = |op: &str, r: &probes::Route| argv(&["route", "-n", op, "-net", &probes::full_prefix(&r.dest), &r.gw]);
    record!(j, "remove_bad_routes", Undo::Exec { cmds: routes.iter().map(|r| cmd("add", r)).collect() });
    apply(&routes.iter().map(|r| cmd("delete", r)).collect::<Vec<_>>(), "Removing routes", "Removed network routes that sent internet traffic to a dead end.")
}

/// pf is off on a stock Mac; whatever switched it on with a blocking rule is the fault. Undo switches it back on.
fn disable_packet_filter(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    record!(j, "disable_packet_filter", Undo::Exec { cmds: vec![argv(&["pfctl", "-e"])] });
    apply(&[argv(&["pfctl", "-d"])], "Turning off the packet filter", "Turned off a firewall setting that blocked the internet on Wi-Fi.")
}

/// Manually set DNS servers of the Wi-Fi service (empty = automatic).
pub(super) fn manual_dns(id: &str) -> Vec<String> {
    sc::get(&format!("Setup:/Network/Service/{id}/DNS"))["ServerAddresses"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn set_dns(svc: &str, servers: &[String]) -> Vec<String> {
    let mut v = ns(&["-setdnsservers", svc]);
    if servers.is_empty() {
        v.push("Empty".into());
    } else {
        v.extend(servers.iter().cloned());
    }
    v
}

fn reset_dns(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let s = match c.service() {
        Ok(s) => s.clone(),
        Err(e) => return Failed(e),
    };
    let old = manual_dns(&s.id);
    if old.is_empty() {
        return Skipped("DNS is already automatic.".into());
    }
    record!(j, "reset_dns", Undo::Exec { cmds: vec![set_dns(&s.name, &old)] });
    let r = apply(&[set_dns(&s.name, &[])], "Resetting DNS", "Set website name lookup (DNS) back to automatic.");
    flush_dns();
    r
}

fn use_public_dns(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let s = match c.service() {
        Ok(s) => s.clone(),
        Err(e) => return Failed(e),
    };
    record!(j, "use_public_dns", Undo::Exec { cmds: vec![set_dns(&s.name, &manual_dns(&s.id))] });
    let r = apply(&[set_dns(&s.name, &["1.1.1.1".into(), "8.8.8.8".into()])], "Setting DNS", "Switched website name lookup (DNS) to reliable public servers.");
    flush_dns();
    r
}

fn disable_proxy(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let s = match c.service() {
        Ok(s) => s.clone(),
        Err(e) => return Failed(e),
    };
    let flags: Vec<String> = c.bad.as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect();
    // Only flags this module knows go to networksetup.
    let known = |f: &String| f == "-setautoproxystate" || PROXY_KINDS.iter().any(|k| k.0 == f);
    if flags.is_empty() || !flags.iter().all(known) {
        return Skipped("No broken proxy.".into());
    }
    // Host and port stay saved; only the on/off switch changes.
    record!(j, "disable_proxy", Undo::Exec { cmds: flags.iter().map(|f| ns(&[f, &s.name, "on"])).collect() });
    apply(&flags.iter().map(|f| ns(&[f, &s.name, "off"])).collect::<Vec<_>>(), "Turning off the proxy", "Turned off a broken proxy setting that stopped web pages loading.")
}

fn clean_hosts(_: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let Ok(text) = std::fs::read_to_string(HOSTS) else { return Failed("Could not read the hosts file.".into()) };
    let dir = crate::data_dir().join("backup");
    let backup = dir.join(format!("hosts-{}.bak", crate::file_id(&j.run_id)));
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&backup, &text)).is_err() {
        return Failed("Could not back up the hosts file, so it was left alone.".into());
    }
    record!(j, "clean_hosts", Undo::File { path: HOSTS.into(), backup: backup.to_string_lossy().into() });
    let cleaned: Vec<String> = text.lines().map(|l| if probes::hijacked_line(l) { format!("# [autoheal disabled] {l}") } else { l.to_string() }).collect();
    if let Err(e) = std::fs::write(HOSTS, cleaned.join("\n") + "\n") {
        return Failed(format!("Could not update the hosts file: {e}"));
    }
    flush_dns();
    Applied(format!("Removed hosts file entries that redirected important websites (backup: {}).", backup.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ipv4_restore_commands() {
        let m = json!({"ConfigMethod": "Manual", "Addresses": ["10.9.9.9"], "SubnetMasks": ["255.255.255.0"], "Router": "10.9.9.1"});
        assert_eq!(ipv4_restore("Wi-Fi", &m), [ns(&["-setmanual", "Wi-Fi", "10.9.9.9", "255.255.255.0", "10.9.9.1"])]);
        assert_eq!(ipv4_restore("Wi-Fi", &serde_json::Value::Null), [ns(&["-setv4off", "Wi-Fi"])]);
        assert_eq!(ipv4_restore("Wi-Fi", &json!({"ConfigMethod": "INFORM", "Addresses": ["10.0.0.5"]})), [ns(&["-setmanualwithdhcprouter", "Wi-Fi", "10.0.0.5"])]);
    }

    #[test]
    fn dns_commands() {
        assert_eq!(set_dns("Wi-Fi", &[]), ns(&["-setdnsservers", "Wi-Fi", "Empty"]));
        assert_eq!(set_dns("Wi-Fi", &["9.9.9.9".into()]), ns(&["-setdnsservers", "Wi-Fi", "9.9.9.9"]));
    }

    /// Fixes journal before touching anything: with an unwritable journal nothing runs.
    #[test]
    fn no_journal_no_change() {
        let mut c = Ctx::new(None, Default::default());
        c.bad = json!([{"dest": "0/1", "gw": "10.9.9.9", "flags": "UGSc", "netif": "en0"}]);
        let mut j = Journal::new("t", Some("/dev/null/nope".into()));
        assert!(matches!(remove_bad_routes(&mut c, &mut j), Failed(m) if m.starts_with("Could not save the undo record")));
        assert!(matches!(disable_packet_filter(&mut c, &mut j), Failed(_)));
        assert!(j.entries.len() == 2 && j.entries.iter().all(|e| e.status == crate::journal::EntryStatus::Pending));
    }
}
