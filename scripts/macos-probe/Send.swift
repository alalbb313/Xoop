import AppKit
import ApplicationServices

func fail(_ reason: String) -> Never {
  FileHandle.standardError.write(Data(("probe stopped: " + reason + "\n").utf8))
  exit(4)
}
let args = CommandLine.arguments
guard (6...7).contains(args.count), let pid = Int32(args[1]), let number = Int(args[2]), pid > 1, number > 0,
  let app = NSRunningApplication(processIdentifier: pid)
else { fail("invalid test target") }
let token = args[3]
let bundle = args[4]
let mode = args[5]
let testsFn = mode == "fn-key" || mode == "fn-pointer"
guard testsFn ? args.count == 7 : (args.count == 6 && ["baseline", "active", "excluded", "drag", "gestures"].contains(mode)),
  token.hasPrefix("touch-"), ["local.loop.probe", "local.loop.probe.excluded"].contains(bundle),
  app.bundleIdentifier == bundle
else { fail("not an owned test target") }
let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let executable = root.appendingPathComponent(bundle + ".app/Contents/MacOS/Target")
guard app.executableURL?.standardizedFileURL == executable.standardizedFileURL else {
  fail("unexpected executable")
}
guard AXIsProcessTrusted(), mode == "gestures" || CGPreflightPostEventAccess() else {
  fail("read-only permission check failed")
}
func read(_ obj: AXUIElement, _ key: String) -> CFTypeRef? {
  var value: CFTypeRef?
  for _ in 1...8 {
    let err = AXUIElementCopyAttributeValue(obj, key as CFString, &value)
    if err == .success { return value }
    if err != .cannotComplete {
      print(key, err.rawValue)
      return nil
    }
    wait(0.10)
  }
  print(key, "cannot complete")
  return nil
}
// Do not dispatch on a stale target if focus changes during an AX query.
func guardTarget() -> CGRect {
  guard !app.isTerminated else { fail("target gone") }
  guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else {
    fail("probe not frontmost via workspace")
  }
  let owner = AXUIElementCreateApplication(pid)
  guard read(owner, "AXFrontmost") as? Bool == true else { fail("app not AX frontmost") }
  var actual: pid_t = 0
  guard AXUIElementGetPid(owner, &actual) == .success, actual == pid,
    let item = read(owner, "AXFocusedWindow"), CFGetTypeID(item) == AXUIElementGetTypeID(),
    read(item as! AXUIElement, "AXTitle") as? String == "Xoop probe " + token
  else { fail("unexpected focused window") }
  guard
    let list = CGWindowListCopyWindowInfo(
      [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]],
    let window = list.first(where: {
      ($0[kCGWindowNumber as String] as? Int) == number
        && ($0[kCGWindowOwnerPID as String] as? Int32) == pid
    }),
    let frame = CGRect(
      dictionaryRepresentation: window[kCGWindowBounds as String] as! CFDictionary),
    NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
  else { fail("incorrect window id") }
  return frame
}
func wait(_ seconds: Double) { RunLoop.current.run(until: Date(timeIntervalSinceNow: seconds)) }
func send(_ code: UInt16, _ pressed: Bool, _ shift: Bool) {
  guard [60, 48, 53, 123, 124, 125, 126].contains(code),
    let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: pressed)
  else { fail("bad event") }
  if code == 60 { event.type = .flagsChanged }
  event.flags = shift ? CGEventFlags(rawValue: 0x20004) : []
  event.setIntegerValueField(.keyboardEventKeycode, value: Int64(code))
  if let point = CGEvent(source: nil)?.location { event.location = point }
  _ = guardTarget()
  event.post(tap: .cghidEventTap)
  wait(code == 60 ? 0.045 : 0.004)
}
func pair(_ code: UInt16, shift: Bool = true) {
  send(code, true, shift)
  send(code, false, shift)
}
for _ in 1...40 {
  if NSWorkspace.shared.frontmostApplication?.processIdentifier == pid { break }
  wait(0.10)
}
wait(0.35)
guard
  CGEventSource.flagsState(.hidSystemState).intersection([
    .maskShift, .maskControl, .maskCommand, .maskAlternate,
  ]).isEmpty
else { fail("modifier already held") }
let initial = guardTarget()
if mode == "gestures" {
  print("owned window ready", pid, number, initial)
  exit(0)
}
func expectLeftHalf(_ final: CGRect) {
  let screen = CGDisplayBounds(CGMainDisplayID())
  guard initial != final, abs(final.width - screen.width / 2) < 25,
    final.height > screen.height * 0.72,
    abs(final.minX - screen.minX) < 25
  else { fail("expected left half of main display") }
}
func dragOwnedWindow() {
  guard !CGEventSource.buttonState(.hidSystemState, button: .left),
    let origin = CGEvent(source: nil)?.location
  else { fail("physical input in progress") }
  let start = CGPoint(x: initial.midX, y: initial.minY + 14)
  let screen = CGDisplayBounds(CGMainDisplayID())
  let end = CGPoint(x: screen.minX + 17, y: screen.midY)
  guard screen.contains(start) else { fail("wrong display") }
  func checkTitlebar() {
    var hit: AXUIElement? = nil
    var actual: pid_t = 0
    guard
      AXUIElementCopyElementAtPosition(
        AXUIElementCreateSystemWide(), Float(start.x), Float(start.y), &hit) == .success,
      let hit = hit, AXUIElementGetPid(hit, &actual) == .success, actual == pid
    else { fail("titlebar is obstructed") }
  }
  func post(_ kind: CGEventType, _ point: CGPoint) {
    let mouse = CGEvent(
      mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)!
    mouse.flags = []
    mouse.setIntegerValueField(.mouseEventClickState, value: 1)
    mouse.setIntegerValueField(.mouseEventWindowUnderMousePointer, value: Int64(number))
    mouse.setIntegerValueField(
      .mouseEventWindowUnderMousePointerThatCanHandleThisEvent, value: Int64(number))
    _ = guardTarget()
    if kind == .leftMouseDown { checkTitlebar() }
    mouse.post(tap: .cghidEventTap)
  }
  checkTitlebar()
  post(.mouseMoved, start)
  wait(0.06)
  post(.leftMouseDown, start)
  wait(0.14)
  for step in 1...15 {
    let t = CGFloat(step) / 15.0
    post(
      .leftMouseDragged,
      CGPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t))
    wait(0.026)
  }
  wait(0.24)
  post(.leftMouseUp, end)
  wait(0.60)
  let final = guardTarget()
  CGWarpMouseCursorPosition(origin)
  print("owned drag frames", initial, final)
  expectLeftHalf(final)
}
if mode == "drag" {
  dragOwnedWindow()
  exit(0)
}

// Only send synthetic Fn to an independently launched host and a verified
// test window. No settings from the user's running Xoop are shared.
func fnOwnedWindow() {
  let screen = CGDisplayBounds(CGMainDisplayID())
  let start = CGPoint(x: initial.midX, y: initial.midY)
  let end = CGPoint(x: start.x - 100, y: start.y)
  guard bundle == "local.loop.probe", token == "touch-" + root.lastPathComponent + "-" + mode,
    let xoopPID = Int32(args[6]), xoopPID > 1, xoopPID != pid,
    let xoop = NSRunningApplication(processIdentifier: xoopPID),
    xoop.executableURL?.standardizedFileURL == root.appendingPathComponent("runtime/xoop").standardizedFileURL,
    !CGEventSource.keyState(.hidSystemState, key: 63),
    !CGEventSource.buttonState(.hidSystemState, button: .left),
    !CGEventSource.buttonState(.hidSystemState, button: .right),
    let origin = CGEvent(source: nil)?.location, screen.contains(start), screen.contains(end),
    initial.contains(end)
  else { fail("missing test host, wrong display, or physical input in progress") }

  func beforeEvent() {
    guard !xoop.isTerminated, initial == guardTarget() else {
      fail("test copy disappeared or resized the window before Fn release")
    }
  }
  func overlayVisible() -> Bool {
    guard let list = CGWindowListCopyWindowInfo(
      [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
    else { fail("cannot query overlay") }
    return list.contains { entry in
      guard entry[kCGWindowOwnerPID as String] as? Int32 == xoopPID,
        let level = entry[kCGWindowLayer as String] as? Int, level > 0,
        let alpha = entry[kCGWindowAlpha as String] as? Double, alpha > 0,
        let bounds = CGRect(dictionaryRepresentation: entry[kCGWindowBounds as String] as! CFDictionary)
      else { return false }
      return abs(bounds.width - screen.width) < 3 && abs(bounds.height - screen.height) < 3
        && bounds.contains(start)
    }
  }
  func key(_ code: UInt16, down: Bool) {
    guard code == 63 || code == 123,
      let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)
    else { fail("could not construct Fn event") }
    if code == 63 { event.type = .flagsChanged }
    event.flags = code != 63 || down ? .maskSecondaryFn : []
    event.setIntegerValueField(.keyboardEventKeycode, value: Int64(code))
    event.location = CGEvent(source: nil)!.location
    beforeEvent()
    event.post(tap: .cghidEventTap)
    wait(0.05)
  }
  func move(_ point: CGPoint, fn: Bool) {
    var hit: AXUIElement?
    var owner: pid_t = 0
    guard AXUIElementCopyElementAtPosition(AXUIElementCreateSystemWide(),
      Float(point.x), Float(point.y), &hit) == .success, let hit = hit,
      AXUIElementGetPid(hit, &owner) == .success, owner == pid,
      let event = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved,
        mouseCursorPosition: point, mouseButton: .left)
    else { fail("pointer destination is obstructed") }
    event.flags = fn ? .maskSecondaryFn : []
    event.setIntegerValueField(.mouseEventWindowUnderMousePointer, value: Int64(number))
    beforeEvent()
    event.post(tap: .cghidEventTap)
    wait(0.10)
  }
  guard !overlayVisible() else { fail("overlay already open before pressing Fn") }
  move(start, fn: false)
  key(63, down: true)
  for _ in 1...40 {
    if overlayVisible() { break }
    wait(0.05)
  }
  let shown = overlayVisible()
  if shown {
    if mode == "fn-key" {
      key(123, down: true)
      key(123, down: false)
    } else {
      move(end, fn: true)
    }
    wait(0.20)
  }
  let held = overlayVisible()
  key(63, down: false)
  wait(0.55)
  let final = guardTarget()
  CGWarpMouseCursorPosition(origin)
  print(mode, "overlay at Fn press", shown, "while held", held,
    "after release", overlayVisible(), "frames", initial, final)
  guard shown && held && !overlayVisible() else { fail("Fn overlay visibility mismatch") }
  expectLeftHalf(final)
}
if testsFn {
  fnOwnedWindow()
  exit(0)
}

// Unmodified Right, Shift+Tab, Shift+Right followed by Escape, then Shift+Left.
pair(124, shift: false)
send(60, true, true)
pair(48)
pair(124)
pair(53)
send(60, false, false)
wait(0.40)
guard initial == guardTarget() else { fail("unexpected resize on cancel") }
send(60, true, true)
pair(123)
send(60, false, false)
wait(0.55)
let final = guardTarget()
print("test-only window frames", initial, final)
if mode == "active" {
  expectLeftHalf(final)
  // Run packaged requests against an explicit, verified test window only.
  // Undo must be able to see the history recorded by the global shortcut.
  func command(_ arguments: [String], expected: CGRect) {
    _ = guardTarget()
    let command = Process()
    command.executableURL = root.appendingPathComponent("runtime/xoop")
    command.arguments = arguments
    do { try command.run() } catch { fail("unable to run Xoop client") }
    command.waitUntilExit()
    wait(0.18)
    let actual = guardTarget()
    guard command.terminationStatus == 0, actual == expected else {
      fail("unexpected layout for \(arguments), got \(actual) expected \(expected)")
    }
    print("IPC", arguments.first!, "PASS", actual)
  }
  command(["run","undo","--window-id",String(number)],expected:initial)
  command(["loop://run/left-half?windowID=\(number)"],expected:final)
  command(["run","initial-frame","--window-id",String(number)],expected:initial)
} else if final != initial {
  fail("unmatched or excluded window was moved")
}
