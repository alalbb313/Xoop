import AppKit
import CoreGraphics
import Foundation

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
// Only the self-contained copy staged by run.sh is eligible.
let host = root
guard root.deletingLastPathComponent().lastPathComponent == "macos-probe",
  root.lastPathComponent.hasPrefix("run-"),
  root.deletingLastPathComponent().deletingLastPathComponent().lastPathComponent == ".local",
  AXIsProcessTrusted()
else {
  print("Run via run.sh from an authorized terminal")
  exit(1)
}
let appURL = host.appendingPathComponent("TestXoop.app", isDirectory: true)
let bin = appURL.appendingPathComponent("Contents/MacOS/Xoop")
func owned(_ app: NSRunningApplication) -> Bool {
  app.bundleIdentifier == "app.loop.gpui.windowtest"
    && app.executableURL?.standardizedFileURL == bin.standardizedFileURL
}
func wait(_ t: Double) { RunLoop.current.run(until: Date(timeIntervalSinceNow: t)) }
func openApp() -> NSRunningApplication {
  let conf = NSWorkspace.OpenConfiguration()
  conf.activates = true
  conf.addsToRecentItems = false
  conf.environment = ProcessInfo.processInfo.environment.filter {
    [
      "CFFIXED_USER_HOME", "HOME", "TMPDIR", "TMP", "TEMP", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
      "XDG_DATA_HOME",
    ].contains($0.key)
  }
  var response: NSRunningApplication?
  NSWorkspace.shared.openApplication(at: appURL, configuration: conf) { app, err in
    guard let app, owned(app) else {
      print("open failed", err?.localizedDescription ?? "-")
      exit(7)
    }
    response = app
  }
  for _ in 1...400 {
    wait(0.055)
    if let r = response { return r }
  }
  exit(3)
}
func attr(_ e: AXUIElement, _ key: String) -> CFTypeRef? {
  var ref: CFTypeRef? = nil
  guard AXUIElementCopyAttributeValue(e, key as CFString, &ref) == .success else { return nil }
  return ref
}
func element(_ e: AXUIElement, _ key: String) -> AXUIElement? {
  guard let r = attr(e, key), CFGetTypeID(r) == AXUIElementGetTypeID() else { return nil }
  return (r as! AXUIElement)
}
func screen(_ pid: pid_t) -> [String: Any]? {
  let entries = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as! [[String: Any]]
  return entries.first(where: {
    $0[kCGWindowOwnerPID as String] as? Int == Int(pid)
      && ($0[kCGWindowLayer as String] as? Int) == 0
      && (CGRect(dictionaryRepresentation: $0[kCGWindowBounds as String] as! CFDictionary)!.width
        > 600)
  })
}
func press(_ element: AXUIElement) -> Int32 {
  AXUIElementPerformAction(element, kAXPressAction as CFString).rawValue
}
func run() -> Int32 {
  guard !NSWorkspace.shared.runningApplications.contains(where: owned) else { return 2 }
  guard CommandLine.arguments.count == 2,
    let initial = try? Data(contentsOf: host.appendingPathComponent(".loop-data/settings.json")),
    let config = try? JSONSerialization.jsonObject(with: initial) as? [String: Any],
    let dock = config["show_dock"] as? Bool, config["enabled"] as? Bool == false
  else { return 1 }
  let version = CommandLine.arguments[1]
  let app = openApp()
  let pid = app.processIdentifier
  defer {
    if !app.isTerminated && owned(app) { _ = app.terminate() }
    for _ in 1...50 {
      wait(0.05)
      if app.isTerminated { break }
    }
  }
  wait(1.0)
  let ax = AXUIElementCreateApplication(pid)
  guard
    var window = element(ax, "AXFocusedWindow") ?? (attr(ax, "AXWindows") as? [AXUIElement])?.first,
    let close = element(window, "AXCloseButton")
  else {
    print("no button")
    return 4
  }
  guard attr(window, "AXTitle") as? String == "Xoop" else {
    print("unexpected settings window title")
    return 5
  }
  func status(_ label: String) {
    print(
      label, "alive", !app.isTerminated, "visible", screen(pid) != nil, "mini",
      attr(window, "AXMinimized") as? Bool ?? false, "active", app.isActive, "policy",
      app.activationPolicy.rawValue, "hidden", app.isHidden)
  }
  if !app.isActive {
    _ = AXUIElementPerformAction(window, kAXRaiseAction as CFString)
    _ = AXUIElementSetAttributeValue(ax, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
    wait(0.35)
  }
  // The settings window temporarily promotes Xoop, regardless of the switch.
  let closedPolicy: NSApplication.ActivationPolicy = dock ? .regular : .accessory
  status("start")
  guard app.activationPolicy == .regular, app.isActive, screen(pid) != nil else { return 12 }
  guard attr(close, "AXEnabled") as? Bool == true, press(close) == 0 else { return 14 }
  wait(0.9)
  status("after red")
  func didOpen() -> Bool {
    guard let current = element(ax, "AXFocusedWindow") else {
      print("no focus")
      return false
    }
    window = current
    return !app.isTerminated && screen(pid) != nil && app.isActive && app.activationPolicy == .regular
      && attr(window, "AXTitle") as? String == "Xoop"
      && !(attr(window, "AXMinimized") as? Bool ?? true)
  }
  // AppKit can order the window in before the Dock hands off focus.
  func waitForFocus() -> Bool {
    for _ in 0..<50 {
      wait(0.06)
      if app.isActive && didOpen() { return true }
    }
    return false
  }
  func didClose() -> Bool {
    let mini = attr(window, "AXMinimized") as? Bool
    let windows = attr(ax, "AXWindows") as? [AXUIElement] ?? []
    guard app.activationPolicy == closedPolicy else {
      print("Dock policy after close differs from show_dock", dock)
      return false
    }
    return !app.isTerminated && screen(pid) == nil && !app.isActive
      && (mini == false || (mini == nil && !windows.contains(window)))
  }
  func cmdW() -> Bool {
    guard didOpen(), owned(app), NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
    else { return false }
    for down in [true, false] {
      let k = CGEvent(keyboardEventSource: nil, virtualKey: 13, keyDown: down)!
      k.flags = [.maskCommand]
      k.postToPid(pid)
      wait(0.06)
    }
    wait(0.5)
    status("cmd-w")
    return didClose()
  }
  func children(_ e: AXUIElement) -> [AXUIElement] { attr(e, "AXChildren") as? [AXUIElement] ?? [] }
  func menuRestore() -> Bool {
    guard let bar = element(ax, "AXExtrasMenuBar"), let item = children(bar).first else {
      print("no status")
      return false
    }
    AXUIElementSetMessagingTimeout(item, 0.2)
    _ = press(item)
    wait(0.4)
    guard let popup = children(item).first else { return false }
    let rows = children(popup)
    let titles = rows.compactMap { attr($0, "AXTitle") as? String }
    guard titles.contains("退出 Xoop"), titles.contains("版本 \(version)"),
      let updates = rows.first(where: { attr($0, "AXTitle") as? String == "检查更新…" }),
      attr(updates, "AXEnabled") as? Bool == true,
      let settings = rows.first(where: { attr($0, "AXTitle") as? String == "设置…" })
    else {
      print("missing settings, enabled update action, Xoop name or version in status menu")
      return false
    }
    print("Xoop", version, "menu verified")
    _ = press(settings)
    let focused = waitForFocus()
    status("status menu")
    return focused
  }
  func reopen() -> Bool {
    if app.activationPolicy == .regular,
      let dock = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock")
        .first,
      let list = children(AXUIElementCreateApplication(dock.processIdentifier)).first,
      let icon = children(list).first(where: { entry in
        guard let url = attr(entry, "AXURL") as? URL else { return false }
        return url.standardizedFileURL.path == appURL.standardizedFileURL.path
      })
    {
      guard press(icon) == 0 else { return false }
      print("reopen via Dock")
    } else {
      guard !dock else {
        print("Test app Dock icon not found")
        return false
      }
      print("reopen via workspace")
      guard openApp().processIdentifier == pid else { return false }
    }
    let focused = waitForFocus()
    status("after reopen")
    return focused
  }
  guard didClose() else { return 6 }
  guard reopen() else { return 7 }
  guard cmdW() else { return 8 }
  guard menuRestore() else { return 9 }
  guard let closeAgain = element(window, "AXCloseButton") else { return 10 }
  _ = press(closeAgain)
  wait(0.5)
  status("second close")
  guard didClose() else { return 11 }
  guard (try? Data(contentsOf: host.appendingPathComponent(".loop-data/settings.json"))) == initial
  else { return 13 }
  return 0
}
exit(run())
