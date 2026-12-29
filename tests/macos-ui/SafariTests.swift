import Foundation
import XCTest

// The hosted runner opens only the local CSP-restricted scratch fixture.
final class SafariTests: XCTestCase {
    @MainActor
    func testSafariStandardAndSKK() throws {
        continueAfterFailure = false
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
        app.activate()
        guard app.wait(for: .runningForeground, timeout: 10) else {
            XCTFail("TSUGU_UI safari-not-foreground")
            return
        }
        let window = app.windows.matching(NSPredicate(format: "title CONTAINS %@", marker)).firstMatch
        guard window.waitForExistence(timeout: 10), app.windows.count == 1 else {
            XCTFail("TSUGU_UI safari-unexpected-window")
            return
        }
        // Restrict typing to a web textarea. Never address the URL bar, a
        // dialog, the window itself or Safari's application-level keyboard.
        let fields = window.webViews.textViews
        let editor = fields.firstMatch
        guard editor.waitForExistence(timeout: 5), fields.count == 1, editor.isHittable else {
            XCTFail("TSUGU_UI safari-missing-text-area")
            return
        }
        editor.click()

        func focused() -> Bool {
            return app.state == .runningForeground && app.windows.count == 1 &&
                window.exists && fields.count == 1 && editor.exists && editor.isHittable &&
                !window.title.contains(marker + "-paused")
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

        func check(_ stage: String, _ expected: String) {
            let until = Date().addingTimeInterval(10)
            repeat {
                if focused() && editor.value as? String == expected && showsStage(stage) {
                    return
                }
                Thread.sleep(forTimeInterval: 0.05)
            } while Date() < until
            // Expose no AX text. Distinguish a missed physical key from
            // delayed DOM confirmation, composition, and stale AX text.
            let reason: String
            if !focused() { reason = "focus-lost" }
            else if editor.value as? String == expected { reason = "dom-unconfirmed" }
            else if showsStage(stage) { reason = "ax-unconfirmed" }
            else if showsStage("composing") { reason = "composing" }
            else if showsStage("ready") { reason = "empty" }
            else { reason = "mismatch" }
            XCTFail("TSUGU_UI safari-\(stage)-\(reason)")
        }

        func key(_ value: String, _ modifiers: XCUIElement.KeyModifierFlags = []) {
            guard focused() else {
                XCTFail("TSUGU_UI safari-focus-lost")
                return
            }
            editor.typeKey(value, modifierFlags: modifiers)
        }

        func commit() {
            guard focused() else {
                XCTFail("TSUGU_UI safari-focus-lost")
                return
            }
            editor.typeKey(XCUIKeyboardKey.return, modifierFlags: [])
        }

        check("ready", "")
        #if TSUGU_HOST_PROBE
        key("7")
        check("digit", "7")
        guard focused() else {
            XCTFail("TSUGU_UI safari-focus-lost")
            return
        }
        editor.typeKey(XCUIKeyboardKey.delete, modifierFlags: [])
        check("ready", "")
        #else
        key("j", [.control, .shift])
        for letter in "nihongo" { key(String(letter)) }
        key(" ")
        commit()
        check("standard", "日本語")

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
