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
        guard sheet.waitForExistence(timeout: 6) else {
            XCTFail("TSUGU_UI keyboard-no-source-sheet")
            return
        }
        guard safe(1) else {
            XCTFail("TSUGU_UI keyboard-source-modal")
            return
        }
        // SwiftUI exposes some row titles as an accessibility label on
        // the container rather than as an AXStaticText child.
        let titles = ["All Input Sources", "Input Sources", "Show Input menu in menu bar",
                      "Show Input menu in menu bar when available", "Use smart quotes and dashes",
                      "Correct spelling automatically", "Capitalize words automatically",
                      "Automatically switch to a document’s input source"]
        let pane = named(sheet.descendants(matching: .any), titles)
        guard pane.firstMatch.waitForExistence(timeout: 6) else {
            XCTFail("TSUGU_UI keyboard-source-labels-absent")
            return
        }
        guard named(sheet.buttons, ["Done"]).count == 1 else {
            XCTFail("TSUGU_UI keyboard-source-done-absent")
            return
        }
        if named(sheet.descendants(matching: .any), ["Tsugu"]).count > 0 {
            // TIS must independently verify the exact source IDs.
            return
        }
        let plus = named(sheet.buttons, ["Add", "Add Input Source", "Add Input Source…",
                                         "Add input source", "Add Input Source...", "+", "add",
                                         "Add an input source", "Add input source…"])
        guard plus.firstMatch.waitForExistence(timeout: 4) else {
            XCTFail("TSUGU_UI keyboard-source-plus-absent")
            return
        }
        guard let openPicker = unique(plus), safe(1) else {
            XCTFail("TSUGU_UI keyboard-source-plus-not-actionable")
            return
        }
        openPicker.click()
        guard app.sheets.searchFields.firstMatch.waitForExistence(timeout: 6) else {
            XCTFail("TSUGU_UI keyboard-picker-search-missing")
            return
        }
        let depth = app.sheets.count
        guard (1...2).contains(depth), safe(depth) else {
            XCTFail("TSUGU_UI keyboard-picker-modal")
            return
        }
        // An outer sheet also sees all of a nested sheet's descendants.
        // Bind to the leaf containing exactly one Add and Cancel button.
        let leaves = app.sheets.allElementsBoundByIndex.filter {
            $0.sheets.count == 0 && $0.searchFields.count == 1 &&
                named($0.buttons, ["Cancel"]).count == 1 &&
                named($0.buttons, ["Add"]).count == 1
        }
        guard leaves.count == 1, safe(depth) else {
            XCTFail("TSUGU_UI keyboard-picker-unconfirmed")
            return
        }
        let picker = leaves[0]
        guard let field = unique(picker.searchFields), (field.value as? String ?? "").isEmpty else {
            XCTFail("TSUGU_UI keyboard-picker-search-busy")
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
        // Only finish the verified Input Sources pane after Add. Do not
        // approve consent, dismiss warnings or interact with other UI.
        add.click()
        // Closing the picker is the UI postcondition. The outer sheet can
        // also close, or group the new source by language. The Rust caller
        // independently requires an exact enabled-list match before selection.
        let end = Date().addingTimeInterval(30)
        repeat {
            if app.state != .runningForeground || app.alerts.count != 0 || app.dialogs.count != 0 {
                XCTFail("TSUGU_UI keyboard-confirmation-pending")
                return
            }
            if safe(0) {
                // Leave no settings search field competing for keyboard focus.
                app.terminate()
                return
            }
            if safe(1), !sheet.searchFields.firstMatch.exists, pane.firstMatch.exists,
               let done = unique(named(sheet.buttons, ["Done"])), safe(1) {
                done.click()
                guard sheet.waitForNonExistence(timeout: 6), safe(0) else {
                    XCTFail("TSUGU_UI keyboard-sheet-did-not-close")
                    return
                }
                app.terminate()
                return
            }
            Thread.sleep(forTimeInterval: 0.2)
        } while Date() < end
        XCTFail("TSUGU_UI keyboard-picker-did-not-close")
        #else
        XCTFail("TSUGU_UI keyboard-hosted-only")
        #endif
    }
}
