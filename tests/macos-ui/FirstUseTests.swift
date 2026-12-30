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
        guard settings.wait(for: .runningForeground, timeout: 25),
              settings.sheets.firstMatch.waitForExistence(timeout: 8) else {
            XCTFail("TSUGU_UI first-use-sheet-missing")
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
        guard settingsSheet(settings) == firstUsePrompt,
              sheet.staticTexts.matching(name).firstMatch.exists,
              allow.isHittable, allow.isEnabled,
              settingsSheet(settings) == firstUsePrompt else {
            XCTFail("TSUGU_UI first-use-unverified")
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
