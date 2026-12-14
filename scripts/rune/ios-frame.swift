import AppKit

// Ignore the status bar and home indicator, which also appear over an empty window.
func load(_ path: String) -> NSBitmapImageRep {
    guard let data = try? Data(contentsOf: URL(fileURLWithPath: path)),
          let image = NSBitmapImageRep(data: data)
    else { exit(1) }
    return image
}

guard CommandLine.arguments.count == 2 || CommandLine.arguments.count == 3 else { exit(1) }
let image = load(CommandLine.arguments[1])
let w = image.pixelsWide, h = image.pixelsHigh
var low = CGFloat(1), high = CGFloat(0)
for y in stride(from: h / 10, to: h * 9 / 10, by: 8) {
    for x in stride(from: w / 10, to: w * 9 / 10, by: 8) {
        guard let color = image.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) else { continue }
        low = min(low, color.brightnessComponent)
        high = max(high, color.brightnessComponent)
    }
}
guard high - low > 0.1 else { exit(1) }
if CommandLine.arguments.count == 2 { exit(0) }

let other = load(CommandLine.arguments[2])
guard other.pixelsWide == w, other.pixelsHigh == h else { exit(0) }
var sampled = 0, changed = 0
for y in stride(from: h / 10, to: h * 9 / 10, by: 8) {
    for x in stride(from: w / 10, to: w * 9 / 10, by: 8) {
        guard let a = image.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB),
              let b = other.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB)
        else { continue }
        sampled += 1
        let diff = abs(a.redComponent - b.redComponent)
            + abs(a.greenComponent - b.greenComponent)
            + abs(a.blueComponent - b.blueComponent)
        if diff > 0.15 { changed += 1 }
    }
}
exit(sampled > 0 && changed * 100 >= sampled ? 0 : 1)
