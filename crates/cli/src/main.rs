//! `autoheal`: CLI for the Autoheal engine. Talks to the service over the named pipe (Linux, macOS: its Unix socket), or
//! runs the engine in-process with `--local` (needs an elevated prompt; Linux, macOS: sudo for repairs). Prints DESIGN.md's result JSON with `--json`.

use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "autoheal", version, about = "Finds and fixes internet, sound, printer and slow-computer problems on this computer.")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Out {
    /// Print the result as one JSON object.
    #[arg(long)]
    json: bool,
    /// Run the engine in this process instead of asking the service (needs administrator).
    #[arg(long)]
    local: bool,
}

#[derive(Args)]
struct Target {
    /// `health`: the health sweep. `updates`: the read-only update check, `uptodate`: the read-only "is it up to date"
    /// check of the OS's support, BIOS, drivers, Secure Boot and TPM (both diagnose only).
    #[arg(long, default_value = "internet", value_parser = ["internet", "audio", "printer", "slow", "pointer", "bluetooth", "driver", "camera", "display", "keyboard", "battery", "health", "updates", "uptodate"])]
    category: String,
    /// Only check and change this network adapter (lab mode: keeps Ethernet untouched).
    #[arg(long)]
    iface: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Find what is wrong without changing anything.
    Diagnose {
        #[command(flatten)]
        target: Target,
        /// Internet: also measure the download speed and latency (uses up to about 21 MB of data).
        #[arg(long)]
        speed: bool,
        #[command(flatten)]
        out: Out,
    },
    /// Find what is wrong and fix it.
    Fix {
        #[command(flatten)]
        target: Target,
        /// Answer to a question from an earlier run, e.g. confirm_close_app=yes (repeatable). VALUE `-` reads it
        /// from a line of stdin, so a WiFi password stays out of the process list: wifi_password=-
        #[arg(long, value_name = "KEY=VALUE")]
        answer: Vec<String>,
        #[command(flatten)]
        out: Out,
    },
    /// Run the service's background quick check here (read-only) for one category or all, with how long each took.
    QuickCheck {
        #[arg(long, value_parser = ["internet", "audio", "printer", "slow", "pointer", "bluetooth", "driver", "camera", "display", "keyboard", "battery", "health"])]
        category: Option<String>,
    },
    /// Watch the connection here (read-only, no service): one line per sample on stderr, then the watch's report as
    /// JSON (issue #45). The service's watch is the one the app starts.
    Watch {
        /// How long, at most (the app's watch: 60).
        #[arg(long, default_value_t = 60)]
        minutes: u64,
    },
    /// Undo the changes a fix run made.
    Rollback {
        run_id: String,
        #[command(flatten)]
        out: Out,
    },
    /// Show the report of a run, or all recent runs (newest first).
    Report {
        run_id: Option<String>,
        #[command(flatten)]
        out: Out,
    },
    /// Save the WiFi driver so it can be reinstalled if Windows loses it.
    VaultDrivers {
        #[arg(long)]
        iface: Option<String>,
        #[command(flatten)]
        out: Out,
    },
    /// Manage the background service.
    Service {
        #[arg(value_parser = ["run", "install", "uninstall"])]
        action: String,
    },
    /// Fix a problem described in words: rules first, then the AI agent (needs internet).
    Agent(agent_cmd::AgentArgs),
    /// Score the PowerShell safety filter and judge against a fixture file (eval).
    Judge(agent_cmd::JudgeArgs),
    /// Release gate: play one Ask Autoheal conversation (typed messages and Yes/No answers) on a scripted machine
    /// with the real models, as the service handles each turn (eval/gate.py runs the suite).
    Converse(agent_cmd::ConverseArgs),
    /// Lab: call one agent tool on this PC without a model; journaled, so `rollback <run_id>` undoes it.
    #[cfg(feature = "lab")]
    #[command(hide = true)]
    AgentTool(agent_cmd::ToolArgs),
}

mod agent_cmd;
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))] // used by the service; its test runs everywhere
mod flag;
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))] // used by the service; its test runs everywhere
mod prefs;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod service;
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))] // used by the service; its test runs everywhere
mod telemetry;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // installs only on Linux; its tests run everywhere
mod update;

fn main() {
    let cli = Cli::parse();
    let (method, params, out) = match cli.cmd {
        Cmd::Diagnose { target, speed, out } => {
            let answer = if speed { json!({ autoheal_core::speed::ASK: "1" }) } else { json!({}) };
            ("diagnose", json!({"category": target.category, "iface": target.iface, "answer": answer}), out)
        }
        Cmd::Fix { target, answer, out } => {
            let answers = answers(&answer, &mut std::io::stdin().lock()).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(2);
            });
            ("fix", json!({"category": target.category, "iface": target.iface, "answer": answers}), out)
        }
        Cmd::Watch { minutes } => {
            let stop = std::sync::atomic::AtomicBool::new(false);
            let offset = autoheal_core::watch::utc_offset();
            let samples = autoheal_core::watch::run(&stop, std::time::Duration::from_secs(minutes * 60), |s, d| {
                let w = s.wifi.as_ref().map_or("wired/none".to_string(), |w| format!("assoc={} rssi={:?} noise={:?} tx={:?} ch={:?}", w.associated, w.rssi, w.noise, w.tx_mbps, w.channel));
                eprintln!("{} wifi[{w}] router={:?} internet={}/2 dns={} igd={} drops={}", autoheal_core::watch::clock(s.t, offset), s.gateway, s.internet, s.dns, s.wan.as_ref().map_or("-".into(), |x| format!("connected={} uptime={:?} err={:?}", x.connected, x.uptime_s, x.last_error)), d.len());
            });
            println!("{}", serde_json::to_string_pretty(&autoheal_core::watch::report(&samples, offset, false)).unwrap_or_default());
            return;
        }
        Cmd::QuickCheck { category } => {
            // In this process, not through the service: the service runs these rounds itself (status.flagged).
            let cats: Vec<String> = category.map_or_else(|| autoheal_core::quick::categories().into_iter().map(String::from).collect(), |c| vec![c]);
            // All categories: one prefetch first, as the service's round does; its timings go to stderr.
            if cats.len() > 1 {
                let names: Vec<&str> = cats.iter().map(String::as_str).collect();
                eprintln!("prefetch: {}", autoheal_core::quick::prefetch(&names));
            }
            let out: Vec<Value> = cats
                .into_iter()
                .map(|c| {
                    let t = std::time::Instant::now();
                    let flags = if c == autoheal_core::health::CATEGORY { autoheal_core::health::flags(&autoheal_core::health::items()) } else { autoheal_core::quick::quick_check(&c) };
                    json!({"category": c, "ms": t.elapsed().as_millis() as u64, "flags": flags})
                })
                .collect();
            print(Ok(json!(out)), true);
            return;
        }
        Cmd::Rollback { run_id, out } => ("rollback", json!({"run_id": run_id}), out),
        Cmd::Report { run_id, out } => ("report", json!({"run_id": run_id}), out),
        Cmd::VaultDrivers { iface, out } => ("vault_drivers", json!({"iface": iface}), out),
        Cmd::Service { action } => {
            let r = service(&action);
            print(r, false);
            return;
        }
        Cmd::Agent(a) => {
            let as_json = a.json;
            print(agent_cmd::agent(a), as_json);
            return;
        }
        #[cfg(feature = "lab")]
        Cmd::AgentTool(t) => {
            print(agent_cmd::agent_tool(t), true);
            return;
        }
        Cmd::Judge(j) => {
            print(agent_cmd::judge(j), true);
            return;
        }
        Cmd::Converse(c) => {
            print(agent_cmd::converse(c), true);
            return;
        }
    };
    let mut progress = |step: &str, pct: Option<u8>| match pct {
        Some(p) => eprintln!("[{p:>3}%] {step}"),
        None => eprintln!("[    ] {step}"),
    };
    print(call(method, &params, out.local, &mut progress), out.json);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn call(method: &str, params: &Value, local: bool, progress: &mut dyn FnMut(&str, Option<u8>)) -> Result<Value, String> {
    if local { service::dispatch(method, params, progress, None) } else { service::request(method, params, progress) }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn service(action: &str) -> Result<Value, String> {
    match action {
        "run" => service::run_service().map(|()| Value::Null),
        "install" => service::install(),
        _ => service::uninstall(),
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn call(_: &str, _: &Value, _: bool, _: &mut dyn FnMut(&str, Option<u8>)) -> Result<Value, String> {
    Err("Autoheal runs on Windows, macOS and Linux only.".into())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn service(_: &str) -> Result<Value, String> {
    Err("Autoheal runs on Windows, macOS and Linux only.".into())
}

/// `--answer KEY=VALUE` list as the request's `answer` object; each VALUE `-` takes the next line of `stdin`.
fn answers(list: &[String], stdin: &mut dyn std::io::BufRead) -> Result<serde_json::Map<String, Value>, String> {
    let mut m = serde_json::Map::new();
    for a in list {
        let (k, v) = a.split_once('=').ok_or_else(|| format!("--answer needs KEY=VALUE, got {k:?}", k = a.split('=').next().unwrap_or("")))?;
        let v = if v == "-" {
            let mut line = String::new();
            stdin.read_line(&mut line).map_err(|e| format!("--answer {k}=-: could not read stdin: {e}"))?;
            line.trim_end_matches(['\r', '\n']).to_string()
        } else {
            v.to_string()
        };
        m.insert(k.into(), v.into());
    }
    Ok(m)
}

fn print(r: Result<Value, String>, as_json: bool) {
    match r {
        Ok(Value::Null) => {}
        Ok(v) if as_json => println!("{v}"),
        Ok(v) => println!("{}", human(&v)),
        Err(e) => {
            if as_json {
                println!("{}", json!({"error": e}));
            } else {
                eprintln!("{e}");
            }
            std::process::exit(1);
        }
    }
}

/// Plain text for people: the summary, what to type, what to do. Anything else as JSON.
fn human(v: &Value) -> String {
    if let Some(runs) = v.as_array() {
        return runs.iter().map(|r| format!("{}  {}  {}", r["run_id"].as_str().unwrap_or(""), r["status"].as_str().unwrap_or(""), r["summary"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n");
    }
    let Some(summary) = v["summary"].as_str() else { return serde_json::to_string_pretty(v).unwrap_or_default() };
    let mut s = summary.to_string();
    if let Some(p) = v["needs_user"]["prompt"].as_str() {
        s.push_str(&format!("\n{p}\n(Run again with --answer {}=...)", v["needs_user"]["kind"].as_str().unwrap_or("answer")));
    }
    for step in v["steps_for_user"].as_array().into_iter().flatten() {
        s.push_str(&format!("\n - {}", autoheal_core::i18n::plain(step.as_str().unwrap_or(""))));
    }
    if let Some(tips) = v["tips"].as_array().filter(|t| !t.is_empty()) {
        s.push_str("\nStill not working?");
        for (i, tip) in tips.iter().enumerate() {
            s.push_str(&format!("\n {}. {}", i + 1, autoheal_core::i18n::plain(tip.as_str().unwrap_or(""))));
        }
    }
    if let Some(id) = v["run_id"].as_str().filter(|_| v["actions"].as_array().is_some_and(|a| !a.is_empty())) {
        s.push_str(&format!("\n(To undo: autoheal rollback {id})"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
        let c = Cli::try_parse_from(["autoheal", "fix", "--category", "internet", "--json", "--iface", "Wi-Fi", "--local", "--answer", "wifi_password=a=b"]).unwrap();
        let Cmd::Fix { target, answer, out } = c.cmd else { panic!() };
        assert_eq!((target.iface.as_deref(), answer[0].as_str(), out.json, out.local), (Some("Wi-Fi"), "wifi_password=a=b", true, true));
        assert!(Cli::try_parse_from(["autoheal", "diagnose", "--category", "audio"]).is_ok());
        assert!(Cli::try_parse_from(["autoheal", "diagnose", "--category", "freeform"]).is_err());
        assert!(Cli::try_parse_from(["autoheal", "fix", "--category", "keyboard"]).is_ok());
        assert!(Cli::try_parse_from(["autoheal", "diagnose", "--category", "battery"]).is_ok());
        assert!(Cli::try_parse_from(["autoheal", "quick-check", "--category", "battery"]).is_ok());
        assert!(Cli::try_parse_from(["autoheal", "diagnose", "--category", "health"]).is_ok() && Cli::try_parse_from(["autoheal", "quick-check", "--category", "health"]).is_ok());
        assert!(Cli::try_parse_from(["autoheal", "diagnose", "--category", "updates"]).is_ok() && Cli::try_parse_from(["autoheal", "diagnose", "--category", "uptodate"]).is_ok());
        assert!(Cli::try_parse_from(["autoheal", "quick-check", "--category", "camera"]).is_ok() && Cli::try_parse_from(["autoheal", "quick-check"]).is_ok());
    }

    #[test]
    fn answers_from_stdin() {
        let list = ["wifi_password=-".to_string(), "confirm_close_app=yes".into(), "ssid=a=b".into()];
        let m = answers(&list, &mut std::io::Cursor::new("p4ss word=x\r\nignored\n")).unwrap();
        assert_eq!(json!(m), json!({"wifi_password": "p4ss word=x", "confirm_close_app": "yes", "ssid": "a=b"}));
        assert!(answers(&["secret".to_string()], &mut std::io::empty()).unwrap_err().contains("KEY=VALUE"));
    }

    #[test]
    fn human_text() {
        let r = json!({"run_id": "r1", "summary": "Fixed it.", "needs_user": null, "steps_for_user": ["Unplug the router.", "Click the {ui:wifi} Wi-Fi icon."], "actions": [{}]});
        assert_eq!(human(&r), "Fixed it.\n - Unplug the router.\n - Click the Wi-Fi icon.\n(To undo: autoheal rollback r1)");
        let n = json!({"summary": "Wrong password.", "needs_user": {"kind": "wifi_password", "prompt": "Type it"}, "steps_for_user": [], "actions": []});
        assert_eq!(human(&n), "Wrong password.\nType it\n(Run again with --answer wifi_password=...)");
        let h = json!({"summary": "Bluetooth is on and working", "steps_for_user": [], "tips": ["Charge them.", "Click {ui:bluetooth} Bluetooth."], "actions": []});
        assert_eq!(human(&h), "Bluetooth is on and working\nStill not working?\n 1. Charge them.\n 2. Click Bluetooth.");
    }
}
