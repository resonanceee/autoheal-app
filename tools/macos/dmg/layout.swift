// Writes the Finder layout of a mounted read-write DMG volume into its .DS_Store: icon view, no toolbar or sidebar, the
// window size, 128 pt icons, a background picture and where each icon sits. Finder writes this file when told to over
// Apple Events, which needs an Automation permission a headless build doesn't have, so it is written directly here, in
// the format Finder writes and reads (Bud1 buddy allocator holding one B-tree leaf; field reference:
// https://metacpan.org/dist/Mac-Finder-DSStore/view/DSStoreFormat.pod, alias v2 as in the mac_alias Python module).
// The background is referenced twice, as Finder itself does: a bookmark (pBBk) and a classic alias (icvp).
//
// usage: swift layout.swift <volume> <background, relative to the volume> <width> <height> (<name> <x> <y>)...
import Foundation

let args = CommandLine.arguments
guard args.count >= 8, (args.count - 5) % 3 == 0, let width = Int(args[3]), let height = Int(args[4]) else {
    FileHandle.standardError.write("usage: swift layout.swift <volume> <background> <width> <height> (<name> <x> <y>)...\n".data(using: .utf8)!)
    exit(2)
}
let volume = URL(fileURLWithPath: args[1], isDirectory: true)
let bgRel = args[2]
let bg = volume.appendingPathComponent(bgRel)

func be16(_ v: UInt16) -> Data { withUnsafeBytes(of: v.bigEndian) { Data($0) } }
func be32(_ v: UInt32) -> Data { withUnsafeBytes(of: v.bigEndian) { Data($0) } }
func utf16(_ s: String) -> Data { Data(s.utf16.flatMap { [UInt8($0 >> 8), UInt8($0 & 0xff)] }) }
/// A Pascal string in a fixed-size field (`size` bytes including the length byte).
func pascal(_ s: String, _ size: Int) -> Data {
    let b = Data(s.utf8.prefix(size - 1))
    return Data([UInt8(b.count)]) + b + Data(count: size - 1 - b.count)
}
func plist(_ d: [String: Any]) -> Data { try! PropertyListSerialization.data(fromPropertyList: d, format: .binary, options: 0) }
func fail(_ m: String) -> Never { FileHandle.standardError.write("layout.swift: \(m)\n".data(using: .utf8)!); exit(1) }

/// Seconds since 1904-01-01 (the classic Mac OS epoch).
func macTime(_ d: Date) -> UInt32 { UInt32(d.timeIntervalSince1970 + 2_082_844_800) }

/// Alias record version 2, the minimal fields Finder resolves a background picture by (volume name and date, the file's
/// and its folder's catalog node IDs, the paths).
func alias(_ file: URL) -> Data {
    let v = try! volume.resourceValues(forKeys: [.volumeNameKey, .volumeCreationDateKey])
    let fv = try! file.resourceValues(forKeys: [.creationDateKey])
    let cnid = { (u: URL) -> UInt32 in
        guard let n = (try? FileManager.default.attributesOfItem(atPath: u.path))?[.systemFileNumber] as? NSNumber else { fail("no file number for \(u.path)") }
        return n.uint32Value // HFS+: the catalog node ID
    }
    let volName = v.volumeName!, name = file.lastPathComponent, folder = file.deletingLastPathComponent()
    var a = Data(count: 4) + be16(0) + be16(2) // creator, length (set below), version 2
    a += be16(0) + pascal(volName, 28) + be32(macTime(v.volumeCreationDate!)) + Data("H+".utf8) + be16(5) // file, HFS+, ejectable
    a += be32(cnid(folder)) + pascal(name, 64) + be32(cnid(file)) + be32(macTime(fv.creationDate!))
    a += Data(count: 8) + be16(0xFFFF) + be16(0xFFFF) + be32(0) + Data(count: 2) + Data(count: 10)
    func tag(_ t: UInt16, _ d: Data) {
        a += be16(t) + be16(UInt16(d.count)) + d
        if d.count % 2 == 1 { a += Data([0]) }
    }
    tag(0, Data(folder.lastPathComponent.utf8))
    tag(1, be32(cnid(folder)))
    tag(2, Data((volName + ":" + bgRel.split(separator: "/").joined(separator: ":")).utf8))
    tag(14, be16(UInt16(name.utf16.count)) + utf16(name))
    tag(15, be16(UInt16(volName.utf16.count)) + utf16(volName))
    tag(18, Data(("/" + bgRel).utf8))
    tag(19, Data(volume.path.utf8))
    a += be16(0xFFFF) + be16(0)
    a.replaceSubrange(4..<6, with: be16(UInt16(a.count)))
    return a
}

struct Record { let name: String; let code: String; let type: String; let value: Data }
let blob = { (d: Data) in be32(UInt32(d.count)) + d }
let bookmark = try! bg.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
var records = [
    Record(name: ".", code: "bwsp", type: "blob", value: blob(plist([
        "ContainerShowSidebar": false, "PreviewPaneVisibility": false, "ShowPathbar": false, "ShowSidebar": false,
        "ShowStatusBar": false, "ShowTabView": false, "ShowToolbar": false, "SidebarWidth": 0,
        // The title bar is part of the bounds: the content area is then the background picture's size.
        "WindowBounds": "{{200, 120}, {\(width), \(height + 28)}}",
    ]))),
    Record(name: ".", code: "icvp", type: "blob", value: blob(plist([
        "arrangeBy": "none", "backgroundColorBlue": 1.0, "backgroundColorGreen": 1.0, "backgroundColorRed": 1.0,
        "backgroundImageAlias": alias(bg), "backgroundType": 2, "gridOffsetX": 0.0, "gridOffsetY": 0.0, "gridSpacing": 100.0,
        "iconSize": 128.0, "labelOnBottom": true, "showIconPreview": true, "showItemInfo": false, "textSize": 13.0,
        "viewOptionsVersion": 1,
    ]))),
    Record(name: ".", code: "pBBk", type: "blob", value: blob(bookmark)),
    Record(name: ".", code: "vSrn", type: "long", value: be32(1)),
    Record(name: ".", code: "vstl", type: "type", value: Data("icnv".utf8)),
]
for i in stride(from: 5, to: args.count, by: 3) {
    guard let x = UInt32(args[i + 1]), let y = UInt32(args[i + 2]) else { fail("bad position for \(args[i])") }
    guard FileManager.default.fileExists(atPath: volume.appendingPathComponent(args[i]).path) else { fail("no \(args[i]) on the volume") }
    records.append(Record(name: args[i], code: "Iloc", type: "blob", value: blob(be32(x) + be32(y) + Data([0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0]))))
}
// Finder keeps records sorted by file name (case-insensitive), then code.
records.sort { ($0.name.lowercased(), $0.code) < ($1.name.lowercased(), $1.code) }

// One leaf node (block 2, 4096 bytes at 4096), the DSDB header (block 1, 32 bytes at 32), the allocator's root block
// (block 0, 2048 bytes at 2048), in a 8192-byte heap whose remaining buddies are on the free lists.
var leaf = be32(0) + be32(UInt32(records.count))
for r in records { leaf += be32(UInt32(r.name.utf16.count)) + utf16(r.name) + Data(r.code.utf8) + Data(r.type.utf8) + r.value }
guard leaf.count <= 4096 else { fail("records take \(leaf.count) bytes, more than one 4096-byte node") }
let dsdb = be32(2) + be32(0) + be32(UInt32(records.count)) + be32(1) + be32(0x1000) // root node, levels, records, nodes, page
// Block addresses: offset | log2(size).
var root = be32(3) + be32(0) + be32(2048 | 11) + be32(32 | 5) + be32(4096 | 12) + Data(count: 4 * (256 - 3))
root += be32(1) + Data([4]) + Data("DSDB".utf8) + be32(1)
for k in 0..<32 { root += (6...10).contains(k) || (13...30).contains(k) ? be32(1) + be32(UInt32(1) << k) : be32(0) }

var heap = Data(count: 8192)
let header = Data("Bud1".utf8) + be32(2048) + be32(2048) + be32(2048) + Data([0, 0, 0x10, 0x0c, 0, 0, 0, 0x87, 0, 0, 0x20, 0x0b, 0, 0, 0, 0])
heap.replaceSubrange(0..<header.count, with: header)
heap.replaceSubrange(32..<32 + dsdb.count, with: dsdb)
heap.replaceSubrange(2048..<2048 + root.count, with: root)
heap.replaceSubrange(4096..<4096 + leaf.count, with: leaf)
try! (be32(1) + heap).write(to: volume.appendingPathComponent(".DS_Store"))
