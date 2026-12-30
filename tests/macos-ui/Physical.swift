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

private let firstUsePrompt = "settings-sheet-tsugu-input-enable-source-allow-deny"

// Before activating a host, leave an existing Settings sheet untouched.
@MainActor
private func pendingSettingsSheet() -> String? {
    guard NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.apple.systempreferences"
    else { return nil }
    let settings = XCUIApplication(bundleIdentifier: "com.apple.systempreferences")
    if settings.alerts.count > 0 { return "settings-alert" }
    if settings.dialogs.count > 0 { return "settings-dialog" }
    return settings.sheets.count > 0 ? settingsSheet(settings) : nil
}

// Read-only classification on a disposable login. Match only known UI terms
// and return fixed flags. Never echo a title, message, button or field.
@MainActor
private func settingsSheet(_ settings: XCUIApplication) -> String {
    let sheet = settings.sheets.firstMatch
    let all = sheet.descendants(matching: .any)
    var tags = ["settings-sheet"]
    for (label, word) in [
        ("tsugu", "Tsugu"), ("keyboard", "keyboard"), ("input", "input"),
        ("monitor", "monitor"), ("accessibility", "accessibility"),
        ("privacy", "privacy"), ("secure", "secure"), ("password", "password"),
        ("keystrokes", "keystrokes"), ("authorize", "authorize"),
        ("change", "change"), ("permission", "permission"),
        ("enable", "enable"), ("review", "review"), ("source", "source")
    ] {
        let matches = NSPredicate(
            format: "title CONTAINS[c] %@ OR label CONTAINS[c] %@ OR value CONTAINS[c] %@",
            word, word, word)
        if all.matching(matches).firstMatch.exists { tags.append(label) }
    }
    for (label, button) in [
        ("allow", "Allow"), ("deny", "Don’t Allow"), ("cancel", "Cancel"),
        ("confirm", "OK"), ("done", "Done"), ("open", "Open System Settings"),
        ("add", "Add"), ("later", "Not Now"), ("continue", "Continue"),
        ("enable-button", "Enable"), ("settings", "Open Settings")
    ] {
        if sheet.buttons[button].exists { tags.append(label) }
    }
    if sheet.secureTextFields.count > 0 { tags.append("credential-field") }
    let fingerprint = tags.joined(separator: "-")
    // The macOS 15 sheet also contains the word "keyboard". Accept
    // that exact variant only on 15. Neither match authorizes a click.
    let legacy = ProcessInfo.processInfo.operatingSystemVersion.majorVersion == 15 &&
        fingerprint == "settings-sheet-tsugu-keyboard-input-enable-source-allow-deny"
    guard fingerprint == firstUsePrompt || legacy else { return fingerprint }
    // Never promote a partial, nested or ambiguous match to a known prompt.
    // A changed dialog is an ordinary unexpected failure. Inspect only.
    guard settings.state == .runningForeground, settings.alerts.count == 0,
          settings.dialogs.count == 0, settings.sheets.count == 1,
          sheet.buttons.count == 2, sheet.secureTextFields.count == 0,
          sheet.buttons["Allow"].exists, sheet.buttons["Don’t Allow"].exists,
          NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.apple.systempreferences"
    else { return "settings-sheet-unverified" }
    return firstUsePrompt
}
