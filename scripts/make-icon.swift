import AppKit
import Foundation

let output = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon-1024.png"
let size = 1024
let image = NSImage(size: NSSize(width: size, height: size))
image.lockFocus()
guard let context = NSGraphicsContext.current?.cgContext else { exit(1) }

let rect = CGRect(x: 0, y: 0, width: size, height: size)
let rounded = NSBezierPath(
    roundedRect: rect.insetBy(dx: 42, dy: 42),
    xRadius: 210,
    yRadius: 210
)
let gradient = NSGradient(colors: [
    NSColor(calibratedRed: 0.16, green: 0.12, blue: 0.45, alpha: 1),
    NSColor(calibratedRed: 0.04, green: 0.55, blue: 0.58, alpha: 1),
])!
gradient.draw(in: rounded, angle: -45)

let nodes = [
    CGPoint(x: 320, y: 650),
    CGPoint(x: 700, y: 690),
    CGPoint(x: 500, y: 360),
    CGPoint(x: 720, y: 390),
    CGPoint(x: 300, y: 360),
]

context.setStrokeColor(NSColor.white.withAlphaComponent(0.75).cgColor)
context.setLineWidth(16)
context.setLineCap(.round)
context.move(to: nodes[0]); context.addLine(to: nodes[2])
context.move(to: nodes[1]); context.addLine(to: nodes[2])
context.move(to: nodes[2]); context.addLine(to: nodes[3])
context.move(to: nodes[2]); context.addLine(to: nodes[4])
context.strokePath()

for point in nodes {
    let circle = CGRect(x: point.x - 44, y: point.y - 44, width: 88, height: 88)
    context.setFillColor(NSColor.white.cgColor)
    context.fillEllipse(in: circle)
    context.setFillColor(NSColor(calibratedRed: 0.05, green: 0.35, blue: 0.55, alpha: 1).cgColor)
    context.fillEllipse(in: circle.insetBy(dx: 22, dy: 22))
}

image.unlockFocus()

guard let tiff = image.tiffRepresentation,
      let representation = NSBitmapImageRep(data: tiff),
      let png = representation.representation(using: .png, properties: [:]) else {
    exit(1)
}
do {
    try png.write(to: URL(fileURLWithPath: output))
} catch {
    fputs("failed to write icon: \(error)\n", stderr)
    exit(1)
}
print("wrote \(output)")
