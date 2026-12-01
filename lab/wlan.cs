// Minimal wlanapi.dll wrapper for lab.ps1 (loaded with Add-Type). Return codes are Win32 errors (0 = ok, 5 = access denied).
// Used instead of netsh because netsh output is localized and its exit code is 0 even on "access denied" under SYSTEM.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class LabWlan {
    [StructLayout(LayoutKind.Sequential)]
    struct DOT11_SSID { public uint Len; [MarshalAs(UnmanagedType.ByValArray, SizeConst = 32)] public byte[] Ssid; }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct WLAN_AVAILABLE_NETWORK {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string ProfileName;
        public DOT11_SSID Ssid; public int BssType; public uint NumBssids; public bool Connectable; public uint NotConnectableReason;
        public uint NumPhyTypes; [MarshalAs(UnmanagedType.ByValArray, SizeConst = 8)] public int[] PhyTypes; public bool MorePhyTypes;
        public uint SignalQuality; public bool SecurityEnabled; public int AuthAlgo; public int CipherAlgo; public uint Flags; public uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct WLAN_CONNECTION_PARAMETERS { public int Mode; public string Profile; public IntPtr Ssid; public IntPtr Bssids; public int BssType; public uint Flags; }

    [StructLayout(LayoutKind.Sequential)]
    public struct PHY_RADIO { public uint PhyIndex; public uint Software; public uint Hardware; } // DOT11_RADIO_STATE: 1 on, 2 off

    [DllImport("wlanapi.dll")] static extern int WlanOpenHandle(uint v, IntPtr r, out uint neg, out IntPtr h);
    [DllImport("wlanapi.dll")] static extern int WlanCloseHandle(IntPtr h, IntPtr r);
    [DllImport("wlanapi.dll")] static extern int WlanScan(IntPtr h, ref Guid g, IntPtr ssid, IntPtr ie, IntPtr r);
    [DllImport("wlanapi.dll")] static extern int WlanGetAvailableNetworkList(IntPtr h, ref Guid g, uint flags, IntPtr r, out IntPtr list);
    [DllImport("wlanapi.dll")] static extern int WlanConnect(IntPtr h, ref Guid g, ref WLAN_CONNECTION_PARAMETERS p, IntPtr r);
    [DllImport("wlanapi.dll")] static extern int WlanQueryInterface(IntPtr h, ref Guid g, int op, IntPtr r, out uint size, out IntPtr data, IntPtr type);
    [DllImport("wlanapi.dll")] static extern int WlanSetInterface(IntPtr h, ref Guid g, int op, uint size, ref PHY_RADIO data, IntPtr r);
    [DllImport("wlanapi.dll")] static extern void WlanFreeMemory(IntPtr p);

    static IntPtr Open() { IntPtr h; uint n; int rc = WlanOpenHandle(2, IntPtr.Zero, out n, out h); if (rc != 0) throw new System.ComponentModel.Win32Exception(rc); return h; }

    // Triggers a scan, waits, returns rc of the network list call; visible SSIDs go to 'ssids' as "ssid|signal|profileName".
    public static int Networks(Guid g, bool scan, List<string> ssids) {
        IntPtr h = Open();
        try {
            if (scan) { WlanScan(h, ref g, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero); System.Threading.Thread.Sleep(4000); }
            IntPtr l; int rc = WlanGetAvailableNetworkList(h, ref g, 0, IntPtr.Zero, out l);
            if (rc != 0) return rc;
            int n = Marshal.ReadInt32(l); int size = Marshal.SizeOf(typeof(WLAN_AVAILABLE_NETWORK));
            for (int i = 0; i < n; i++) {
                var net = (WLAN_AVAILABLE_NETWORK)Marshal.PtrToStructure(new IntPtr(l.ToInt64() + 8 + i * size), typeof(WLAN_AVAILABLE_NETWORK));
                ssids.Add(System.Text.Encoding.UTF8.GetString(net.Ssid.Ssid, 0, (int)net.Ssid.Len) + "|" + net.SignalQuality + "|" + net.ProfileName);
            }
            WlanFreeMemory(l); return 0;
        } finally { WlanCloseHandle(h, IntPtr.Zero); }
    }

    public static int Connect(Guid g, string profile) {
        IntPtr h = Open();
        try { var p = new WLAN_CONNECTION_PARAMETERS { Mode = 0, Profile = profile, BssType = 1 }; return WlanConnect(h, ref g, ref p, IntPtr.Zero); }
        finally { WlanCloseHandle(h, IntPtr.Zero); }
    }

    // wlan_intf_opcode_current_connection = 7 (location-gated). Connected SSID, or null (not connected / access denied).
    public static string Ssid(Guid g) {
        IntPtr h = Open();
        try {
            uint size; IntPtr d; if (WlanQueryInterface(h, ref g, 7, IntPtr.Zero, out size, out d, IntPtr.Zero) != 0) return null;
            // WLAN_CONNECTION_ATTRIBUTES: state(4) + mode(4) + profile WCHAR[256](512) -> DOT11_SSID at offset 520.
            int len = Marshal.ReadInt32(d, 520); byte[] b = new byte[len]; Marshal.Copy(new IntPtr(d.ToInt64() + 524), b, 0, len);
            WlanFreeMemory(d); return System.Text.Encoding.UTF8.GetString(b);
        } finally { WlanCloseHandle(h, IntPtr.Zero); }
    }

    // wlan_intf_opcode_radio_state = 4. Returns per-PHY "software/hardware" states (1 on, 2 off).
    public static PHY_RADIO[] Radio(Guid g) {
        IntPtr h = Open();
        try {
            uint size; IntPtr d; int rc = WlanQueryInterface(h, ref g, 4, IntPtr.Zero, out size, out d, IntPtr.Zero);
            if (rc != 0) throw new System.ComponentModel.Win32Exception(rc);
            int n = Marshal.ReadInt32(d); var r = new PHY_RADIO[n];
            for (int i = 0; i < n; i++) r[i] = (PHY_RADIO)Marshal.PtrToStructure(new IntPtr(d.ToInt64() + 4 + i * 12), typeof(PHY_RADIO));
            WlanFreeMemory(d); return r;
        } finally { WlanCloseHandle(h, IntPtr.Zero); }
    }

    // Sets the software radio of every PHY; on = true -> DOT11_RADIO_STATE on (1), else off (2).
    public static int SetRadio(Guid g, bool on) {
        IntPtr h = Open();
        try {
            int rc = 0;
            foreach (var p in Radio(g)) { var s = new PHY_RADIO { PhyIndex = p.PhyIndex, Software = on ? 1u : 2u, Hardware = p.Hardware }; rc = WlanSetInterface(h, ref g, 4, 12, ref s, IntPtr.Zero); if (rc != 0) break; }
            return rc;
        } finally { WlanCloseHandle(h, IntPtr.Zero); }
    }
}
