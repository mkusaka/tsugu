import AppKit
import XCTest
import CoreGraphics

// XCTest can synthesize Unicode instead of a hardware key. Where posting
// is already authorized, exercise the actual key layout and IMK dispatch.
// Never request permissions or type into a different process.
@MainActor
private func physical(_ code: CGKeyCode, _ flags: CGEventFlags, _ app: XCUIApplication) -> Bool {
    guard CGPreflightPostEventAccess() else { return false }
    guard app.state == .runningForeground,
          NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.apple.SCRATCH_HOST",
          let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true),
          let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false) else {
        XCTFail("TSUGU_UI physical-target-lost")
        return true
    }
    down.flags = flags
    up.flags = flags
    down.post(tap: .cghidEventTap)
    up.post(tap: .cghidEventTap)
    Thread.sleep(forTimeInterval: 0.12)
    return true
}

@MainActor
private func letterKey(_ value: String, _ modifiers: XCUIElement.KeyModifierFlags,
                       _ app: XCUIApplication) -> Bool {
    let codes: [String: CGKeyCode] = ["n": 45, "i": 34, "h": 4, "o": 31, "g": 5,
                                     "s": 1, "k": 40, "a": 0, "u": 32, "7": 26]
    guard let code = codes[value] else { return false }
    var flags: CGEventFlags = []
    if modifiers.contains(.shift) { flags.insert(.maskShift) }
    if modifiers.contains(.control) { flags.insert(.maskControl) }
    return physical(code, flags, app)
}
