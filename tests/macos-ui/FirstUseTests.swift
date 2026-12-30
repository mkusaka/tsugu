import AppKit
import XCTest

final class FirstUseTests: XCTestCase {
    @MainActor
    func testTsuguInputSourceOnly() throws {
        continueAfterFailure = false
        #if TSUGU_HOSTED_FIRST_USE
        let marker = "SCRATCH_DOCUMENT_ID"
        guard marker.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil else {
            XCTFail("TSUGU_UI first-use-unprepared")
            return
        }
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { _ in
            XCTFail("TSUGU_UI first-use-interruption")
            return true
        }
        let settings = XCUIApplication(bundleIdentifier: "com.apple.systempreferences")
        // Keyboard settings may have opened behind the signed input client.
        // Query existing sheets before requiring Settings to be foreground.
        func hasSheet() -> Bool {
            settings.state != .notRunning && settings.sheets.firstMatch.exists
        }
        if !hasSheet() && settings.state != .runningForeground {
            // In-process NSTextView.keyDown can bypass the OS's first-use
            // trigger. Issue one targeted key only to our verified text view.
            let id = "org.tsugu.tests.InputHost"
            let host = XCUIApplication(bundleIdentifier: id)
            guard host.state == .runningForeground,
                  NSWorkspace.shared.frontmostApplication?.bundleIdentifier == id,
                  host.windows.count == 1, host.sheets.count == 0,
                  host.dialogs.count == 0, host.alerts.count == 0 else {
                XCTFail("TSUGU_UI first-use-prime-focus")
                return
            }
            let window = host.windows[marker]
            let editor = window.textViews.firstMatch
            guard window.exists, window.textViews.count == 1,
                  editor.exists, editor.isEnabled,
                  host.state == .runningForeground, !hasSheet() else {
                XCTFail("TSUGU_UI first-use-prime-view")
                return
            }
            editor.typeKey("n", modifierFlags: [])
        }
        let end = Date().addingTimeInterval(25)
        while !hasSheet() && Date() < end {
            Thread.sleep(forTimeInterval: 0.2)
        }
        guard hasSheet() else {
            if settings.state == .notRunning {
                XCTFail("TSUGU_UI first-use-settings-absent")
            } else {
                XCTFail("TSUGU_UI first-use-sheet-missing")
            }
            return
        }
        if settings.state != .runningForeground {
            // No launch or navigation. Bring the existing sheet forward.
            guard settings.sheets.count == 1, settings.alerts.count == 0,
                  settings.dialogs.count == 0 else {
                XCTFail("TSUGU_UI first-use-background-modal")
                return
            }
            settings.activate()
        }
        guard settings.wait(for: .runningForeground, timeout: 8),
              settings.sheets.firstMatch.waitForExistence(timeout: 5) else {
            XCTFail("TSUGU_UI first-use-background")
            return
        }
        let sheet = settings.sheets.firstMatch
        let allow = sheet.buttons["Allow"]
        // Require the exact product name in the activation sentence.
        // Do not match a similar name or a separate explanatory label.
        let product = #"(?s).*(?:[“"‘']Tsugu[”"’']|\bTsugu (?i:as an input source|input source|to be enabled|is an input source)\b).*"#
        let name = NSPredicate(
            format: "title MATCHES %@ OR label MATCHES %@ OR value MATCHES %@",
            product, product, product)
        guard settingsSheet(settings) == firstUsePrompt else {
            XCTFail("TSUGU_UI first-use-unverified")
            return
        }
        guard sheet.staticTexts.matching(name).firstMatch.exists else {
            XCTFail("TSUGU_UI first-use-product")
            return
        }
        guard allow.isHittable, allow.isEnabled,
              settingsSheet(settings) == firstUsePrompt,
              sheet.staticTexts.matching(name).firstMatch.exists else {
            XCTFail("TSUGU_UI first-use-button")
            return
        }
        allow.click()
        guard sheet.waitForNonExistence(timeout: 15), settings.alerts.count == 0,
              settings.dialogs.count == 0, settings.sheets.count == 0 else {
            XCTFail("TSUGU_UI first-use-not-closed")
            return
        }
        #else
        XCTFail("TSUGU_UI first-use-hosted-only")
        #endif
    }
}
