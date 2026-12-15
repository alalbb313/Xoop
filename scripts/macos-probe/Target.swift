import AppKit
import CoreGraphics

guard CommandLine.arguments.count == 2 else { exit(2) }
let token = CommandLine.arguments[1]
let title = "Xoop probe " + token
let app = NSApplication.shared
app.setActivationPolicy(.regular)
app.disableRelaunchOnLogin()
let panel = NSWindow(
  contentRect: NSRect(x: 160, y: 150, width: 650, height: 410),
  styleMask: [.titled, .resizable, .closable, .miniaturizable], backing: .buffered, defer: false)
panel.title = title
panel.isReleasedWhenClosed = false
panel.isRestorable = false
let message = NSTextField(labelWithString: "Xoop · 快捷键测试\n此窗口仅记录测试按键是否送达")
message.font = .systemFont(ofSize: 19, weight: .medium)
message.alignment = .center
message.frame = NSRect(x: 0, y: 145, width: 650, height: 80)
message.autoresizingMask = [.width, .minYMargin, .maxYMargin]
panel.contentView?.addSubview(message)
let watcher = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { event in
  if event.window === panel && [48, 53, 123, 124, 125, 126].contains(event.keyCode) {
    print(event.type == .keyDown ? "down" : "up", event.keyCode)
    fflush(stdout)
    return nil
  }
  return event
}
DispatchQueue.main.async {
  app.activate(ignoringOtherApps: true)
  panel.makeKeyAndOrderFront(nil)
  print("ready", getpid(), panel.windowNumber)
  fflush(stdout)
}
DispatchQueue.main.asyncAfter(deadline: .now() + 90) { app.terminate(nil) }
app.run()
