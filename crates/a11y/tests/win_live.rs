//! Live checks on a Windows PC, in the signed-in user's session (not elevated, like the GUI): Settings' transparency
//! toggle there and back through Undo's path, the outline's labels and account masking, Device Manager (elevated:
//! refused), the Sound applet with a File Explorer window open, the secure desktop refused, the user taking back
//! control by moving the mouse or pressing Esc, and how long each step takes. Ignored by default; the lab runs them
//! through `lab/a11y-win.ps1`. `AUTOHEAL_A11Y_SHOTS=<folder>` saves a screenshot at each step.
#![cfg(all(feature = "platform", windows))]

use autoheal_a11y::{Driver, Platform, outline};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

type D = Driver<dyn Platform + Send>;

fn driver() -> D {
    Driver::new(autoheal_a11y::platform(), "windows")
}

/// The request and how long it took, printed.
fn timed(d: &mut D, req: Value) -> Value {
    let t = Instant::now();
    let r = d.handle(&req);
    eprintln!("{} {} ms: ok {} {}", req["op"], t.elapsed().as_millis(), r["ok"], r["error"]);
    r
}

/// A screenshot of the whole screen, for the report.
fn shot(name: &str) {
    let Ok(dir) = std::env::var("AUTOHEAL_A11Y_SHOTS") else { return };
    let path = format!("{dir}\\{name}.png");
    let ps = format!(
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[Windows.Forms.SystemInformation]::VirtualScreen; $i=New-Object Drawing.Bitmap $b.Width,$b.Height; $g=[Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Left,$b.Top,0,0,$i.Size); $i.Save('{path}')"
    );
    let _ = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", &ps]).status();
}

const TRANSPARENCY: &str = r"(?i)transparen|trasparen|прозрачн";

fn toggle_state(d: &mut D, label: &str) -> Option<bool> {
    let full = d.handle(&json!({"op": "read", "full": true}));
    full["outline"].as_str().unwrap_or("").lines().filter_map(outline::parse).find(|l| l.word == "toggle" && l.label == label).and_then(|l| l.on)
}

/// Settings > Personalization > Colors: the transparency toggle switched, checked, and put back the way Undo does it
/// (a fresh driver given only the act's undo record). A guard puts it back on any failure.
#[test]
#[ignore]
fn transparency_round_trip_and_undo() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "settings", "page": "colors"}));
    assert_eq!(o["ok"], true, "{o}");
    let text = o["outline"].as_str().unwrap();
    eprintln!("{} lines", text.lines().count());
    let re = regex::Regex::new(TRANSPARENCY).unwrap();
    let l = text.lines().filter_map(outline::parse).find(|l| l.word == "toggle" && re.is_match(&l.label)).expect("a transparency toggle");
    let was = l.on.expect("on/off");
    eprintln!("[{}] toggle {:?} {}", l.r, l.label, if was { "on" } else { "off" });
    shot("01-colors-before");
    struct Back<'a>(&'a mut D, String, bool);
    impl Drop for Back<'_> {
        fn drop(&mut self) {
            if toggle_state(self.0, &self.1) != Some(self.2) {
                let r = self.0.handle(&json!({"op": "open", "app": "settings", "page": "colors"}));
                let l = r["outline"].as_str().unwrap_or("").lines().filter_map(outline::parse).find(|x| x.label == self.1);
                if let Some(l) = l {
                    self.0.handle(&json!({"op": "act", "ref": l.r, "action": "toggle"}));
                }
                eprintln!("guard restored: {}", toggle_state(self.0, &self.1) == Some(self.2));
            }
        }
    }
    let g = Back(&mut d, l.label.clone(), was);
    let a = timed(g.0, json!({"op": "act", "ref": l.r, "action": "toggle"}));
    eprintln!("now: {} | change {} | undo {}", a["now"], a["change"], a["undo"]);
    assert_eq!(a["ok"], true, "{a}");
    assert_eq!(toggle_state(g.0, &l.label), Some(!was), "the window does not show the new state");
    shot("02-colors-toggled");
    assert_eq!(a["change"], "reversible");
    let mut later = driver();
    let u = timed(&mut later, json!({"op": "undo", "restore": a["undo"]}));
    assert_eq!(u["ok"], true, "{u}");
    assert_eq!(toggle_state(g.0, &l.label), Some(was), "Undo did not put it back");
    shot("03-colors-undone");
    eprintln!("round trip ok (back through undo)");
}

/// Settings' start page: every control labelled, the user's name and Microsoft account masked.
#[test]
#[ignore]
fn labels_and_account_masking() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "settings", "page": ""}));
    assert_eq!(o["ok"], true, "{o}");
    let text = o["outline"].as_str().unwrap();
    shot("04-settings-home");
    let me = d.p.identity();
    let folded = outline::fold(text);
    let full_name = me.iter().map(|n| outline::fold(n)).filter(|n| n.contains(' ')).any(|n| folded.contains(&n));
    let email = regex::Regex::new(r"[\w.+-]+@[\w-]+(\.[\w-]+)+").unwrap().is_match(text);
    let unlabelled = text.lines().filter(|l| l.contains(" \"\"")).count();
    let masked = text.lines().filter(|l| l.contains("[account]")).count();
    eprintln!("{} lines, {masked} [account] lines, unlabelled {unlabelled}, full name shown {full_name}, email shown {email}", text.lines().count());
    // The outline without anything personal (checked above): the lines that act, for the labels' evidence.
    for l in text.lines().filter(|l| l.trim_start().starts_with('[')).take(40) {
        eprintln!("  {l}");
    }
    assert!(!full_name && !email && unlabelled == 0);
    assert!(text.lines().all(|l| !outline::personal(l, &me)), "a line names the user");
}

/// Device Manager runs elevated for an administrator: refused, never read.
#[test]
#[ignore]
fn device_manager() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "device_manager"}));
    eprintln!("device manager: ok {} error {} message {}", o["ok"], o["error"], o["message"]);
    shot("05-device-manager");
    if o["ok"] == true {
        eprintln!("{}", o["outline"].as_str().unwrap_or("").lines().take(30).collect::<Vec<_>>().join("\n"));
    } else {
        assert_eq!(o["error"], "elevated", "{o}");
        assert!(o.get("outline").is_none());
    }
}

/// The Sound applet opens and is read while a File Explorer window is open (that one is never read).
#[test]
#[ignore]
fn sound_applet_with_explorer_open() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "control_panel", "page": "Microsoft.Sound"}));
    assert_eq!(o["ok"], true, "{o}");
    let text = o["outline"].as_str().unwrap();
    shot("06-sound-applet");
    eprintln!("{}", text.lines().take(30).collect::<Vec<_>>().join("\n"));
    assert!(!text.lines().next().unwrap_or("").to_lowercase().contains("explor"), "read the Explorer window");
}

/// A UAC prompt (the secure desktop) is refused; the lab cancels the prompt from outside.
#[test]
#[ignore]
fn secure_desktop_refused() {
    let mut d = driver();
    assert_eq!(timed(&mut d, json!({"op": "open", "app": "settings", "page": "display"}))["ok"], true);
    let _uac = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", "Start-Process cmd.exe -ArgumentList '/c exit' -Verb RunAs"]).spawn();
    let end = Instant::now() + Duration::from_secs(20);
    let mut got = Value::Null;
    while Instant::now() < end {
        got = d.handle(&json!({"op": "read"}));
        if got["error"] == "secure_desktop" {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    eprintln!("during the UAC prompt: ok {} error {} message {}", got["ok"], got["error"], got["message"]);
    // Back on the user's desktop once the lab cancelled the prompt.
    let end = Instant::now() + Duration::from_secs(90);
    let mut after = Value::Null;
    while Instant::now() < end {
        after = d.handle(&json!({"op": "read"}));
        if after["ok"] == true {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!("after the prompt: ok {} error {}", after["ok"], after["error"]);
    shot("07-after-uac");
    assert_eq!(got["error"], "secure_desktop");
}

/// The GUI's watch (app/src-tauri/src/a11y.rs `watch`): the pointer moved or Esc down stops the driver.
fn watch(d: &D) -> Arc<AtomicBool> {
    let stop = d.stop.clone();
    let alive = Arc::new(AtomicBool::new(true));
    let a = alive.clone();
    std::thread::spawn(move || {
        let p = autoheal_a11y::platform();
        std::thread::sleep(Duration::from_millis(500));
        let start = p.pointer();
        while a.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
            let moved = matches!((start, p.pointer()), (Some(a), Some(b)) if (a.0 - b.0).abs() + (a.1 - b.1).abs() > 4.0);
            if moved || p.esc_down() {
                stop.store(true, Ordering::SeqCst);
                return;
            }
        }
    });
    alive
}

#[test]
#[ignore]
fn takeover_by_mouse_and_esc() {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, VK_ESCAPE, keybd_event};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
    // The mouse.
    let mut d = driver();
    assert_eq!(timed(&mut d, json!({"op": "open", "app": "settings", "page": "colors"}))["ok"], true);
    let alive = watch(&d);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(d.handle(&json!({"op": "read"}))["ok"], true, "nothing moved yet");
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.unwrap();
    let t = Instant::now();
    unsafe { SetCursorPos(p.x + 60, p.y + 40) }.unwrap();
    while !d.stop.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let r = d.handle(&json!({"op": "act", "ref": "c1", "action": "toggle"}));
    eprintln!("mouse moved: stopped after {} ms; next act: {} {}", t.elapsed().as_millis(), r["error"], r["message"]);
    assert_eq!(r["error"], "user_took_control");
    alive.store(false, Ordering::SeqCst);
    unsafe { SetCursorPos(p.x, p.y) }.unwrap();
    // Esc.
    let mut d = driver();
    assert_eq!(timed(&mut d, json!({"op": "open", "app": "settings", "page": "colors"}))["ok"], true);
    let alive = watch(&d);
    std::thread::sleep(Duration::from_millis(1000));
    let t = Instant::now();
    unsafe { keybd_event(VK_ESCAPE.0 as u8, 0, Default::default(), 0) };
    while !d.stop.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    unsafe { keybd_event(VK_ESCAPE.0 as u8, 0, KEYEVENTF_KEYUP, 0) };
    let r = d.handle(&json!({"op": "read"}));
    eprintln!("Esc: stopped after {} ms; next read: {}", t.elapsed().as_millis(), r["error"]);
    assert_eq!(r["error"], "user_took_control");
    alive.store(false, Ordering::SeqCst);
}

/// Read only: Settings > Personalization > Colors as the model gets it (the Windows re-run: "switch apps
/// to light mode" made no act at all).
#[test]
#[ignore]
fn colors_outline() {
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "settings", "page": "colors"}));
    eprintln!("{}", o["outline"].as_str().unwrap_or(&o.to_string()));
}

/// HKCU's colour mode: (AppsUseLightTheme, SystemUsesLightTheme), 1 = light.
fn theme() -> (u32, u32) {
    let q = |v: &str| {
        let out = std::process::Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", v]).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).to_string();
        s.split_whitespace().last().and_then(|x| u32::from_str_radix(x.trim_start_matches("0x"), 16).ok())
    };
    (q("AppsUseLightTheme").unwrap_or(1), q("SystemUsesLightTheme").unwrap_or(1))
}

fn set_theme((apps, system): (u32, u32)) {
    for (v, x) in [("AppsUseLightTheme", apps), ("SystemUsesLightTheme", system)] {
        let _ = std::process::Command::new("reg").args(["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", v, "/t", "REG_DWORD", "/d", &x.to_string(), "/f"]).status();
    }
}

/// The apps-only light mode as the rule does it (Windows re-run): Choose your mode set to Custom, then the
/// app mode list to Light, the registry read back (apps light, Windows as it was), then both put back by their undo
/// records through a fresh driver, newest first. A guard writes the registry values back on any failure.
#[test]
#[ignore]
fn apps_light_and_undo() {
    let before = theme();
    eprintln!("before apps_light={} windows_light={}", before.0, before.1);
    struct Back((u32, u32));
    impl Drop for Back {
        fn drop(&mut self) {
            if theme() != self.0 {
                eprintln!("guard: registry put back");
                set_theme(self.0);
            }
        }
    }
    let _g = Back(before);
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "settings", "page": "colors"}));
    let text = o["outline"].as_str().unwrap_or("").to_string();
    let lists = |t: &str| t.lines().filter_map(outline::parse).filter(|l| l.word == "list box").collect::<Vec<_>>();
    let mode = lists(&text).into_iter().next().expect("a list box");
    eprintln!("mode list {:?} = {:?}", mode.label, mode.value);
    let a = timed(&mut d, json!({"op": "act", "ref": mode.r, "action": "select", "value": "Custom"}));
    eprintln!("custom: {a}");
    let full = d.handle(&json!({"op": "read", "full": true}));
    let all = lists(full["outline"].as_str().unwrap_or(""));
    eprintln!("lists now: {:?}", all.iter().map(|l| (l.r.clone(), l.label.clone(), l.value.clone())).collect::<Vec<_>>());
    let app = all.iter().find(|l| regex::Regex::new(r"(?i)app").unwrap().is_match(&l.label)).expect("the app mode list");
    let b = timed(&mut d, json!({"op": "act", "ref": app.r, "action": "select", "value": "Light"}));
    eprintln!("app light: {b}");
    std::thread::sleep(Duration::from_secs(2));
    let mid = theme();
    eprintln!("after apps_light={} windows_light={}", mid.0, mid.1);
    shot("10-apps-light");
    let mut u = driver();
    for r in [&b["undo"], &a["undo"]] {
        let back = timed(&mut u, json!({"op": "undo", "restore": r}));
        eprintln!("undo: {back}");
    }
    std::thread::sleep(Duration::from_secs(2));
    let end = theme();
    eprintln!("end apps_light={} windows_light={}", end.0, end.1);
    assert_eq!((mid.0, mid.1), (1, before.1), "apps light, Windows as it was");
    assert_eq!(end, before, "undone");
}

/// The titles of Notepad's windows open now.
fn notepads() -> Vec<String> {
    let ps = "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes; $A=[Windows.Automation.AutomationElement]; $c=New-Object Windows.Automation.PropertyCondition($A::ClassNameProperty,'Notepad'); $A::RootElement.FindAll([Windows.Automation.TreeScope]::Children,$c) | ForEach-Object { $_.Current.Name }";
    let out = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", ps]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

/// The Windows re-run: Notepad not running restores its last window, titled after a file; the first open
/// found no window and the second started another one. Now the open reads the restored window, and opening it again
/// starts none. Only when Notepad isn't running (a running one may hold unsaved work); its windows are closed after.
#[test]
#[ignore]
fn notepad_first_launch_reads_the_restored_window() {
    if !notepads().is_empty() {
        eprintln!("Notepad is running: skipped");
        return;
    }
    let mut d = driver();
    let o = timed(&mut d, json!({"op": "open", "app": "app", "page": "Notepad"}));
    let first = notepads();
    let again = timed(&mut d, json!({"op": "open", "app": "app", "page": "Notepad"}));
    let second = notepads();
    eprintln!("open: ok {} {}; windows {:?}; again: ok {}; windows {:?}", o["ok"], o["error"], first, again["ok"], second);
    shot("20-notepad");
    let close = "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes; $A=[Windows.Automation.AutomationElement]; $c=New-Object Windows.Automation.PropertyCondition($A::ClassNameProperty,'Notepad'); $A::RootElement.FindAll([Windows.Automation.TreeScope]::Children,$c) | ForEach-Object { $_.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close() }";
    let _ = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", close]).status();
    assert_eq!(o["ok"], true, "{o}");
    assert_eq!(again["ok"], true, "{again}");
    assert_eq!(first.len(), second.len(), "no second window");
}
