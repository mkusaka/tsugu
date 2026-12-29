import Foundation
import XCTest

// Generated only for a clean GitHub-hosted macOS login. The Rust launcher
// verifies the installed bundle, exact TIS IDs and original selection.
final class KeyboardTests: XCTestCase {
    @MainActor
    func testVisibleInputSources() throws {
        continueAfterFailure = false
        #if TSUGU_HOSTED_KEYBOARD
        let marker = "SCRATCH_DOCUMENT_ID"
        guard marker.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil else {
            XCTFail("TSUGU_UI keyboard-unprepared")
            return
        }
        // Never let a default XCTest handler accept or dismiss an interruption.
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { _ in
            XCTFail("TSUGU_UI keyboard-interruption")
            return true
        }
        let app = XCUIApplication(bundleIdentifier: "com.apple.systempreferences")
        guard app.wait(for: .runningForeground, timeout: 10) else {
            XCTFail("TSUGU_UI keyboard-not-foreground")
            return
        }
        let window = app.windows.firstMatch
        guard window.waitForExistence(timeout: 5), app.windows.count == 1 else {
            XCTFail("TSUGU_UI keyboard-window-count")
            return
        }

        func safe(_ sheets: Int) -> Bool {
            app.state == .runningForeground && app.windows.count == 1 &&
                app.alerts.count == 0 && app.dialogs.count == 0 && app.sheets.count == sheets
        }
        func named(_ elements: XCUIElementQuery, _ labels: [String]) -> XCUIElementQuery {
            elements.matching(NSPredicate(
                format: "title IN %@ OR label IN %@ OR value IN %@",
                labels as NSArray, labels as NSArray, labels as NSArray))
        }
        func unique(_ elements: XCUIElementQuery) -> XCUIElement? {
            let element = elements.firstMatch
            guard element.waitForExistence(timeout: 4), elements.count == 1,
                  element.isEnabled, element.isHittable else { return nil }
            return element
        }

        // Let the Input Sources link settle. Only accept a sheet after
        // independently checking its title, controls and modal depth.
        let sheet = app.sheets.firstMatch
        if !sheet.waitForExistence(timeout: 5) {
            guard safe(0), window.title == "Keyboard" else {
                XCTFail("TSUGU_UI keyboard-unexpected-pane")
                return
            }
            let label = named(window.staticTexts, ["Input Sources"])
            guard label.firstMatch.waitForExistence(timeout: 5), label.count == 1 else {
                XCTFail("TSUGU_UI keyboard-source-label-missing")
                return
            }
            let row = label.firstMatch
            let edits = named(window.buttons, ["Edit…", "Edit...", "Edit", "Edit Input Sources"])
            guard edits.firstMatch.waitForExistence(timeout: 5) else {
                XCTFail("TSUGU_UI keyboard-edit-absent")
                return
            }
            let aligned = edits.allElementsBoundByIndex.filter {
                $0.isHittable && $0.isEnabled && $0.frame.minX > row.frame.minX &&
                    abs($0.frame.midY - row.frame.midY) < 22
            }
            guard aligned.count == 1, row.isHittable, safe(0) else {
                XCTFail("TSUGU_UI keyboard-edit-row-unconfirmed")
                return
            }
            aligned[0].click()
        }
        guard sheet.waitForExistence(timeout: 5), safe(1),
              named(sheet.staticTexts, ["All Input Sources", "Input Sources"]).firstMatch.waitForExistence(timeout: 5),
              named(sheet.buttons, ["Done"]).count == 1 else {
            XCTFail("TSUGU_UI keyboard-source-sheet-unconfirmed")
            return
        }
        if named(sheet.staticTexts, ["Tsugu"]).count > 0 {
            // TIS must independently verify the exact source IDs.
            return
        }
        let plus = named(sheet.buttons, ["Add", "Add Input Source", "Add Input Source…", "Add input source", "Add Input Source...", "+", "add"])
        guard let openPicker = unique(plus), safe(1) else {
            XCTFail("TSUGU_UI keyboard-source-plus-missing")
            return
        }
        openPicker.click()
        let search = sheet.searchFields
        guard let field = unique(search), (field.value as? String ?? "").isEmpty else {
            XCTFail("TSUGU_UI keyboard-picker-search-missing")
            return
        }
        let depth = app.sheets.count
        guard (1...2).contains(depth), safe(depth) else {
            XCTFail("TSUGU_UI keyboard-picker-modal")
            return
        }
        let picker = app.sheets.element(boundBy: depth - 1)
        guard picker.searchFields.count == 1, named(picker.buttons, ["Cancel"]).count == 1,
              named(picker.buttons, ["Add"]).count == 1, safe(depth) else {
            XCTFail("TSUGU_UI keyboard-picker-unconfirmed")
            return
        }
        field.click()
        guard safe(depth), field.isHittable else {
            XCTFail("TSUGU_UI keyboard-search-focus-lost")
            return
        }
        field.typeText("Tsugu")
        let exact = named(picker.staticTexts, ["Tsugu"])
        guard let item = unique(exact), field.value as? String == "Tsugu", safe(depth) else {
            XCTFail("TSUGU_UI keyboard-tsugu-not-unique")
            return
        }
        item.click()
        let rows = picker.tableRows.allElementsBoundByIndex + picker.outlineRows.allElementsBoundByIndex
        let selected = rows.filter { $0.isSelected && named($0.staticTexts, ["Tsugu"]).count == 1 }
        guard selected.count == 1, exact.count == 1,
              let add = unique(named(picker.buttons, ["Add"])), safe(depth) else {
            XCTFail("TSUGU_UI keyboard-tsugu-selection-unconfirmed")
            return
        }
        // The standard Add action is the last permitted click. Do not
        // approve consent, dismiss warnings or interact with other UI.
        add.click()
        let end = Date().addingTimeInterval(6)
        repeat {
            if app.state != .runningForeground || app.alerts.count != 0 || app.dialogs.count != 0 {
                XCTFail("TSUGU_UI keyboard-confirmation-pending")
                return
            }
            if safe(1), app.sheets.searchFields.count == 0,
               named(app.sheets.firstMatch.staticTexts, ["Tsugu"]).count == 1 {
                return
            }
            Thread.sleep(forTimeInterval: 0.2)
        } while Date() < end
        XCTFail("TSUGU_UI keyboard-post-add-unconfirmed")
        #else
        XCTFail("TSUGU_UI keyboard-hosted-only")
        #endif
    }
}
