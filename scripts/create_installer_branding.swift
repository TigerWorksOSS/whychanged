import AppKit
import CoreGraphics
import Foundation
import ImageIO

struct Rgb {
    let red: CGFloat
    let green: CGFloat
    let blue: CGFloat

    var color: NSColor {
        NSColor(srgbRed: red, green: green, blue: blue, alpha: 1)
    }
}

func bitmap(width: Int, height: Int, draw: (CGContext) -> Void) -> Data {
    let bytesPerRow = width * 4
    let pixels = UnsafeMutableRawPointer.allocate(byteCount: bytesPerRow * height, alignment: 16)
    defer { pixels.deallocate() }
    let context = CGContext(
        data: pixels,
        width: width,
        height: height,
        bitsPerComponent: 8,
        bytesPerRow: bytesPerRow,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
    )!
    context.interpolationQuality = .high
    draw(context)
    let rep = NSBitmapImageRep(cgImage: context.makeImage()!)
    return rep.representation(using: .bmp, properties: [:])!
}

func drawLogo(_ path: String, in rect: CGRect, context: CGContext) {
    guard let url = URL(fileURLWithPath: path) as CFURL?,
          let source = CGImageSourceCreateWithURL(url, nil),
          let logo = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
        fatalError("Could not read official WhyChanged logo")
    }
    context.draw(logo, in: rect)
}

let root = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let lightLogo = root.appendingPathComponent("assets/branding/whychanged-logo-light.png").path
let darkLogo = root.appendingPathComponent("assets/branding/whychanged-logo-dark.png").path
let output = root.appendingPathComponent("installer/branding", isDirectory: true)
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)

let charcoal = Rgb(red: 0x11 / 255, green: 0x18 / 255, blue: 0x27 / 255).color
let teal = Rgb(red: 0x2D / 255, green: 0xD4 / 255, blue: 0xBF / 255).color
let white = Rgb(red: 0xF8 / 255, green: 0xFA / 255, blue: 0xFC / 255).color

let banner = bitmap(width: 493, height: 58) { context in
    context.setFillColor(white.cgColor)
    context.fill(CGRect(x: 0, y: 0, width: 493, height: 58))
    drawLogo(lightLogo, in: CGRect(x: 18, y: 6, width: 204, height: 46), context: context)
    context.setFillColor(teal.cgColor)
    context.fill(CGRect(x: 0, y: 0, width: 493, height: 2))
}
try banner.write(to: output.appendingPathComponent("installer-banner.bmp"))

let dialog = bitmap(width: 493, height: 312) { context in
    context.setFillColor(white.cgColor)
    context.fill(CGRect(x: 0, y: 0, width: 493, height: 312))
    context.setFillColor(charcoal.cgColor)
    context.fill(CGRect(x: 0, y: 0, width: 164, height: 312))
    context.setFillColor(teal.cgColor)
    context.fill(CGRect(x: 161, y: 0, width: 3, height: 312))
    drawLogo(darkLogo, in: CGRect(x: 12, y: 242, width: 140, height: 32), context: context)
}
try dialog.write(to: output.appendingPathComponent("installer-dialog.bmp"))
