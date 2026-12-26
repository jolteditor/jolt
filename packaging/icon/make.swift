// Makes the icons of the packages from jolt.svg. Run it on macOS in this folder after a change: swift make.swift

import AppKit

let svg = NSImage(contentsOfFile: "jolt.svg")!

/// The icon in the middle of a square, taking up `part` of its width.
func png(_ size: Int, part: CGFloat = 1) -> Data {
    let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
    let width = CGFloat(size) * part, edge = (CGFloat(size) - width) / 2
    svg.draw(in: NSRect(x: edge, y: edge, width: width, height: width))
    NSGraphicsContext.current!.flushGraphics()
    return image.representation(using: .png, properties: [:])!
}

func bytes(_ value: Int, _ count: Int) -> Data { Data((0..<count).map { UInt8(value >> (8 * $0) & 0xff) }) }

try png(512).write(to: URL(fileURLWithPath: "jolt.png"))

// Windows: a list of the images, then the images.
let sizes = [16, 20, 24, 32, 40, 48, 64, 256], images = sizes.map { png($0) }
var ico = bytes(0, 2) + bytes(1, 2) + bytes(sizes.count, 2), offset = 6 + 16 * sizes.count
for (size, image) in zip(sizes, images) {
    ico += bytes(size, 1) + bytes(size, 1) + bytes(0, 2) + bytes(1, 2) + bytes(32, 2) + bytes(image.count, 4) + bytes(offset, 4)
    offset += image.count
}
try (ico + images.joined()).write(to: URL(fileURLWithPath: "jolt.ico"))

// macOS: with the room around it that the system's own icons have, 824 of 1024.
let folder = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).iconset")
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    try png(size, part: 824 / 1024).write(to: folder.appendingPathComponent("icon_\(size)x\(size).png"))
    try png(size * 2, part: 824 / 1024).write(to: folder.appendingPathComponent("icon_\(size)x\(size)@2x.png"))
}
let iconutil = try Process.run(URL(fileURLWithPath: "/usr/bin/iconutil"), arguments: ["-c", "icns", "-o", "jolt.icns", folder.path])
iconutil.waitUntilExit()
try FileManager.default.removeItem(at: folder)
exit(iconutil.terminationStatus)
