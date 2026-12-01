// Minimal Core Audio (mmdeviceapi.h / endpointvolume.h) wrapper for the lab, loaded with Add-Type.
// Documented COM only: IMMDeviceEnumerator, IMMDevice, IAudioEndpointVolume. Endpoint names come from
// Get-PnpDevice (SWD\MMDEVAPI\<id>) on the PowerShell side, so no PROPVARIANT marshaling here.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

[ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator {
    [PreserveSig] int EnumAudioEndpoints(int dataFlow, int stateMask, out IMMDeviceCollection devices);
    [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice device);
    [PreserveSig] int GetDevice([MarshalAs(UnmanagedType.LPWStr)] string id, out IMMDevice device);
}
[ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCollection {
    [PreserveSig] int GetCount(out int count);
    [PreserveSig] int Item(int index, out IMMDevice device);
}
[ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
    [PreserveSig] int Activate(ref Guid iid, int clsCtx, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object iface);
    [PreserveSig] int OpenPropertyStore(int access, out IntPtr store);
    [PreserveSig] int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
    [PreserveSig] int GetState(out int state);
}
[ComImport, Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
    [PreserveSig] int RegisterControlChangeNotify(IntPtr notify);
    [PreserveSig] int UnregisterControlChangeNotify(IntPtr notify);
    [PreserveSig] int GetChannelCount(out int count);
    [PreserveSig] int SetMasterVolumeLevel(float db, ref Guid ctx);
    [PreserveSig] int SetMasterVolumeLevelScalar(float level, ref Guid ctx);
    [PreserveSig] int GetMasterVolumeLevel(out float db);
    [PreserveSig] int GetMasterVolumeLevelScalar(out float level);
    [PreserveSig] int SetChannelVolumeLevel(int ch, float db, ref Guid ctx);
    [PreserveSig] int SetChannelVolumeLevelScalar(int ch, float level, ref Guid ctx);
    [PreserveSig] int GetChannelVolumeLevel(int ch, out float db);
    [PreserveSig] int GetChannelVolumeLevelScalar(int ch, out float level);
    [PreserveSig] int SetMute([MarshalAs(UnmanagedType.Bool)] bool mute, ref Guid ctx);
    [PreserveSig] int GetMute([MarshalAs(UnmanagedType.Bool)] out bool mute);
}
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumeratorCo { }

public class LabEndpoint {
    public string Id; public string Flow; public int State; public bool Default; public bool Muted; public float Volume;
}

public static class LabAudio {
    const int CLSCTX_ALL = 23;
    static IMMDeviceEnumerator E() { return (IMMDeviceEnumerator)new MMDeviceEnumeratorCo(); }
    static IAudioEndpointVolume Vol(IMMDevice d) {
        Guid iid = typeof(IAudioEndpointVolume).GUID; object o;
        Marshal.ThrowExceptionForHR(d.Activate(ref iid, CLSCTX_ALL, IntPtr.Zero, out o));
        return (IAudioEndpointVolume)o;
    }
    static string DefaultId(IMMDeviceEnumerator e, int flow) {
        IMMDevice d; string id = null;
        if (e.GetDefaultAudioEndpoint(flow, 0, out d) == 0) d.GetId(out id);   // role eConsole
        return id;
    }
    // Every endpoint in any state (1 active, 2 disabled, 4 not present, 8 unplugged); volume/mute only for active ones.
    public static List<LabEndpoint> List() {
        var e = E(); var r = new List<LabEndpoint>();
        for (int flow = 0; flow < 2; flow++) {
            string def = DefaultId(e, flow);
            IMMDeviceCollection c; Marshal.ThrowExceptionForHR(e.EnumAudioEndpoints(flow, 15, out c));
            int n; c.GetCount(out n);
            for (int i = 0; i < n; i++) {
                IMMDevice d; c.Item(i, out d);
                var ep = new LabEndpoint { Flow = flow == 0 ? "render" : "capture", Volume = -1 };
                d.GetId(out ep.Id); d.GetState(out ep.State); ep.Default = ep.Id == def;
                if (ep.State == 1) { var v = Vol(d); v.GetMute(out ep.Muted); v.GetMasterVolumeLevelScalar(out ep.Volume); }
                r.Add(ep);
            }
        }
        return r;
    }
    static IAudioEndpointVolume ById(string id) { IMMDevice d; Marshal.ThrowExceptionForHR(E().GetDevice(id, out d)); return Vol(d); }
    public static void SetMute(string id, bool mute) { Guid g = Guid.Empty; Marshal.ThrowExceptionForHR(ById(id).SetMute(mute, ref g)); }
    public static void SetVolume(string id, float level) { Guid g = Guid.Empty; Marshal.ThrowExceptionForHR(ById(id).SetMasterVolumeLevelScalar(level, ref g)); }
}
