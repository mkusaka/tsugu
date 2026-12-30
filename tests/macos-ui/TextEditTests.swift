import AppKit
import Foundation
import XCTest


final class TextEditTests: XCTestCase {
    @MainActor
    func testStandardAndSKK() throws {
        continueAfterFailure = false
        // Stop XCTest before a default interruption handler can press a button.
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { _ in
            XCTFail("TSUGU_UI host-interruption")
            return true
        }
        let app = XCUIApplication(bundleIdentifier: "com.apple.TextEdit")
        guard app.state != .notRunning else {
            XCTFail("TSUGU_UI textedit-not-running")
            return
        }
        if let sheet = pendingSettingsSheet() {
            XCTFail("TSUGU_UI \(sheet)")
            return
        }
        app.activate()
        guard app.wait(for: .runningForeground, timeout: 10) else {
            let reason = pendingSettingsSheet() ?? "textedit-not-foreground"
            XCTFail("TSUGU_UI \(reason)")
            return
        }
        let title = "SCRATCH_DOCUMENT_ID"
        guard title.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil else {
            XCTFail("TSUGU_UI textedit-unprepared-fixture")
            return
        }
        let documents = app.windows.matching(NSPredicate(format: "title BEGINSWITH %@", title))
        let window = documents.firstMatch
        let prior = "PRIOR_DOCUMENT_ID"
        func expectedWindows() -> Bool {
            guard documents.count == 1 else { return false }
            if app.windows.count == 1 { return true }
            guard !prior.isEmpty, prior != title, app.windows.count == 2 else { return false }
            return app.windows.matching(NSPredicate(format: "title BEGINSWITH %@", prior)).count == 1
        }
        guard window.waitForExistence(timeout: 10), expectedWindows() else {
            XCTFail("TSUGU_UI unexpected-window")
            return
        }
        let editor = window.textViews.firstMatch
        guard editor.waitForExistence(timeout: 5), editor.isHittable else {
            XCTFail("TSUGU_UI missing-text-area")
            return
        }
        editor.click()

        // Pointer hit testing is only needed to click. A marked-text
        // panel or hidden cursor can cover the text view while typing.
        func focusFailure() -> String? {
            if app.state != .runningForeground ||
                NSWorkspace.shared.frontmostApplication?.bundleIdentifier != "com.apple.TextEdit" {
                switch NSWorkspace.shared.frontmostApplication?.bundleIdentifier {
                case "org.tsugu.inputmethod.Tsugu": return "background-ime"
                case "com.apple.systempreferences":
                    let settings = XCUIApplication(bundleIdentifier: "com.apple.systempreferences")
                    if settings.alerts.count > 0 { return "settings-alert" }
                    if settings.sheets.count > 0 { return settingsSheet(settings) }
                    let titles = ["Privacy & Security", "Keyboard", "Input Monitoring", "Accessibility"]
                    for (key, title) in zip(["privacy", "keyboard", "monitoring", "access"], titles) {
                        if settings.windows[title].exists { return "settings-" + key }
                    }
                    return "background-settings"
                case "com.apple.TextEdit": return "background-textedit"
                case "com.apple.Safari": return "background-safari"
                case "com.apple.ReportCrash", "com.apple.CrashReporter": return "background-crash"
                default: return "background-other"
                }
            }
            if app.alerts.count != 0 || app.sheets.count != 0 { return "modal" }
            if !expectedWindows() || app.windows.firstMatch.title.hasPrefix(title) == false { return "document" }
            if window.textViews.count != 1 || !editor.exists { return "editor" }
            return nil
        }
        func requireFocus(_ phase: String) -> Bool {
            let end = Date().addingTimeInterval(3)
            repeat {
                guard let failure = focusFailure() else { return true }
                if failure == firstUsePrompt {
                    XCTFail("TSUGU_UI \(firstUsePrompt)")
                    return false
                }
                if failure == "modal" || Date() >= end {
                    XCTFail("TSUGU_UI textedit-\(phase)-\(failure)")
                    return false
                }
                Thread.sleep(forTimeInterval: 0.1)
            } while true
        }
        func check(_ expected: String, _ phase: String) {
            let until = Date().addingTimeInterval(3)
            repeat {
                guard requireFocus(phase) else { return }
                if editor.value as? String == expected { return }
                Thread.sleep(forTimeInterval: 0.05)
            } while Date() < until
            // Never log AX text. Distinguish a bypassed input source from a
            // wrong conversion, an unintended newline and unavailable AX data.
            let actual = editor.value as? String
            let reason: String
            if actual == nil { reason = "no-ax-value" }
            else if actual == "日本語\n" { reason = "extra-return" }
            else if actual == "にほんご\n" { reason = "kana-return" }
            else if actual == "\n" { reason = "only-return" }
            else if actual == "にほんご " { reason = "literal-space" }
            else if actual?.contains("nihongo") == true { reason = "literal-keys" }
            else if actual?.contains("\n") == true { reason = "newline" }
            else if actual == "" { reason = "empty" }
            else if actual == "にほnご" { reason = "pending-n" }
            else if actual?.contains("に") == true { reason = "partial-kana" }
            else if actual?.contains("go") == true { reason = "partial-literal" }
            else { reason = "mismatch" }
            let driver = CGPreflightPostEventAccess() ? "physical" : "xctest"
            XCTFail("TSUGU_UI \(phase)-\(reason)-\(driver)")
        }
        func key(_ value: String, _ modifiers: XCUIElement.KeyModifierFlags = []) {
            guard requireFocus("key") else { return }
            if !letterKey(value, modifiers, app) {
                editor.typeKey(value, modifierFlags: modifiers)
            }
        }
        func special(_ value: XCUIKeyboardKey) {
            guard requireFocus("key") else { return }
            let codes: [(XCUIKeyboardKey, CGKeyCode)] = [
                (.leftArrow, 123), (.rightArrow, 124), (.space, 49),
                (.return, 36), (.escape, 53), (.delete, 51)
            ]
            if let code = codes.first(where: { $0.0 == value })?.1,
               physical(code, [], app) { return }
            editor.typeKey(value, modifierFlags: [])
        }
        func editMiddle() {
            for letter in "nigo" { key(String(letter)) }
            special(.leftArrow)
            for letter in "hon" { key(String(letter)) }
            special(.rightArrow)
        }

        #if TSUGU_TRIGGER_ONLY
        // The first sheet may be followed by another after real key input.
        // This separate trigger has no consent controls. Revisit only the
        // original random window with a known prefix, never delete or save.
        guard requireFocus("trigger"), let prefix = editor.value as? String,
              "nihongo".hasPrefix(prefix) else {
            XCTFail("TSUGU_UI unexpected-trigger-text")
            return
        }
        for letter in "nihongo" {
            if NSWorkspace.shared.frontmostApplication?.bundleIdentifier == "com.apple.systempreferences" {
                return
            }
            key(String(letter))
        }
        #elseif TSUGU_HOST_PROBE
        check("", "initial")
        key("7")
        check("7", "digit")
        special(.delete)
        check("", "deletion")
        #else
        check("", "initial")
        // The new standard session is already in hiragana mode.
        for letter in "nihongo" { key(String(letter)) }
        check("にほんご", "reading")
        special(.space)
        check("日本語", "candidate")
        special(.return)
        check("日本語", "standard")
        editMiddle()
        special(.space)
        special(.escape)
        special(.escape)
        check("日本語", "cancellation")
        editMiddle()
        special(.return)
        check("日本語にほんご", "middle")
        key("s", [.control, .shift])
        key("k", .shift)
        key("a")
        key("k", .shift)
        key("u")
        special(.return)
        check("日本語にほんご書く", "skk")
        #endif
    }
}
