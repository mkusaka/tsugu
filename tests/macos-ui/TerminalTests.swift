import AppKit
import XCTest

final class TerminalTests: XCTestCase {
    @MainActor
    func testReader() {
        continueAfterFailure = false
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { _ in
            XCTFail("TSUGU_UI terminal-interruption")
            return true
        }
        let name = "SCRATCH_DOCUMENT_ID"
        let bundle = "com.apple.Terminal"
        guard name.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil,
              NSRunningApplication.runningApplications(withBundleIdentifier: bundle).count == 1 else {
            XCTFail("TSUGU_UI terminal-unconfirmed-process")
            return
        }
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent(name)
        let app = XCUIApplication(bundleIdentifier: bundle)
        let window = app.windows.firstMatch
        let readers = window.textViews.matching(
            NSPredicate(format: "value CONTAINS %@", "Reader-" + name))
        let area = readers.firstMatch
        let files = FileManager.default
        func live() -> Bool {
            app.state == .runningForeground &&
                NSWorkspace.shared.frontmostApplication?.bundleIdentifier == bundle &&
                app.alerts.count == 0 && app.dialogs.count == 0 && app.sheets.count == 0 &&
                app.windows.count == 1 && window.title.contains(name) &&
                window.textViews.count == 1 && readers.count == 1 && area.isEnabled &&
                files.fileExists(atPath: root.appendingPathComponent("ready").path) &&
                !files.fileExists(atPath: root.appendingPathComponent("stop").path) &&
                !files.fileExists(atPath: root.appendingPathComponent("stopped").path)
        }
        guard area.waitForExistence(timeout: 5), live() else {
            XCTFail("TSUGU_UI terminal-reader-unconfirmed")
            return
        }
        var key = 0
        func authorizeKey() -> Bool {
            guard live() else { return false }
            let challenge = root.appendingPathComponent("request-\(key)")
            let ack = root.appendingPathComponent("ack-\(key)")
            guard !files.fileExists(atPath: ack.path) else { return false }
            do { try Data().write(to: challenge, options: .withoutOverwriting) }
            catch { return false }
            let end = ProcessInfo.processInfo.systemUptime + 2
            while !files.fileExists(atPath: ack.path) {
                if ProcessInfo.processInfo.systemUptime >= end { return false }
                Thread.sleep(forTimeInterval: 0.02)
            }
            key += 1
            return live()
        }
        #if TSUGU_HOST_PROBE
        guard authorizeKey() else {
            XCTFail("TSUGU_UI terminal-digit-focus")
            return
        }
        area.typeKey("7", modifierFlags: [])
        #else
        // The next printable key commits the selected conversion. Remove
        // its new preedit with Backspace. Never type Return or a command.
        for letter in "nihongo a" {
            guard authorizeKey() else {
                XCTFail("TSUGU_UI terminal-focus")
                return
            }
            if letter == " " { area.typeKey(XCUIKeyboardKey.space, modifierFlags: []) }
            else { area.typeKey(String(letter), modifierFlags: []) }
        }
        guard authorizeKey() else {
            XCTFail("TSUGU_UI terminal-final-focus")
            return
        }
        area.typeKey(XCUIKeyboardKey.delete, modifierFlags: [])
        #endif
        guard live() else {
            XCTFail("TSUGU_UI terminal-end-focus")
            return
        }
    }
}
