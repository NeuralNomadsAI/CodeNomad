import AppKit

// Ignore the status bar and home indicator, which also appear over an empty window.
let data = try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))
guard let image = NSBitmapImageRep(data: data) else { exit(1) }
let w = image.pixelsWide, h = image.pixelsHigh
var low = CGFloat(1), high = CGFloat(0)
for y in stride(from: h / 10, to: h * 9 / 10, by: 8) {
    for x in stride(from: w / 10, to: w * 9 / 10, by: 8) {
        guard let color = image.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) else { continue }
        low = min(low, color.brightnessComponent)
        high = max(high, color.brightnessComponent)
        if high - low > 0.1 { exit(0) }
    }
}
exit(1)
