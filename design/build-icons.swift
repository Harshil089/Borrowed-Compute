// Draws every icon file the apps ship from the SVGs beside this file. On a Mac, from the
// repository's root: swift design/build-icons.swift
import AppKit

let out = "apps/bc-desktop/icons"

/// `name`.svg at `size` pixels square.
func bitmap(_ name: String, _ size: Int) -> NSBitmapImageRep {
    let image = NSImage(contentsOfFile: "design/\(name).svg")!
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: size * 4, bitsPerPixel: 32)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current!.imageInterpolation = .high
    image.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
    return rep
}

func png(_ size: Int, _ name: String? = nil) -> Data {
    // The full drawing turns to mush under 48 pixels.
    bitmap(name ?? (size < 48 ? "icon-small" : "icon"), size).representation(using: .png, properties: [:])!
}

func write(_ data: Data, _ path: String) { try! data.write(to: URL(fileURLWithPath: path)) }

for (file, size) in [("32x32", 32), ("64x64", 64), ("128x128", 128), ("128x128@2x", 256), ("icon", 512)] {
    write(png(size), "\(out)/\(file).png")
}
write(png(64, "tray"), "\(out)/tray.png")

let set = NSTemporaryDirectory() + "sidle.iconset"
try? FileManager.default.removeItem(atPath: set)
try! FileManager.default.createDirectory(atPath: set, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    write(png(size), "\(set)/icon_\(size)x\(size).png")
    // Twice the pixels for the same place on screen, so the small places keep the small drawing.
    write(png(size * 2, size < 48 ? "icon-small" : "icon"), "\(set)/icon_\(size)x\(size)@2x.png")
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", set, "-o", "\(out)/icon.icns"]
try! iconutil.run()
iconutil.waitUntilExit()

/// A Windows .ico: a header, one 16-byte entry for each size, then the PNGs.
var ico = Data(), images = Data()
func little<T: FixedWidthInteger>(_ v: T) { withUnsafeBytes(of: v.littleEndian) { ico.append(contentsOf: $0) } }
let sizes = [16, 24, 32, 48, 64, 256]
little(UInt16(0)); little(UInt16(1)); little(UInt16(sizes.count))
for size in sizes {
    let data = png(size)
    little(UInt8(size % 256)); little(UInt8(size % 256)); little(UInt8(0)); little(UInt8(0))
    little(UInt16(1)); little(UInt16(32)); little(UInt32(data.count)); little(UInt32(6 + 16 * sizes.count + images.count))
    images.append(data)
}
write(ico + images, "\(out)/icon.ico")
