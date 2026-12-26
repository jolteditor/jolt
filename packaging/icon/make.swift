// Draws the icon and writes the files that the packages use. Run it on macOS in this folder after a change: swift make.swift

import AppKit

struct Word { let x, width: CGFloat, color: String }
struct Line { let y, height: CGFloat, words: [Word] }

let black = "#111317", white = "#FFFFFF", yellow = "#FFD21F"
/// The rounding of the square's corners, and the width of the logo's own square of 64, both as a part of the icon's width.
let rounding: CGFloat = 0.225, share: CGFloat = 0.79

/// The logo: lines of code that form a bolt, in a square of 64. Every line has two words: its left end, its width, the first
/// word's width and the two colors. The lines are 8.4 apart, 5.6 high, and the words 2.4 apart.
let logo: [(x: CGFloat, width: CGFloat, first: CGFloat, colors: (String, String))] = [
    (30, 20, 6, (yellow, white)),
    (25, 20, 11, (white, yellow)),
    (20, 20, 6, (white, white)),
    (14, 36, 14, (yellow, white)),
    (26, 20, 11, (white, yellow)),
    (21, 20, 6, (yellow, white)),
    (16, 20, 11, (white, white)),
]

/// The logo in the middle of an image of `size` pixels, for an icon that is `width` wide. With `lines` it is fitted to whole
/// pixels, for the sizes at which it would blur: the lines are that high and that far apart.
func lines(_ size: CGFloat, width: CGFloat? = nil, fitted lines: (height: CGFloat, pitch: CGFloat)? = nil) -> [Line] {
    let scale = lines.map { $0.pitch / 8.4 } ?? (width ?? size) * share / 64
    let round = { (value: CGFloat) in lines == nil ? value : value.rounded() }
    let height = lines?.height ?? 5.6 * scale, pitch = lines?.pitch ?? 8.4 * scale
    let top = round((size - 6 * pitch - height) / 2)
    return logo.enumerated().map { index, line in
        let left = round(size / 2 + (line.x - 32) * scale), first = round(line.first * scale)
        let second = left + first + max(round(2.4 * scale), lines == nil ? 0 : 1)
        let right = round(size / 2 + (line.x + line.width - 32) * scale)
        return Line(y: top + CGFloat(index) * pitch, height: height, words: [
            Word(x: left, width: first, color: line.colors.0), Word(x: second, width: right - second, color: line.colors.1),
        ])
    }
}

/// Drawings for sizes with no room for seven lines. A letter is a pixel's color; the lines are 2 high and 1 apart.
func drawn(_ top: CGFloat, _ rows: [String]) -> [Line] {
    rows.enumerated().map { index, row in
        var words: [Word] = [], x = 0
        for run in row.split(separator: ".", omittingEmptySubsequences: false) {
            if !run.isEmpty { words.append(Word(x: CGFloat(x), width: CGFloat(run.count), color: run.first == "y" ? yellow : white)) }
            x += run.count + 1
        }
        return Line(y: top + CGFloat(index) * 3, height: 2, words: words)
    }
}
let drawn16 = drawn(1, [
    "........yy.www..",
    "......wwwww.....",
    "..yyyy.wwwwwww..",
    "......www.yy....",
    "...wwwww........",
])
let drawn20 = drawn(3, [
    "...........yy.www...",
    "........www.yy......",
    "...yyyy.wwwwwwwww...",
    ".........www.yy.....",
    ".....wwwww..........",
])

/// The lines of an icon of `size` pixels.
func icon(_ size: Int) -> [Line] {
    switch size {
    case 16: drawn16
    case 20: drawn20
    case 24: lines(24, fitted: (2, 3))
    case 32: lines(32, fitted: (3, 4))
    case 40: lines(40, fitted: (3, 5))
    case 48: lines(48, fitted: (4, 6))
    case 64: lines(64, fitted: (5, 7))
    default: lines(CGFloat(size))
    }
}

func color(_ hex: String) -> NSColor {
    let value = Int(hex.dropFirst(), radix: 16)!, part = { (shift: Int) in CGFloat(value >> shift & 0xff) / 255 }
    return NSColor(srgbRed: part(16), green: part(8), blue: part(0), alpha: 1)
}

/// An image of `size` pixels with the icon in the middle.
func png(_ size: Int, width: CGFloat? = nil, _ lines: [Line]? = nil) -> Data {
    let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        .retagging(with: .sRGB)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
    let flip = NSAffineTransform()
    flip.translateX(by: 0, yBy: CGFloat(size))
    flip.scaleX(by: 1, yBy: -1)
    flip.concat()
    let width = width ?? CGFloat(size), edge = (CGFloat(size) - width) / 2
    color(black).setFill()
    NSBezierPath(roundedRect: NSRect(x: edge, y: edge, width: width, height: width), xRadius: width * rounding, yRadius: width * rounding).fill()
    for line in lines ?? icon(size) {
        // Round ends of 2 or 3 pixels would only be dimmer.
        let radius = line.height <= 2 ? 0.5 : line.height <= 3 ? 1.1 : line.height / 2
        for word in line.words {
            color(word.color).setFill()
            NSBezierPath(roundedRect: NSRect(x: word.x, y: line.y, width: word.width, height: line.height), xRadius: radius, yRadius: radius).fill()
        }
    }
    NSGraphicsContext.current!.flushGraphics()
    return image.representation(using: .png, properties: [:])!
}

func write(_ data: Data, _ name: String) throws { try data.write(to: URL(fileURLWithPath: name)) }

// The drawing itself.
func number(_ value: CGFloat) -> String { String(format: "%g", (value * 1000).rounded() / 1000) }
var svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 512 512\">\n"
svg += "  <rect width=\"512\" height=\"512\" rx=\"\(number(512 * rounding))\" fill=\"\(black)\"/>\n"
for line in lines(512) {
    for word in line.words {
        svg += "  <rect x=\"\(number(word.x))\" y=\"\(number(line.y))\" width=\"\(number(word.width))\" height=\"\(number(line.height))\" "
        svg += "rx=\"\(number(line.height / 2))\" fill=\"\(word.color)\"/>\n"
    }
}
try write(Data((svg + "</svg>\n").utf8), "jolt.svg")

// Linux: the sizes that are fitted to pixels, and a large one.
for size in [16, 24, 32, 48, 64, 512] { try write(png(size), "jolt-\(size).png") }

// Windows: a list of the images, then the images.
func bytes(_ value: Int, _ count: Int) -> Data { Data((0..<count).map { UInt8(value >> (8 * $0) & 0xff) }) }
let sizes = [16, 20, 24, 32, 40, 48, 64, 256], images = sizes.map { png($0) }
var ico = bytes(0, 2) + bytes(1, 2) + bytes(sizes.count, 2), offset = 6 + 16 * sizes.count
for (size, image) in zip(sizes, images) {
    ico += bytes(size, 1) + bytes(size, 1) + bytes(0, 2) + bytes(1, 2) + bytes(32, 2) + bytes(image.count, 4) + bytes(offset, 4)
    offset += image.count
}
try write(ico + images.joined(), "jolt.ico")

// macOS: with the room around it that the system's own icons have, 824 of 1024. macOS 27 puts a grey frame around images of 16
// and 32 pixels, so there are none: it makes those sizes from the one of 64, whose edges are on even pixels to stay sharp.
func mac(_ size: Int) -> [Line] {
    if size > 64 { return lines(CGFloat(size), width: CGFloat(size) * 824 / 1024) }
    return lines(32, fitted: (2, 3)).map { line in
        Line(y: line.y * 2, height: line.height * 2, words: line.words.map { Word(x: $0.x * 2, width: $0.width * 2, color: $0.color) })
    }
}
let folder = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).iconset")
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
for (name, size) in [("32x32@2x", 64), ("128x128", 128), ("128x128@2x", 256), ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try png(size, width: CGFloat(size) * 824 / 1024, mac(size)).write(to: folder.appendingPathComponent("icon_\(name).png"))
}
let iconutil = try Process.run(URL(fileURLWithPath: "/usr/bin/iconutil"), arguments: ["-c", "icns", "-o", "jolt.icns", folder.path])
iconutil.waitUntilExit()
try FileManager.default.removeItem(at: folder)
exit(iconutil.terminationStatus)
