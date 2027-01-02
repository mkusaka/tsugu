import AppKit
import Foundation
import XCTest


// The hosted runner opens only the local CSP-restricted scratch fixture.
final class SafariTests: XCTestCase {
    @MainActor
    func testSafariStandardAndSKK() throws {
        continueAfterFailure = false
        // Stop XCTest before a default interruption handler can press a button.
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { _ in
            XCTFail("TSUGU_UI host-interruption")
            return true
        }
        let marker = "SCRATCH_DOCUMENT_ID"
        guard marker.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil else {
            XCTFail("TSUGU_UI safari-unprepared-fixture")
            return
        }
        let app = XCUIApplication(bundleIdentifier: "com.apple.Safari")
        guard app.state != .notRunning else {
            XCTFail("TSUGU_UI safari-not-running")
            return
        }
        if let sheet = pendingSettingsSheet() {
            XCTFail("TSUGU_UI \(sheet)")
            return
        }
        app.activate()
        guard app.wait(for: .runningForeground, timeout: 10) else {
            let reason = pendingSettingsSheet() ?? "safari-not-foreground"
            XCTFail("TSUGU_UI \(reason)")
            return
        }
        // A document title can change after every composition event. Keep
        // the browser window locator stable and anchor the textarea itself
        // to the unique aria-label of the local page.
        let window = app.windows.firstMatch
        let fixture = app.windows.matching(NSPredicate(format: "title CONTAINS %@", marker))
        guard fixture.firstMatch.waitForExistence(timeout: 10), app.windows.count == 1,
              window.title.contains(marker) else {
            XCTFail("TSUGU_UI safari-unexpected-window")
            return
        }
        // Restrict typing to a web textarea. Never address the URL bar, a
        // dialog, the window itself or Safari's application-level keyboard.
        let fields = window.webViews.textViews.matching(NSPredicate(
            format: "label == %@ OR title == %@ OR identifier == %@", marker, marker, marker
        ))
        let editor = fields.firstMatch
        guard editor.waitForExistence(timeout: 5), fields.count == 1, editor.isHittable else {
            XCTFail("TSUGU_UI safari-missing-text-area")
            return
        }
        editor.click()

        func focusFailure() -> String? {
            if app.state != .runningForeground ||
                NSWorkspace.shared.frontmostApplication?.bundleIdentifier != "com.apple.Safari" {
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
            if app.windows.count != 1 || !window.exists { return "window-count" }
            if fields.count != 1 || !editor.exists { return "field-count" }
            // isHittable describes pointer interaction. WebKit can report
            // false immediately after typing while the textarea still owns
            // keyboard focus. Require positive DOM focus evidence instead.
            if window.title.contains(marker + "-paused") { return "dom-blurred" }
            let stages = ["ready", "digit", "cleared", "editing", "composing", "standard", "both"]
            if !stages.contains(where: { window.title.contains(marker + "-" + $0) }) {
                return "dom-unconfirmed"
            }
            return nil
        }

        func focused() -> Bool { focusFailure() == nil }

        var phase = "ready"
        func requireFocus() -> Bool {
            let end = Date().addingTimeInterval(3)
            repeat {
                guard let failure = focusFailure() else { return true }
                if failure == firstUsePrompt {
                    XCTFail("TSUGU_UI \(firstUsePrompt)")
                    return false
                }
                if failure == "modal" || Date() >= end {
                    XCTFail("TSUGU_UI safari-\(phase)-\(failure)")
                    return false
                }
                RunLoop.main.run(until: Date().addingTimeInterval(0.1))
            } while true
        }

        func showsStage(_ stage: String) -> Bool {
            let token = marker + "-" + stage
            // A tab's title can lag behind the web process. The local page
            // mirrors the same committed DOM state into a visible paragraph.
            let status = NSPredicate(
                format: "value == %@ OR label == %@ OR title == %@", token, token, token
            )
            return window.webViews.staticTexts.matching(status).firstMatch.exists ||
                window.title.contains(token)
        }

        func check(_ stage: String, _ expected: String, afterDelete: Bool = false) {
            let until = Date().addingTimeInterval(10)
            var refocused = false
            repeat {
                if focusFailure() == firstUsePrompt {
                    XCTFail("TSUGU_UI \(firstUsePrompt)")
                    return
                }
                // Never replay input. If the page lost DOM focus while
                // publishing an already correct value, refocus that exact
                // scratch field once and verify the DOM and AX again.
                if !refocused, focusFailure() == "dom-blurred",
                   editor.isHittable, editor.value as? String == expected, focusFailure() == "dom-blurred" {
                    refocused = true
                    editor.click()
                }
                if afterDelete && focused() && showsStage("cleared"),
                   let value = editor.value as? String, value == "\n" || value.isEmpty {
                    return
                }
                if focused() && editor.value as? String == expected && showsStage(stage) {
                    return
                }
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            } while Date() < until
            // Expose no AX text. Distinguish a missed physical key from
            // delayed DOM confirmation, composition, and stale AX text.
            let reason: String
            if let failure = focusFailure() { reason = failure }
            else if editor.value as? String == expected { reason = "dom-unconfirmed" }
            else if showsStage(stage) { reason = "ax-unconfirmed" }
            else if showsStage("composing") { reason = "composing" }
            else if showsStage("ready") { reason = "empty" }
            else { reason = "mismatch" }
            XCTFail("TSUGU_UI safari-\(stage)-\(reason)")
        }

        func key(_ value: String, _ modifiers: XCUIElement.KeyModifierFlags = []) {
            guard requireFocus() else { return }
            if !letterKey(value, modifiers, app) {
                editor.typeKey(value, modifierFlags: modifiers)
            }
        }

        func commit() {
            guard requireFocus() else { return }
            if !physical(36, [], app) { editor.typeKey(XCUIKeyboardKey.return, modifierFlags: []) }
        }

        check("ready", "")
        #if TSUGU_HOST_PROBE
        key("7")
        check("digit", "7")
        guard requireFocus() else { return }
        if !physical(51, [], app) { editor.typeKey(XCUIKeyboardKey.delete, modifierFlags: []) }
        check("ready", "", afterDelete: true)
        #else
        phase = "reading"
        for (offset, letter) in "nihongo".enumerated() {
            phase = offset == 0 ? "first-key" : "reading"
            key(String(letter))
        }
        check("composing", "にほんご")
        phase = "conversion"
        guard requireFocus() else { return }
        if !physical(49, [], app) { editor.typeKey(XCUIKeyboardKey.space, modifierFlags: []) }
        phase = "return"
        commit()
        check("standard", "日本語")

        phase = "skk"
        key("s", [.control, .shift])
        key("k", .shift)
        key("a")
        key("k", .shift)
        key("u")
        commit()
        check("both", "日本語書く")
        #endif
    }
}
