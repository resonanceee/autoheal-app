//! Category "display": the screen. Rotation and which displays show a picture are per-session state: they are read
//! in the signed-in user's session (QueryDisplayConfig, documented) through `fixes::user_code`, and changed there
//! (ChangeDisplaySettingsEx, SetDisplayConfig). Brightness of the built-in screen comes from WMI (WmiMonitorBrightness,
//! documented). Not covered: Night light (no documented way to read or switch it) and display scaling (no documented
//! "recommended" value to compare with).

use super::categories::Part;
use super::fixes::{signed_in, user_code};
use super::{Ctx, ps, ps_json};
use crate::engine::{Fix, FixOutcome, Probe};
use crate::journal::{Journal, Undo};
use crate::winlogic::{self, Screens};
use crate::{Finding, Layer};
use FixOutcome::*;
use serde_json::{Value, json};

pub const RULES: &str = include_str!("../../../../rules/display.toml");

pub const PROBES: &[Probe<Ctx>] = &[
    Probe { name: "display_screens", description: "Checking the screen's orientation and connected displays", run: screens },
    Probe { name: "display_brightness", description: "Checking the screen brightness", run: brightness },
];

/// Quick check: brightness only (rotation and displays need a helper in the user's session: seconds).
pub fn quick_parts() -> Vec<Part> {
    vec![("brightness", BRIGHTNESS.into(), false)]
}

pub fn quick_of(c: &mut Ctx, v: &Value) -> Vec<Finding> {
    brightness_of(c, v["brightness"].clone())
}

pub const FIXES: &[Fix<Ctx>] = &[
    Fix { name: "fix_rotation", description: "Turn the built-in screen back to its normal orientation", run: fix_rotation },
    Fix { name: "extend_display", description: "Show the picture on every connected display (extend)", run: extend },
    Fix { name: "turn_up_brightness", description: "Turn the screen brightness up", run: turn_up },
];

/// C# for the user's session: `Packed()` = winlogic::Screens as an int; `Rotate(dmdo)` sets the primary display's
/// orientation (DMDO_DEFAULT 0 .. DMDO_270 3), swapping width and height when turning by 90 degrees; `Topology(sdc)`.
/// DISPLAYCONFIG_PATH_INFO is 72 bytes, its targetInfo starts at 20: outputTechnology +16, rotation +20,
/// targetAvailable +40. DISPLAYCONFIG_MODE_INFO is 64 bytes.
pub const HELPER: &str = r#"Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class AhDisplay {
  [DllImport("user32.dll")] static extern int GetDisplayConfigBufferSizes(uint f, out uint np, out uint nm);
  [DllImport("user32.dll")] static extern int QueryDisplayConfig(uint f, ref uint np, IntPtr p, ref uint nm, IntPtr m, IntPtr t);
  [DllImport("user32.dll")] static extern int SetDisplayConfig(uint np, IntPtr p, uint nm, IntPtr m, uint f);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct DM {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName; public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
    public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput; public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName; public short dmLogPixels;
    public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency, dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string d, int mode, ref DM dm);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettingsEx(string d, ref DM dm, IntPtr h, uint f, IntPtr l);
  public static int Packed() {
    int rot = 0, active = 0, builtinOn = 0; var avail = new HashSet<string>();
    foreach (uint f in new uint[] { 2, 1 }) {
      uint np, nm; if (GetDisplayConfigBufferSizes(f, out np, out nm) != 0) return 1 << 20;
      IntPtr p = Marshal.AllocHGlobal((int)np * 72), m = Marshal.AllocHGlobal((int)nm * 64);
      try {
        if (QueryDisplayConfig(f, ref np, p, ref nm, m, IntPtr.Zero) != 0) return 1 << 20;
        for (int i = 0; i < np; i++) {
          IntPtr t = p + i * 72 + 20; uint tech = (uint)Marshal.ReadInt32(t, 16);
          bool builtin = tech == 0x80000000u || tech == 6 || tech == 11 || tech == 13;
          if (f == 2) { active++; if (builtin) { builtinOn = 1; rot = Marshal.ReadInt32(t, 20); } }
          else if (Marshal.ReadInt32(t, 40) != 0) avail.Add(Marshal.ReadInt64(t) + ":" + Marshal.ReadInt32(t, 8));
        }
      } finally { Marshal.FreeHGlobal(p); Marshal.FreeHGlobal(m); }
    }
    return (rot & 15) | Math.Min(active, 15) << 4 | Math.Min(avail.Count, 15) << 8 | builtinOn << 12;
  }
  public static int Rotate(int o) {
    var dm = new DM(); dm.dmSize = (short)Marshal.SizeOf(dm);
    if (!EnumDisplaySettings(null, -1, ref dm)) return -1;
    if ((dm.dmDisplayOrientation + o) % 2 == 1) { int w = dm.dmPelsWidth; dm.dmPelsWidth = dm.dmPelsHeight; dm.dmPelsHeight = w; }
    dm.dmDisplayOrientation = o; dm.dmFields = 0x80 | 0x80000 | 0x100000;
    return ChangeDisplaySettingsEx(null, ref dm, IntPtr.Zero, 1, IntPtr.Zero);
  }
  public static int Topology(uint sdc) { return SetDisplayConfig(0, IntPtr.Zero, 0, IntPtr.Zero, 0x80 | sdc); }
}
'@
"#;

/// SetDisplayConfig topologies (SDC_TOPOLOGY_*).
const SDC_INTERNAL: u32 = 1;
const SDC_EXTEND: u32 = 4;
const SDC_EXTERNAL: u32 = 8;

fn rotate_script(dmdo: u32) -> String {
    format!("{HELPER}$r = [AhDisplay]::Rotate({dmdo}); if ($r -ne 0) {{ throw \"ChangeDisplaySettingsEx $r\" }}")
}

fn topology_script(sdc: u32) -> String {
    format!("{HELPER}$r = [AhDisplay]::Topology({sdc}); if ($r -ne 0) {{ throw \"SetDisplayConfig $r\" }}")
}

pub fn read_screens() -> Option<Screens> {
    Screens::decode(user_code(&format!("{HELPER}exit [AhDisplay]::Packed()"))?)
}

fn screens(c: &mut Ctx) -> Vec<Finding> {
    let s = read_screens();
    let ev = json!(s.map(|s| json!({"rotation": s.rotation, "active": s.active, "connected": s.connected, "builtin": s.internal})));
    c.bad = ev.clone();
    let l = Layer::Local;
    vec![match s {
        Some(s) if s.rotated() => Finding::bad("display.rotated", l, "The screen picture is turned sideways or upside down.", ev),
        Some(s) if s.unused_display() => Finding::bad("display.screen_unused", l, "A connected display shows nothing.", ev),
        Some(_) => Finding::ok("display.screens", l, "The screen is the right way up and every connected display is in use.", ev),
        None => Finding::ok("display.screens_unknown", l, "Nobody is signed in, so the screen layout wasn't checked.", ev),
    }]
}

const BRIGHTNESS: &str = "Get-CimInstance -Namespace root\\wmi -ClassName WmiMonitorBrightness -EA SilentlyContinue | ? Active | select -First 1 | % { @{name=$_.InstanceName; level=[int]$_.CurrentBrightness} }";

fn brightness(c: &mut Ctx) -> Vec<Finding> {
    brightness_of(c, ps_json(BRIGHTNESS).unwrap_or_default())
}

/// `quick::brightness`: one WMI read through PowerShell (too costly for more than the 5-minute rounds' pace).
pub fn level() -> Option<f64> {
    ps_json(BRIGHTNESS).ok()?["level"].as_i64().map(|l| l as f64 / 100.0)
}

fn brightness_of(c: &mut Ctx, v: Value) -> Vec<Finding> {
    c.bad = v.clone();
    match v["level"].as_i64() {
        Some(level) if level <= winlogic::DARK => vec![Finding::bad("display.too_dark", Layer::Local, &format!("The screen brightness is at {level}%."), v)],
        Some(_) => vec![Finding::ok("display.brightness", Layer::Local, "The screen brightness is fine.", v)],
        None => vec![Finding::ok("display.brightness_unknown", Layer::Local, "This screen's brightness can't be read by Windows (an external monitor has its own buttons).", v)],
    }
}

fn record(j: &mut Journal, fix: &str, undo: Undo) -> Result<(), FixOutcome> {
    j.record(fix, undo).map(|_| ()).map_err(|e| Failed(format!("Could not save the undo record, so nothing was changed ({e}).")))
}

fn as_user(script: &str) -> Result<(), String> {
    match user_code(script) {
        Some(0) => Ok(()),
        Some(code) => Err(format!("the helper in the user's session ended with {code}")),
        None => Err("the helper did not run in the user's session".into()),
    }
}

/// Also the AI agent's `fix_rotation`. Only when the built-in screen is the one display in use (then it is the
/// primary one, which the helper turns).
fn fix_rotation(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (Some(rot), Some(active)) = (c.bad["rotation"].as_u64(), c.bad["active"].as_u64()) else {
        return Skipped("The screen layout is unknown (nobody signed in?).".into());
    };
    if rot <= 1 {
        return Skipped("The screen is already the right way up.".into());
    }
    if active != 1 || !signed_in() {
        return Skipped("More than one display is in use, so Autoheal leaves the orientation to you.".into());
    }
    // DISPLAYCONFIG_ROTATION 2/3/4 = DMDO_90/180/270 (1/2/3).
    if let Err(e) = record(j, "fix_rotation", Undo::Ps { script: super::fixes::as_user(&rotate_script(rot as u32 - 1)) }) {
        return e;
    }
    if let Err(e) = as_user(&rotate_script(0)) {
        return Failed(format!("Turning the screen back failed: {e}"));
    }
    match read_screens() {
        Some(s) if !s.rotated() => Applied("Turned the screen picture back the right way up.".into()),
        _ => Failed("Tried to turn the screen back, but it is still rotated.".into()),
    }
}

/// Not lab-verified (the lab laptop has no external display).
fn extend(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    if c.bad["connected"].as_u64() <= c.bad["active"].as_u64() {
        return Skipped("Every connected display already shows a picture.".into());
    }
    let back = if c.bad["builtin"] == true { SDC_INTERNAL } else { SDC_EXTERNAL };
    if let Err(e) = record(j, "extend_display", Undo::Ps { script: super::fixes::as_user(&topology_script(back)) }) {
        return e;
    }
    match as_user(&topology_script(SDC_EXTEND)) {
        Ok(()) => Applied("Turned on every connected display (the picture now extends across them).".into()),
        Err(e) => Failed(format!("Switching the displays on failed: {e}")),
    }
}

fn set_brightness(name: &str, level: i64) -> String {
    format!(
        "Get-CimInstance -Namespace root\\wmi -ClassName WmiMonitorBrightnessMethods | ? InstanceName -eq {} | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=[uint32]0; Brightness=[byte]{level}}} | Out-Null",
        super::q(name)
    )
}

fn turn_up(c: &mut Ctx, j: &mut Journal) -> FixOutcome {
    let (Some(name), Some(level)) = (c.bad["name"].as_str().map(String::from), c.bad["level"].as_i64()) else {
        return Skipped("This screen's brightness can't be changed by Windows.".into());
    };
    if level > winlogic::DARK {
        return Skipped("The screen brightness is already fine.".into());
    }
    if let Err(e) = record(j, "turn_up_brightness", Undo::Ps { script: set_brightness(&name, level) }) {
        return e;
    }
    // The user's click: 70%; automatic brightening: low (`quick::AUTO_TO`).
    let to = if c.answers.contains_key(crate::quick::AUTO) { (crate::quick::AUTO_TO * 100.0).round() as i64 } else { 70 };
    if let Err(e) = ps(&set_brightness(&name, to)) {
        return Failed(format!("Turning the brightness up failed: {e}"));
    }
    match ps_json(BRIGHTNESS).unwrap_or_default()["level"].as_i64() {
        Some(l) if l > winlogic::DARK => Applied(format!("Turned the screen brightness up to {l}%.")),
        _ => Failed("Tried to turn the brightness up, but the screen is still dark.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brightness in every shape PowerShell 5.1 gives it: no active monitor prints nothing (null, or {} in a batch).
    #[test]
    fn brightness_takes_every_powershell_shape() {
        let mut c = Ctx::new(None, Default::default());
        for nothing in [json!({}), Value::Null, json!([])] {
            assert_eq!(quick_of(&mut c, &winlogic::ps_clean(json!({"brightness": nothing})))[0].id, "display.brightness_unknown");
        }
        assert_eq!(quick_of(&mut c, &json!({"brightness": {"name": "DISPLAY\\X", "level": 5}}))[0].id, "display.too_dark");
        assert_eq!(quick_of(&mut c, &json!({"brightness": {"name": "DISPLAY\\X", "level": 70}}))[0].id, "display.brightness");
    }
}
