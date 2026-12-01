// Lab: list the driver store's compatible drivers of one device, and install exactly one of them on it (SetupAPI:
// SetupDiBuildDriverInfoList + DiInstallDevice, the same calls as the engine's win/driver.rs). Admin, from SSH.
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class LabDriver {
    [StructLayout(LayoutKind.Sequential)] public struct DEVINFO { public int cbSize; public Guid ClassGuid; public int DevInst; public IntPtr Reserved; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct DRVINFO {
        public int cbSize; public int DriverType; public IntPtr Reserved;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string Description;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string MfgName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string ProviderName;
        public uint DateLow, DateHigh; public ulong DriverVersion; }
    [DllImport("setupapi.dll", SetLastError = true)] static extern IntPtr SetupDiCreateDeviceInfoList(IntPtr g, IntPtr h);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetupDiOpenDeviceInfoW(IntPtr s, string id, IntPtr h, int f, ref DEVINFO d);
    [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiGetDeviceInstallParamsW(IntPtr s, ref DEVINFO d, byte[] p);
    [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiSetDeviceInstallParamsW(IntPtr s, ref DEVINFO d, byte[] p);
    [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiBuildDriverInfoList(IntPtr s, ref DEVINFO d, int t);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetupDiEnumDriverInfoW(IntPtr s, ref DEVINFO d, int t, int i, ref DRVINFO di);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetupDiGetDriverInfoDetailW(IntPtr s, ref DEVINFO d, ref DRVINFO di, byte[] b, int n, out int req);
    [DllImport("setupapi.dll")] static extern bool SetupDiDestroyDeviceInfoList(IntPtr s);
    [DllImport("newdev.dll", SetLastError = true)] static extern bool DiInstallDevice(IntPtr h, IntPtr s, ref DEVINFO d, ref DRVINFO di, int f, out bool reboot);

    public class Drv { public string Inf; public string Version; public string Provider; public string Description; }

    static string Ver(ulong v) { return (v >> 48) + "." + ((v >> 32) & 0xffff) + "." + ((v >> 16) & 0xffff) + "." + (v & 0xffff); }

    // x64 layouts: SP_DEVINSTALL_PARAMS_W 584 bytes (FlagsEx at 8), SP_DRVINFO_DETAIL_DATA_W 1584 (InfFileName at 544).
    static List<KeyValuePair<Drv, DRVINFO>> Walk(IntPtr s, ref DEVINFO d) {
        var p = new byte[584]; BitConverter.GetBytes(584).CopyTo(p, 0);
        if (SetupDiGetDeviceInstallParamsW(s, ref d, p)) { BitConverter.GetBytes(BitConverter.ToInt32(p, 8) | 0x800).CopyTo(p, 8); SetupDiSetDeviceInstallParamsW(s, ref d, p); }  // DI_FLAGSEX_ALLOWEXCLUDEDDRVS
        if (!SetupDiBuildDriverInfoList(s, ref d, 2)) throw new Exception("SetupDiBuildDriverInfoList " + Marshal.GetLastWin32Error());
        var l = new List<KeyValuePair<Drv, DRVINFO>>();
        for (int i = 0; ; i++) {
            var di = new DRVINFO(); di.cbSize = Marshal.SizeOf(typeof(DRVINFO));
            if (!SetupDiEnumDriverInfoW(s, ref d, 2, i, ref di)) break;
            var b = new byte[1584]; BitConverter.GetBytes(1584).CopyTo(b, 0); int req;
            SetupDiGetDriverInfoDetailW(s, ref d, ref di, b, b.Length, out req);
            string path = System.Text.Encoding.Unicode.GetString(b, 544, 520).Split('\0')[0];
            l.Add(new KeyValuePair<Drv, DRVINFO>(new Drv { Inf = System.IO.Path.GetFileName(path).ToLower(), Version = Ver(di.DriverVersion), Provider = di.ProviderName, Description = di.Description }, di));
        }
        return l;
    }

    static IntPtr Open(string id, ref DEVINFO d) {
        IntPtr s = SetupDiCreateDeviceInfoList(IntPtr.Zero, IntPtr.Zero);
        d.cbSize = Marshal.SizeOf(typeof(DEVINFO));
        if (!SetupDiOpenDeviceInfoW(s, id, IntPtr.Zero, 0, ref d)) { SetupDiDestroyDeviceInfoList(s); throw new Exception("open " + id + ": " + Marshal.GetLastWin32Error()); }
        return s;
    }

    public static Drv[] List(string id) {
        var d = new DEVINFO(); IntPtr s = Open(id, ref d);
        try { var r = new List<Drv>(); foreach (var kv in Walk(s, ref d)) r.Add(kv.Key); return r.ToArray(); } finally { SetupDiDestroyDeviceInfoList(s); }
    }

    // Returns true when a restart is needed.
    public static bool Install(string id, string inf, string version) {
        var d = new DEVINFO(); IntPtr s = Open(id, ref d);
        try {
            foreach (var kv in Walk(s, ref d)) {
                if (kv.Key.Inf == inf.ToLower() && kv.Key.Version == version) {
                    var di = kv.Value; bool reboot;
                    if (!DiInstallDevice(IntPtr.Zero, s, ref d, ref di, 0, out reboot)) throw new Exception("DiInstallDevice " + Marshal.GetLastWin32Error());
                    return reboot;
                }
            }
            throw new Exception(inf + " " + version + " not offered for " + id);
        } finally { SetupDiDestroyDeviceInfoList(s); }
    }
}
