# Lab helper for alice's interactive session (run through runui.ps1): screen layout and rotation, accessibility
# toggles (SystemParametersInfo, per user), the foreground keyboard layout, and starting an app as the user.
# These only answer in the user's session; from SSH (session 0) they see session 0's desktop.
#   -Op state                       -> {screens:{rotation,active,connected,builtin}, toggles:{sticky_keys:{on,flags}...}, hkl}
#   -Op rotate -Arg 0|1|2|3         -> DMDO orientation of the primary display (width/height swapped for 90/270)
#   -Op spi -Arg <id>:<on|off>      -> sticky_keys|filter_keys|toggle_keys|mouse_keys|high_contrast, saved to the profile
#   -Op layout -Arg <hkl hex>       -> WM_INPUTLANGCHANGEREQUEST to the foreground window
#   -Op start -Arg <path or uri>    -> Start-Process as the user
#   -Op close -Arg <process name>   -> close that program's windows (WM_CLOSE), never by force
param([Parameter(Mandatory)][string]$Op, [string]$Arg = '', [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class AhLab {
  [DllImport("user32.dll")] static extern int GetDisplayConfigBufferSizes(uint f, out uint np, out uint nm);
  [DllImport("user32.dll")] static extern int QueryDisplayConfig(uint f, ref uint np, IntPtr p, ref uint nm, IntPtr m, IntPtr t);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct DM {
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName; public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
    public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput; public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName; public short dmLogPixels;
    public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency, dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string d, int mode, ref DM dm);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettingsEx(string d, ref DM dm, IntPtr h, uint f, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint a, uint p, [In, Out] uint[] v, uint w);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint t);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  // rotation (DISPLAYCONFIG_ROTATION) of the active built-in screen, active paths, available targets, built-in active
  public static int[] Screens() {
    int rot = 0, active = 0, builtin = 0; var avail = new HashSet<string>();
    foreach (uint f in new uint[] { 2, 1 }) {
      uint np, nm; if (GetDisplayConfigBufferSizes(f, out np, out nm) != 0) return null;
      IntPtr p = Marshal.AllocHGlobal((int)np * 72), m = Marshal.AllocHGlobal((int)nm * 64);
      try {
        if (QueryDisplayConfig(f, ref np, p, ref nm, m, IntPtr.Zero) != 0) return null;
        for (int i = 0; i < np; i++) {
          IntPtr t = p + i * 72 + 20; uint tech = (uint)Marshal.ReadInt32(t, 16);
          bool b = tech == 0x80000000u || tech == 6 || tech == 11 || tech == 13;
          if (f == 2) { active++; if (b) { builtin = 1; rot = Marshal.ReadInt32(t, 20); } }
          else if (Marshal.ReadInt32(t, 40) != 0) avail.Add(Marshal.ReadInt64(t) + ":" + Marshal.ReadInt32(t, 8));
        }
      } finally { Marshal.FreeHGlobal(p); Marshal.FreeHGlobal(m); }
    }
    return new int[] { rot, active, avail.Count, builtin };
  }
  public static int Rotate(int o) {
    var dm = new DM(); dm.dmSize = (short)Marshal.SizeOf(dm);
    if (!EnumDisplaySettings(null, -1, ref dm)) return -1;
    if ((dm.dmDisplayOrientation + o) % 2 == 1) { int w = dm.dmPelsWidth; dm.dmPelsWidth = dm.dmPelsHeight; dm.dmPelsHeight = w; }
    dm.dmDisplayOrientation = o; dm.dmFields = 0x80 | 0x80000 | 0x100000;
    return ChangeDisplaySettingsEx(null, ref dm, IntPtr.Zero, 1, IntPtr.Zero);
  }
}
'@
# SPI_GET* action and struct size in DWORDs (SET = GET + 1; ON bit 0x1 in each).
$Spi = [ordered]@{ sticky_keys = 0x3A, 2; filter_keys = 0x32, 6; toggle_keys = 0x34, 2; mouse_keys = 0x36, 7; high_contrast = 0x42, 4 }
function SpiGet($id) { $g, $n = $Spi[$id]; $v = New-Object UInt32[] $n; $v[0] = 4 * $n; if (-not [AhLab]::SystemParametersInfoW($g, 4 * $n, $v, 0)) { throw "SPI get $id" }; $v }
function Hkl { '{0:x8}' -f ([AhLab]::GetKeyboardLayout([AhLab]::GetWindowThreadProcessId([AhLab]::GetForegroundWindow(), [IntPtr]::Zero)).ToInt64() -band 0xFFFFFFFFL) }
$r = [ordered]@{ ok = $true }
switch ($Op) {
    'state' {
        $s = [AhLab]::Screens()
        $r.screens = if ($s) { [ordered]@{ rotation = $s[0]; active = $s[1]; connected = $s[2]; builtin = [bool]$s[3] } }
        $r.toggles = [ordered]@{}; foreach ($id in $Spi.Keys) { $v = SpiGet $id; $r.toggles[$id] = [ordered]@{ on = [bool]($v[1] -band 1); flags = $v[1] } }
        $r.hkl = Hkl
    }
    'rotate' { $r.result = [AhLab]::Rotate([int]$Arg); if ($r.result -ne 0) { $r.ok = $false } }
    'spi' {
        $id, $state = $Arg.Split(':'); $g, $n = $Spi[$id]; $v = SpiGet $id
        $v[1] = [uint32]$(if ($state -eq 'on') { $v[1] -bor 1 } else { $v[1] -band 4294967294 })
        $r.ok = [AhLab]::SystemParametersInfoW($g + 1, 4 * $n, $v, 3)   # SPIF_UPDATEINIFILE | SPIF_SENDCHANGE
    }
    'layout' { $r.ok = [AhLab]::PostMessageW([AhLab]::GetForegroundWindow(), 0x50, [IntPtr]::Zero, [IntPtr][Convert]::ToInt64($Arg, 16)); Start-Sleep 1; $r.hkl = Hkl }
    'start' { Start-Process $Arg }
    # Asks every window of process name $Arg to close (CloseMainWindow = WM_CLOSE), one window per round, like clicking X.
    'close' { for ($i = 0; $i -lt 10; $i++) { $w = @(Get-Process $Arg -EA 0 | ? MainWindowHandle -ne 0); if (-not $w) { break }; $w | % { $null = $_.CloseMainWindow() }; Start-Sleep 1 } }
}
$r | ConvertTo-Json -Compress -Depth 4 | Set-Content $Out
