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
let form = CommandLine.arguments.last == "--form"
let preview = form || CommandLine.arguments.last == "--preview"
if form {
    // The form stays at the top even when the keyboard belongs to another
    // tab. The green background alone also passes on a scrolled-off form.
    var field = 0
    for y in stride(from: 0, to: h / 10, by: 6) {
        for x in stride(from: 0, to: w, by: 6) {
            guard let c = image.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
            if c.alphaComponent > 0.95 && c.redComponent > 0.94
                && c.greenComponent > 0.80 && c.greenComponent < 0.94
                && c.blueComponent > 0.58 && c.blueComponent < 0.76 { field += 1 }
        }
    }
    guard field * 36 > w * h / 200 else {
        print("Fixed form missing at the top of the hidden preview")
        exit(1)
    }
}
var green = 0, total = 0
var low = CGFloat(1), high = CGFloat(0)
// A sign-in page can fit all its controls in the top tenth. Full-screen
// captures also run the ordinary check that excludes the status bar.
for y in stride(from: preview ? 0 : h / 10, to: h * 9 / 10, by: 8) {
    for x in stride(from: w / 10, to: w * 9 / 10, by: 8) {
        total += 1
        guard let color = image.colorAt(x: x, y: y)?.usingColorSpace(preview ? .sRGB : .deviceRGB),
              !preview || color.alphaComponent > 0.95 else { continue }
        // The fixture only turns green once the click has reached the page.
        if preview && color.greenComponent > 0.85
            && color.greenComponent > max(color.redComponent, color.blueComponent) + 0.05 {
            green += 1
        }
        low = min(low, color.brightnessComponent)
        high = max(high, color.brightnessComponent)
    }
}
guard high - low > 0.1 else { exit(1) }
if preview { exit(green * 10 > total ? 0 : 1) }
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
