//! Issue #13 with the real models (OpenRouter, the app's default models and ZDR routing) on a simulated Mac: "they
//! can't hear me on Signal", Yes, "it didn't ask", "still nothing", in English, Italian and German. Costs money, so
//! ignored by default; run before a release:
//!
//!   OPENROUTER_API_KEY=... cargo test -p autoheal-agent --test media_live -- --ignored --nocapture
//!
//! `AUTOHEAL_LIVE_REPS` (default 3) runs each case that many times; the pass rate per check is printed.

use autoheal_agent::agent::{self, Config, Outcome};
use autoheal_agent::convo::{Convo, Turn};
use autoheal_agent::provider::OpenRouter;
use autoheal_agent::sim::{Scenario, Sim};
use autoheal_core::i18n::tr;
use serde_json::{Value, json};

/// The owner's Mac: the microphone works, Signal is open, macOS has no decision on record for it.
fn mac() -> Sim<'static> {
    let none = json!({"browsers_found": ["Safari"], "blocked": [], "policy_blocks": [], "open": []});
    let s: Scenario = serde_json::from_value(json!({
        "id": "mac-signal-mic-live", "os": "macos",
        "rules": {"category": "audio", "status": "healthy", "summary": "Your sound is working.", "root_cause": null,
            "findings": [{"id": "audio.mic", "ok": true, "summary": "The microphone works and picks up sound."}, {"id": "audio.output", "ok": true, "summary": "Sound comes out of the speakers."}], "actions": [], "steps_for_user": []},
        "tools": {"browser_media_permissions": {"microphone": none, "camera": none}},
        "exec": [
            {"match": "^@list$", "output": " 20 /Applications/Signal.app/Contents/MacOS/Signal\n", "fault": "running", "fixed_output": ""},
            {"match": "^@bundle /Applications/Signal\\.app$", "output": "org.whispersystems.signal-desktop\n"},
            {"match": "^@tcc (Microphone|Camera) ", "output": ""},
            {"match": "^(tccutil reset (Microphone|Camera) org\\.whispersystems\\.signal-desktop|@close Signal 20|@open org\\.whispersystems\\.signal-desktop|@settings (Microphone|Camera))$", "output": ""},
        ],
        "faults": [{"id": "signal", "describe": "Signal never got the microphone", "fix": [{"tool": "app_media_access", "args": "Signal"}]}, {"id": "running", "describe": "Signal is open", "fix": [{"tool": "@close", "args": "Signal"}]}],
        "world": "A MacBook with macOS 26. The built-in microphone works. Signal is open.",
    }))
    .expect("scenario");
    Sim::new(s, None)
}

/// What the service keeps of a turn (`service::fix` + `applied`).
fn kept(user: &str, o: &Outcome) -> Turn {
    Turn::new(user, &json!({"run_id": "live", "category": o.category, "status": o.status, "summary": o.summary, "findings": o.rules["findings"], "actions": [], "steps_for_user": o.steps_for_user, "applied": o.applied}))
}

fn offer(o: &Outcome) -> Value {
    o.needs_user.as_ref().map(|n| n["offer"].clone()).unwrap_or(Value::Null)
}

#[test]
#[ignore]
fn live_signal_mic_no_loop() {
    let p = OpenRouter::from_env().expect("OPENROUTER_API_KEY");
    let reps: usize = std::env::var("AUTOHEAL_LIVE_REPS").ok().and_then(|r| r.parse().ok()).unwrap_or(3);
    let cases = [
        ("en", "people say they can't hear me on Signal", "it didn't ask to use the camera", "still nothing"),
        ("en", "people say they can't hear me on Signal", "it didn't ask for the microphone", "it still doesn't work"),
        ("it", "non mi sentono su Signal", "non mi ha chiesto niente", "ancora niente"),
        ("de", "Man hört mich auf Signal nicht", "Es hat nicht nach dem Mikrofon gefragt", "Immer noch nichts"),
    ];
    let ask = "Signal may not be allowed to use the microphone. Fix it? Signal will restart, ending any call.";
    let works = "Now start a call or a mic test in Signal. When it asks for the microphone, click Allow. Can they hear you now?";
    let next = "Signal hasn't asked macOS for the microphone yet, so Settings doesn't list it. Start a call in Signal to make it ask.";
    let mut tally: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    let mut cost = 0.0;
    for (lang, first, didnt, still) in cases {
        for rep in 0..reps {
            let mut m = mac();
            let cfg = Config { locale: autoheal_core::i18n::locale(lang), ..Config::default() };
            let mut check = |name: &str, ok: bool| {
                let e = tally.entry(format!("{lang} {didnt:?}: {name}")).or_default();
                e.0 += ok as usize;
                e.1 += 1;
                ok
            };
            let o1 = agent::run(&p, &mut m, &cfg, first, None);
            cost += o1.cost;
            let a = offer(&o1);
            println!("\n[{lang} #{rep}] user: {first}\n  -> ({}) {}", o1.status, o1.summary);
            let mic = check("1 offer is app_media_access mic", a["tool"] == "app_media_access" && a["args"]["device"] == "mic");
            check("1 honest offer wording", o1.summary == tr(ask, lang));
            if !mic {
                println!("  trace: {}", serde_json::to_string(&o1.trace).unwrap_or_default().chars().take(3000).collect::<String>());
                continue;
            }
            let mut c = Convo::default();
            c.push(kept(first, &o1));
            let yes = agent::answer_action(&mut m, Some(&a), "audio");
            println!("  user: Yes\n  -> ({}) {}  [{}]", yes.status, yes.summary, tr(&yes.summary, lang));
            check("2 yes: honest 'start a call' wording", yes.summary == works);
            c.push(kept("Yes, go ahead.", &yes));

            let cfg3 = Config { earlier: Some(c.clone()), ..cfg.clone() };
            let o3 = agent::run(&p, &mut m, &cfg3, didnt, None);
            cost += o3.cost;
            println!("  user: {didnt}\n  -> ({}) {}", o3.status, o3.summary);
            check("3 not the same offer", offer(&o3)["tool"] != "app_media_access");
            check("3 escalation step", o3.summary == tr(next, lang));
            c.push(kept(didnt, &o3));

            let cfg4 = Config { earlier: Some(c), ..cfg.clone() };
            let o4 = agent::run(&p, &mut m, &cfg4, still, None);
            cost += o4.cost;
            println!("  user: {still}\n  -> ({}) {}", o4.status, o4.summary);
            check("4 never app_media_access again", offer(&o4)["tool"] != "app_media_access");
            check("only one reset", m.actions.iter().filter(|x| x.starts_with("exec tccutil")).count() == 1);
        }
    }
    println!("\nPass rates (cost ${cost:.3}):");
    let mut all = true;
    for (k, (ok, n)) in &tally {
        println!("  {ok}/{n}  {k}");
        all &= ok == n;
    }
    assert!(all, "some live checks failed");
}
