// Draws the icons of Jolt and Jolt Canary and writes the files that the packages use. Run it on macOS in this folder after a
// change: swift make.swift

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

/// Drawings for the sizes that are too small to fit the logo to. A letter is a pixel's color; the lines are 1 apart.
func drawn(_ top: CGFloat, heights: [CGFloat], _ rows: [String]) -> [Line] {
    var y = top
    return zip(heights, rows).map { height, row in
        var words: [Word] = [], x = 0
        for run in row.split(separator: ".", omittingEmptySubsequences: false) {
            if !run.isEmpty { words.append(Word(x: CGFloat(x), width: CGFloat(run.count), color: run.first == "y" ? yellow : white)) }
            x += run.count + 1
        }
        defer { y += height + 1 }
        return Line(y: y, height: height, words: words)
    }
}
/// Wider than the logo, whose bolt would be lost in lines this thin.
let drawn16 = drawn(1, heights: [1, 1, 1, 1, 1, 1, 1], [
    ".......yy.www...",
    "......www.yy....",
    ".....ww.ww......",
    "...yyyy.wwwww...",
    "......www.yy....",
    ".....yy.www.....",
    "...www.ww.......",
])
/// Only the lines in the middle are 2 high: seven of them would fill it from edge to edge.
let drawn20 = drawn(2, heights: [1, 1, 2, 2, 2, 1, 1], [
    ".........yy.wwww....",
    "........www.yy......",
    "......ww.wwww.......",
    "....yyyyy.wwwwww....",
    "........wwww.yy.....",
    "......yy.wwww.......",
    ".....www.ww.........",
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

// Canary's icon: the same bolt, in a border of words, with a bird at the bottom right.

/// What it has besides the bolt.
enum Shape {
    case word(NSRect, radius: CGFloat, String)
    /// A line that is `width` wide, or without one a filled shape. The path has the commands M, L, V, C and Z of an SVG, all
    /// with absolute positions.
    case path(String, String, width: CGFloat? = nil, round: Bool = false)
    case circle(NSPoint, radius: CGFloat, String)
}

func number(_ value: CGFloat) -> String { String(format: "%g", (value * 1000).rounded() / 1000) }

/// The commands of a path, each with its numbers.
func commands(_ path: String) -> [(Character, [CGFloat])] {
    var all: [(Character, [CGFloat])] = [], digits = ""
    func end() { if let value = Double(digits) { all[all.count - 1].1.append(value) }; digits = "" }
    for character in path {
        if character.isLetter { end(); all.append((character, [])) } else if character == " " { end() } else { digits.append(character) }
    }
    end()
    return all
}

/// The bird in a square of 64, `size` wide with its corner at `x` and `y`.
func canary(_ x: CGFloat, _ y: CGFloat, _ size: CGFloat) -> [Shape] {
    let scale = size / 64
    let placed = { (path: String) in
        commands(path).map { command, values in
            String(command) + values.enumerated().map { index, value in
                number(value * scale + (command == "V" || index % 2 == 1 ? y : x))
            }.joined(separator: " ")
        }.joined()
    }
    let body = "M41 11C34 11 29.6 15.6 28.4 21.6C27.2 27.6 22 31.6 15.6 37.4L3.6 48.6C2 50.2 3 52.6 5.2 52.4L20 50.6"
        + "C23.6 53.4 28 55 33 55C45.4 55 53 46 53 34.6V23.6C53 16 48 11 41 11Z"
    let beak = "M53.6 18.2L61.4 22.2C62.4 22.8 62.4 24.2 61.4 24.7L53.6 28.2Z"
    return [
        .path(placed(body), yellow), .path(placed(beak), white),
        .circle(NSPoint(x: x + 43.6 * scale, y: y + 21.6 * scale), radius: 2.9 * scale, black),
    ]
}

struct Border {
    var thickness, inset, gap: CGFloat
    /// Whether it is fitted to whole pixels, and has square ends and no white at the bottom: for the sizes where the bolt leaves
    /// a pixel or two, and the white would touch its last line.
    var fitted = false, small = false
    /// The bird's right end, its feet and its size, as parts of the icon's width.
    var bird: (right: CGFloat, feet: CGFloat, size: CGFloat) = (0.95, 0.95, 0.355)

    /// Its lines are as thick as the bolt's, and as far apart.
    static func large(_ width: CGFloat) -> Border {
        Border(thickness: 5.6 * share / 64 * width, inset: 0.028 * width, gap: 2.4 * share / 64 * width)
    }

    /// The border of an icon of `size` pixels.
    static func of(_ size: Int) -> Border {
        switch size {
        case 16: Border(thickness: 1, inset: 0, gap: 1, fitted: true, small: true, bird: (0.988, 0.98, 0.45))
        case 20: Border(thickness: 1, inset: 0, gap: 1, fitted: true, small: true, bird: (0.985, 0.975, 0.42))
        case 24: Border(thickness: 1, inset: 0, gap: 1, fitted: true, small: true, bird: (0.983, 0.97, 0.41))
        case 32: Border(thickness: 2, inset: 0, gap: 2, fitted: true, small: true, bird: (0.975, 0.97, 0.395))
        case 40: Border(thickness: 2, inset: 0, gap: 2, fitted: true, small: true, bird: (0.97, 0.965, 0.375))
        case 48: Border(thickness: 2, inset: 1, gap: 2, fitted: true)
        case 64: Border(thickness: 4, inset: 2, gap: 2, fitted: true)
        default: .large(CGFloat(size))
        }
    }

    /// The border and the bird, for an icon that is `width` wide.
    func shapes(_ width: CGFloat) -> [Shape] {
        let round = { (value: CGFloat) in fitted ? value.rounded() : value }
        // The line through the middle of the border. Each corner has a word around it, and each side a white and a yellow one.
        let middle = inset + thickness / 2, radius = width * rounding - middle, arc = radius * .pi / 2
        let unit = (width - 2 * (middle + radius) + arc - 3 * gap) / (5.4 + 2 + 3.2)
        let corner = round(middle + radius + (5.4 * unit - arc) / 2), white1 = corner + gap, white2 = round(white1 + 2 * unit)
        let yellow1 = white2 + gap, yellow2 = width - corner - gap
        var shapes: [Shape] = []
        let word = { (x: CGFloat, y: CGFloat, width: CGFloat, height: CGFloat, color: String) in
            shapes.append(.word(NSRect(x: x, y: y, width: width, height: height), radius: small ? 0 : roundness(thickness), color))
        }
        let far = width - inset - thickness
        for (from, to, color) in [(white1, white2, white), (yellow1, yellow2, yellow)] {
            word(from, inset, to - from, thickness, color)
            word(far, from, thickness, to - from, color)
            word(inset, width - to, thickness, to - from, color)
        }
        // The bird takes the end of the bottom side and the last corner.
        let size = bird.size * width, x = bird.right * width - size * 0.968, y = bird.feet * width - size * 0.86
        if small {
            word(width - yellow2, far, yellow2 - yellow1, thickness, yellow)
        } else {
            let tail = round(x + size * 0.04 - 1.3 * gap), dot = round(tail - thickness * 1.12)
            word(corner + gap, far, dot - corner - 2 * gap, thickness, yellow)
            word(dot, far, tail - dot, thickness, white)
        }
        // Round ends reach past the end of a line. 0.5523 makes a quarter of a circle from a curve.
        let end = corner - (small ? 0 : thickness / 2), start = middle + radius, pull = middle + radius * (1 - 0.5523)
        for (right, bottom) in [(false, false), (true, false), (false, true)] {
            let at = { (x: CGFloat, y: CGFloat) in "\(number(right ? width - x : x)) \(number(bottom ? width - y : y))" }
            let path = "M\(at(middle, end))L\(at(middle, start))C\(at(middle, pull)) \(at(pull, middle)) \(at(start, middle))L\(at(end, middle))"
            shapes.append(.path(path, yellow, width: thickness, round: !small))
        }
        return shapes + canary(x, y, size)
    }
}

/// The radius of a line's ends. Round ends of 1 to 3 pixels would only be dimmer.
func roundness(_ height: CGFloat) -> CGFloat { height <= 1 ? 0 : height <= 2 ? 0.5 : height <= 3 ? 1.1 : height / 2 }

func color(_ hex: String) -> NSColor {
    let value = Int(hex.dropFirst(), radix: 16)!, part = { (shift: Int) in CGFloat(value >> shift & 0xff) / 255 }
    return NSColor(srgbRed: part(16), green: part(8), blue: part(0), alpha: 1)
}

func draw(_ shape: Shape) {
    switch shape {
    case let .word(rect, radius, hex):
        color(hex).setFill()
        NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
    case let .circle(center, radius, hex):
        color(hex).setFill()
        NSBezierPath(ovalIn: NSRect(x: center.x - radius, y: center.y - radius, width: 2 * radius, height: 2 * radius)).fill()
    case let .path(data, hex, width, round):
        let path = NSBezierPath()
        for (command, v) in commands(data) {
            switch command {
            case "M": path.move(to: NSPoint(x: v[0], y: v[1]))
            case "L": path.line(to: NSPoint(x: v[0], y: v[1]))
            case "V": path.line(to: NSPoint(x: path.currentPoint.x, y: v[0]))
            case "C": path.curve(to: NSPoint(x: v[4], y: v[5]), controlPoint1: NSPoint(x: v[0], y: v[1]), controlPoint2: NSPoint(x: v[2], y: v[3]))
            default: path.close()
            }
        }
        if let width {
            color(hex).setStroke()
            path.lineWidth = width
            path.lineCapStyle = round ? .round : .butt
            path.stroke()
        } else {
            color(hex).setFill()
            path.fill()
        }
    }
}

/// An image of `size` pixels with the icon in the middle, and canary's with a border.
func png(_ size: Int, width: CGFloat? = nil, _ lines: [Line]? = nil, border: Border? = nil) -> Data {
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
    let square = NSBezierPath(roundedRect: NSRect(x: edge, y: edge, width: width, height: width), xRadius: width * rounding, yRadius: width * rounding)
    square.fill()
    if let border {
        NSGraphicsContext.saveGraphicsState()
        // The small sizes have words at the very edge, which end at the square's round corners.
        square.addClip()
        let move = NSAffineTransform()
        move.translateX(by: edge, yBy: edge)
        move.concat()
        border.shapes(width).forEach(draw)
        NSGraphicsContext.restoreGraphicsState()
    }
    // The bolt comes last, so that it is whole at 16 pixels, where the border touches it.
    for line in lines ?? icon(size) {
        let radius = roundness(line.height)
        for word in line.words {
            color(word.color).setFill()
            NSBezierPath(roundedRect: NSRect(x: word.x, y: line.y, width: word.width, height: line.height), xRadius: radius, yRadius: radius).fill()
        }
    }
    NSGraphicsContext.current!.flushGraphics()
    return image.representation(using: .png, properties: [:])!
}

func write(_ data: Data, _ name: String) throws { try data.write(to: URL(fileURLWithPath: name)) }

func svg(_ border: Border?) -> String {
    var svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 512 512\">\n"
    svg += "  <rect width=\"512\" height=\"512\" rx=\"\(number(512 * rounding))\" fill=\"\(black)\"/>\n"
    func rect(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat, _ color: String) {
        svg += "  <rect x=\"\(number(x))\" y=\"\(number(y))\" width=\"\(number(width))\" height=\"\(number(height))\" "
        svg += "rx=\"\(number(min(width, height) / 2))\" fill=\"\(color)\"/>\n"
    }
    for shape in border?.shapes(512) ?? [] {
        switch shape {
        case let .word(area, _, color): rect(area.minX, area.minY, area.width, area.height, color)
        case let .circle(center, radius, color):
            svg += "  <circle cx=\"\(number(center.x))\" cy=\"\(number(center.y))\" r=\"\(number(radius))\" fill=\"\(color)\"/>\n"
        case let .path(data, color, nil, _): svg += "  <path d=\"\(data)\" fill=\"\(color)\"/>\n"
        case let .path(data, color, width?, _):
            svg += "  <path d=\"\(data)\" fill=\"none\" stroke=\"\(color)\" stroke-width=\"\(number(width))\" stroke-linecap=\"round\"/>\n"
        }
    }
    for line in lines(512) {
        for word in line.words { rect(word.x, line.y, word.width, line.height, word.color) }
    }
    return svg + "</svg>\n"
}

/// The lines of an icon for macOS in an image of `size` pixels. macOS 27 puts a grey frame around images of 16 and 32 pixels, so
/// there are none: it makes those sizes from the one of 64, whose edges are on even pixels to stay sharp.
func mac(_ size: Int) -> [Line] {
    if size > 64 { return lines(CGFloat(size), width: CGFloat(size) * 824 / 1024) }
    return lines(32, fitted: (2, 3)).map { line in
        Line(y: line.y * 2, height: line.height * 2, words: line.words.map { Word(x: $0.x * 2, width: $0.width * 2, color: $0.color) })
    }
}

func bytes(_ value: Int, _ count: Int) -> Data { Data((0..<count).map { UInt8(value >> (8 * $0) & 0xff) }) }

// The names are those of the packages' commands.
for (name, canary) in [("jolt", false), ("jolt-canary", true)] {
    // The drawing itself.
    try write(Data(svg(canary ? .large(512) : nil).utf8), "\(name).svg")

    // Linux: the sizes that are fitted to pixels, and a large one.
    for size in [16, 24, 32, 48, 64, 512] { try write(png(size, border: canary ? .of(size) : nil), "\(name)-\(size).png") }

    // Windows: a list of the images, then the images.
    let sizes = [16, 20, 24, 32, 40, 48, 64, 256], images = sizes.map { png($0, border: canary ? .of($0) : nil) }
    var ico = bytes(0, 2) + bytes(1, 2) + bytes(sizes.count, 2), offset = 6 + 16 * sizes.count
    for (size, image) in zip(sizes, images) {
        ico += bytes(size, 1) + bytes(size, 1) + bytes(0, 2) + bytes(1, 2) + bytes(32, 2) + bytes(image.count, 4) + bytes(offset, 4)
        offset += image.count
    }
    try write(ico + images.joined(), "\(name).ico")

    // macOS: with the room around it that the system's own icons have, 824 of 1024.
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).iconset")
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    for (part, size) in [("32x32@2x", 64), ("128x128", 128), ("128x128@2x", 256), ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
        let width = CGFloat(size) * 824 / 1024
        let image = png(size, width: width, mac(size), border: canary ? size > 64 ? .large(width) : .init(thickness: 3, inset: 0.75, gap: 2) : nil)
        try image.write(to: folder.appendingPathComponent("icon_\(part).png"))
    }
    let iconutil = try Process.run(URL(fileURLWithPath: "/usr/bin/iconutil"), arguments: ["-c", "icns", "-o", "\(name).icns", folder.path])
    iconutil.waitUntilExit()
    try FileManager.default.removeItem(at: folder)
    if iconutil.terminationStatus != 0 { exit(iconutil.terminationStatus) }
}
