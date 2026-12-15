// Run from the project root after opening both apps with the same icon selected.
// This reads the two installed icons. It does not activate either application.
import AppKit
import CoreGraphics
import Foundation

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let original = URL(fileURLWithPath: "/Applications/Loop.app")
let port = root.appendingPathComponent("dist/Xoop.app")
let workspace = NSWorkspace.shared

func runningIcon(_ app: URL) -> NSImage? {
  workspace.runningApplications.first {
    $0.bundleURL?.standardizedFileURL.path == app.standardizedFileURL.path
  }?.icon
}

func pixels(_ icon: NSImage, _ side: Int) -> Data {
  let bounds = CGRect(x: 0, y: 0, width: side, height: side)
  let context = CGContext(
    data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 4 * side,
    space: CGColorSpace(name: CGColorSpace.sRGB)!,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  context.clear(bounds)
  NSGraphicsContext.saveGraphicsState()
  defer { NSGraphicsContext.restoreGraphicsState() }
  NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
  icon.draw(in: bounds, from: .zero, operation: .copy, fraction: 1)
  return Data(bytes: context.data!, count: side * side * 4)
}

guard let a = runningIcon(original), let b = runningIcon(port) else {
  print("Open /Applications/Loop.app and this project's dist/Xoop.app before comparing.")
  exit(2)
}
let sizes = [16, 24, 32, 36, 48, 64, 96, 128, 256, 512, 1024]
var failed = false
for (name, left, right) in [
  ("Finder", workspace.icon(forFile: original.path), workspace.icon(forFile: port.path)),
  ("Running application", a, b),
] {
  for side in sizes {
    let source = pixels(left, side)
    let target = pixels(right, side)
    let match = source.contains(where: { $0 != 0 }) && source == target
    if !match { failed = true }
    print(name, side, match ? "OK" : "different")
  }
}
exit(failed ? 1 : 0)
