// Lab helper (lab/macos/cat-audio.sh): exact mute and volume of the default sound devices through Core Audio,
// the same properties the engine reads (kAudioDevicePropertyMute, kAudioHardwareServiceDeviceProperty_VirtualMainVolume).
//   ah-audio get                          -> "out <uid> <mute 0|1|-> <volume|->" and the same for "in"
//   ah-audio set <out|in> <uid> mute <0|1> | vol <0..1>
import CoreAudio
import Foundation

func fourcc(_ s: String) -> UInt32 { s.utf8.reduce(0) { $0 << 8 | UInt32($1) } }
let vmvc = fourcc("vmvc")
func addr(_ sel: UInt32, _ scope: UInt32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: sel, mScope: scope, mElement: kAudioObjectPropertyElementMain)
}
func scope(_ dir: String) -> UInt32 { dir == "in" ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput }
func fail(_ m: String) -> Never { FileHandle.standardError.write((m + "\n").data(using: .utf8)!); exit(1) }

func defaultDevice(_ dir: String) -> AudioObjectID? {
    var a = addr(dir == "in" ? kAudioHardwarePropertyDefaultInputDevice : kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal)
    var id = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let st = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &size, &id)
    return st == 0 && id != kAudioObjectUnknown ? id : nil
}
func uid(_ id: AudioObjectID) -> String {
    var a = addr(kAudioDevicePropertyDeviceUID, kAudioObjectPropertyScopeGlobal)
    var s: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    return AudioObjectGetPropertyData(id, &a, 0, nil, &size, &s) == 0 ? (s?.takeRetainedValue() as String? ?? "") : ""
}
func device(uid u: String) -> AudioObjectID? {
    var a = addr(kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal)
    var cf = u as CFString
    var id = AudioObjectID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let st = withUnsafePointer(to: &cf) { AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, UInt32(MemoryLayout<CFString>.size), $0, &size, &id) }
    return st == 0 && id != kAudioObjectUnknown ? id : nil
}
func get<T: BitwiseCopyable>(_ id: AudioObjectID, _ sel: UInt32, _ dir: String, _ v: T) -> T? {
    var a = addr(sel, scope(dir))
    guard AudioObjectHasProperty(id, &a) else { return nil }
    var v = v
    var size = UInt32(MemoryLayout<T>.size)
    return AudioObjectGetPropertyData(id, &a, 0, nil, &size, &v) == 0 ? v : nil
}
func set<T: BitwiseCopyable>(_ id: AudioObjectID, _ sel: UInt32, _ dir: String, _ v: T) {
    var a = addr(sel, scope(dir))
    guard AudioObjectHasProperty(id, &a) else { fail("device has no such control") }
    var v = v
    let st = AudioObjectSetPropertyData(id, &a, 0, nil, UInt32(MemoryLayout<T>.size), &v)
    if st != 0 { fail("Core Audio error \(st)") }
}

let args = CommandLine.arguments
switch args.count > 1 ? args[1] : "" {
case "get":
    for dir in ["out", "in"] {
        guard let id = defaultDevice(dir) else { print("\(dir) - - -"); continue }
        let m = get(id, kAudioDevicePropertyMute, dir, UInt32(0)).map { String($0 != 0 ? 1 : 0) } ?? "-"
        let v = get(id, vmvc, dir, Float32(0)).map { String($0) } ?? "-"
        print("\(dir) \(uid(id)) \(m) \(v)")
    }
case "set" where args.count == 6:
    guard let id = device(uid: args[3]) else { fail("device \(args[3]) not found") }
    switch args[4] {
    case "mute": set(id, kAudioDevicePropertyMute, args[2], UInt32(args[5]) == 1 ? UInt32(1) : UInt32(0))
    case "vol":
        guard let v = Float32(args[5]) else { fail("bad volume") }
        set(id, vmvc, args[2], v)
    default: fail("mute or vol")
    }
default: fail("usage: ah-audio get | set <out|in> <uid> mute <0|1> | vol <0..1>")
}
