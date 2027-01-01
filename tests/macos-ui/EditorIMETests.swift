import AppKit
import CoreServices
import XCTest

// Send only reading keys, Space and Return to a unique scratch editor.
// The extension checks the resulting text independently after XCTest exits.
final class EditorIMETests: XCTestCase {
    @MainActor
    func testConversion() {
        continueAfterFailure = false
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { _ in
            XCTFail("TSUGU_UI editor-interruption")
            return true
        }
        let bundle = "SCRATCH_EDITOR_BUNDLE"
        let marker = "SCRATCH_DOCUMENT_ID"
        guard marker.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil,
              NSRunningApplication.runningApplications(withBundleIdentifier: bundle).count == 1 else {
            XCTFail("TSUGU_UI editor-unconfirmed-process")
            return
        }
        print("TSUGU_EDITOR_STAGE matched-process")
        // A signed application launched by executable from a temporary
        // directory may be running without a Launch Services registration.
        // Resolve the exact live bundle before constructing the XCTest proxy.
        guard let url = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
                .first?.bundleURL?.resolvingSymlinksInPath(),
              Bundle(url: url)?.bundleIdentifier == bundle else {
            XCTFail("TSUGU_UI editor-bundle")
            return
        }
        func registered() -> Bool {
            NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle)?
                .resolvingSymlinksInPath().path == url.path
        }
        if !registered() && bundle == "com.todesktop.230313mzl4w4u92" {
            guard url.lastPathComponent == "Cursor.app",
                  LSRegisterURL(url as CFURL, true) == 0 else {
                XCTFail("TSUGU_UI cursor-register")
                return
            }
            let deadline = ProcessInfo.processInfo.systemUptime + 5
            while !registered() && ProcessInfo.processInfo.systemUptime < deadline {
                Thread.sleep(forTimeInterval: 0.1)
            }
        }
        guard registered() else {
            XCTFail("TSUGU_UI editor-not-registered")
            return
        }
        let app = XCUIApplication(bundleIdentifier: bundle)
        print("TSUGU_EDITOR_STAGE attached")
        let windows = app.windows.matching(NSPredicate(format: "title CONTAINS %@", marker + ".txt"))
        let window = windows.firstMatch
        guard windows.count == 1, app.windows.count == 1, app.alerts.count == 0,
              app.sheets.count == 0, app.dialogs.count == 0 else {
            XCTFail("TSUGU_UI editor-unconfirmed-window")
            return
        }
        // Never address the window, a terminal, command palette or generic
        // active control. The editor's AX name must contain the unique file.
        let filename = marker + ".txt"
        let editors = window.textViews.matching(NSPredicate(
            format: "label CONTAINS %@ OR title CONTAINS %@", filename, filename))
        print("TSUGU_EDITOR_STAGE matched-window")
        let area = editors.firstMatch
        guard area.waitForExistence(timeout: 8), editors.count == 1 else {
            XCTFail("TSUGU_UI editor-missing-text-area")
            return
        }
        func rejection() -> String? {
            let live = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
            guard live.count == 1, let target = live.first,
                  target.bundleURL?.resolvingSymlinksInPath() == url
            else { return "editor-process-changed" }
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == target.processIdentifier
            else { return "editor-background" }
            guard app.state == .runningForeground else { return "editor-xctest-background" }
            guard app.windows.count == 1, windows.count == 1 else { return "editor-window-changed" }
            guard editors.count == 1, area.exists else { return "editor-area-changed" }
            guard app.sheets.count == 0, app.alerts.count == 0, app.dialogs.count == 0
            else { return "editor-modal" }
            guard area.isEnabled else { return "editor-disabled" }
            return nil
        }
        func ready() -> Bool { rejection() == nil }
        // Starting the XCTest runner can steal focus after the extension
        // has signalled readiness. Never launch an editor or select a
        // different document. Reactivate only the verified running process.
        if !ready() {
            let live = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
            guard live.count == 1, let target = live.first,
                  target.bundleURL?.resolvingSymlinksInPath() == url,
                  app.windows.count == 1, windows.count == 1, editors.count == 1,
                  app.sheets.count == 0, app.alerts.count == 0, app.dialogs.count == 0 else {
                XCTFail("TSUGU_UI editor-target-changed")
                return
            }
            if !target.isActive {
                _ = target.activate(options: [.activateAllWindows])
            }
            let end = ProcessInfo.processInfo.systemUptime + 5
            while !ready() && ProcessInfo.processInfo.systemUptime < end {
                Thread.sleep(forTimeInterval: 0.1)
            }
        }
        if let reason = rejection() {
            XCTFail("TSUGU_UI \(reason)")
            return
        }
        print("TSUGU_EDITOR_STAGE matched-target")
        #if TSUGU_HOST_PROBE
        area.typeKey("7", modifierFlags: [])
        #else
        for letter in "nihongo" {
            guard ready() else {
                XCTFail("TSUGU_UI editor-reading-focus")
                return
            }
            area.typeKey(String(letter), modifierFlags: [])
        }
        guard ready() else {
            XCTFail("TSUGU_UI editor-space-focus")
            return
        }
        area.typeKey(XCUIKeyboardKey.space, modifierFlags: [])
        Thread.sleep(forTimeInterval: 0.25)
        guard ready() else {
            XCTFail("TSUGU_UI editor-return-focus")
            return
        }
        area.typeKey(XCUIKeyboardKey.return, modifierFlags: [])
        #endif
        print("TSUGU_EDITOR_STAGE typed")
        guard ready() else {
            XCTFail("TSUGU_UI editor-final-focus")
            return
        }
    }
}
