import AppKit
import ImageIO
import UniformTypeIdentifiers

let input = CommandLine.arguments[1]
let output = CommandLine.arguments[2]
let width = 960
let height = 560
let transcript = try String(contentsOfFile: input, encoding: .utf8)
let cleanTranscript = transcript.replacingOccurrences(of: "\r", with: "")
    .replacingOccurrences(of: "^D", with: "").filter { $0 == "\n" || $0 == "\t" || $0 >= " " }
let lines = cleanTranscript
    .split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
var screen: [String] = []
var frames: [(CGImage, Double)] = []

func render(cursor: Bool = false, delay: Double) {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSColor(calibratedRed: 0.055, green: 0.075, blue: 0.11, alpha: 1).setFill()
    NSBezierPath(rect: NSRect(x: 0, y: 0, width: width, height: height)).fill()
    NSColor(calibratedRed: 0.10, green: 0.13, blue: 0.18, alpha: 1).setFill()
    NSBezierPath(roundedRect: NSRect(x: 24, y: height - 48, width: width - 48, height: 28), xRadius: 7, yRadius: 7).fill()
    NSAttributedString(string: "●  ●  ●       WhyChanged", attributes: [
        .font: NSFont.systemFont(ofSize: 12, weight: .medium),
        .foregroundColor: NSColor(calibratedWhite: 0.72, alpha: 1)
    ]).draw(at: NSPoint(x: 40, y: height - 40))
    let visible = Array(screen.suffix(21))
    var y: CGFloat = CGFloat(height) - 82
    for (index, line) in visible.enumerated() {
        let isPrompt = line.hasPrefix("$ ")
        let color = isPrompt
            ? NSColor(calibratedRed: 0.45, green: 0.80, blue: 1, alpha: 1)
            : (line.contains("failed") || line.contains("changed")
                ? NSColor(calibratedRed: 1, green: 0.72, blue: 0.40, alpha: 1)
                : NSColor(calibratedWhite: 0.88, alpha: 1))
        NSAttributedString(string: line, attributes: [
            .font: NSFont.monospacedSystemFont(ofSize: 15, weight: .regular),
            .foregroundColor: color
        ]).draw(at: NSPoint(x: 42, y: y))
        if cursor && index == visible.count - 1 {
            let x = 42 + CGFloat(line.count) * 9.0
            NSColor(calibratedWhite: 0.95, alpha: 1).setFill()
            NSBezierPath(rect: NSRect(x: x, y: y, width: 8, height: 17)).fill()
        }
        y -= 22
    }
    NSGraphicsContext.restoreGraphicsState()
    frames.append((rep.cgImage!, delay))
}

for line in lines {
    if line.hasPrefix("$ ") {
        var typed = ""
        screen.append(typed)
        for character in line {
            typed.append(character)
            screen[screen.count - 1] = typed
            render(cursor: (typed.count / 8) % 2 == 0, delay: 0.055)
        }
        for blink in 0..<7 { render(cursor: blink % 2 == 0, delay: 0.055) }
    } else {
        let chunks = stride(from: 0, to: line.count, by: 96).map { start -> String in
            let a = line.index(line.startIndex, offsetBy: start)
            let b = line.index(a, offsetBy: min(96, line.distance(from: a, to: line.endIndex)))
            return String(line[a..<b])
        }
        for chunk in (chunks.isEmpty ? [""] : chunks) {
            screen.append(chunk)
            render(delay: 0.30)
        }
    }
}
for _ in 0..<12 { render(delay: 0.30) }

let destination = CGImageDestinationCreateWithURL(URL(fileURLWithPath: output) as CFURL,
    UTType.gif.identifier as CFString, frames.count, nil)!
CGImageDestinationSetProperties(destination, [kCGImagePropertyGIFDictionary:
    [kCGImagePropertyGIFLoopCount: 0]] as CFDictionary)
for (image, delay) in frames {
    CGImageDestinationAddImage(destination, image, [kCGImagePropertyGIFDictionary: [
        kCGImagePropertyGIFDelayTime: delay,
        kCGImagePropertyGIFUnclampedDelayTime: delay
    ]] as CFDictionary)
}
precondition(CGImageDestinationFinalize(destination))

if CommandLine.arguments.count > 3, let (image, _) = frames.last {
    let preview = URL(fileURLWithPath: CommandLine.arguments[3]) as CFURL
    let destination = CGImageDestinationCreateWithURL(preview, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(destination, image, nil)
    precondition(CGImageDestinationFinalize(destination))
}
