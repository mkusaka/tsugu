import AppKit
import XCTest

final class TerminalTests: XCTestCase {
    @MainActor
    func testReader() {
        continueAfterFailure = false
        _ = addUIInterruptionMonitor(withDescription: "Stop on unexpected UI") { interruption in
            // Report only fixed categories. Do not interact with the prompt,
            // expose its contents or let XCTest dismiss it automatically.
            let role: String
            switch interruption.elementType {
            case .sheet: role = "sheet"
            case .alert: role = "alert"
            case .dialog: role = "dialog"
            default: role = "other"
            }
            let labels = interruption.staticTexts
            var kind = "unknown"
            for (needle, category) in [
                ("input source", "input-source"), ("keystrokes", "keyboard"),
                ("accessibility", "accessibility"), ("automation", "automation"),
                ("would like to access", "access"), ("password", "authentication"),
                ("terminate", "terminate"), ("close", "close"),
                ("control", "control"), ("allow", "permission"), ("update", "update")
            ] {
                let match = NSPredicate(
                    format: "label CONTAINS[c] %@ OR title CONTAINS[c] %@ OR value CONTAINS[c] %@",
                    needle, needle, needle
                )
                if labels.matching(match).firstMatch.exists {
                    kind = category
                    break
                }
            }
            XCTFail("TSUGU_UI terminal-interruption-\(role)-\(kind)")
            return true
        }
        let name = "SCRATCH_DOCUMENT_ID"
        let bundle = "com.apple.Terminal"
        let initial = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
        guard name.range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil,
              initial.count == 1, let terminal = initial.first else {
            XCTFail("TSUGU_UI terminal-unconfirmed-process")
            return
        }
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent(name)
        let app = XCUIApplication(bundleIdentifier: bundle)
        let window = app.windows.firstMatch
        let area = window.textViews.firstMatch
        let files = FileManager.default
        func rejection() -> String? {
            let processes = NSRunningApplication.runningApplications(withBundleIdentifier: bundle)
            // Recheck the same instance before and after the reader's ack.
            // A newly launched Terminal is never a valid replacement.
            guard processes.count == 1, processes.first == terminal, !terminal.isTerminated
            else { return "terminal-process-changed" }
            guard app.state == .runningForeground,
                  NSWorkspace.shared.frontmostApplication?.processIdentifier == terminal.processIdentifier
            else { return "terminal-not-frontmost" }
            guard app.alerts.count == 0, app.dialogs.count == 0, app.sheets.count == 0
            else { return "terminal-modal" }
            guard files.fileExists(atPath: root.appendingPathComponent("ready").path),
                  !files.fileExists(atPath: root.appendingPathComponent("stop").path),
                  !files.fileExists(atPath: root.appendingPathComponent("stopped").path)
            else { return "terminal-reader-stopped" }
            guard app.windows.count == 1 else { return "terminal-window-count" }
            guard window.title.contains(name) else { return "terminal-title" }
            guard window.textViews.count == 1, area.exists else { return "terminal-area-count" }
            // Terminal exposes a read-only transcript. The live foreground
            // reader acknowledges every key independently of AX editability.
            guard area.isHittable else { return "terminal-area-hidden" }
            guard let value = area.value as? String else { return "terminal-area-value" }
            guard value.contains("Reader-" + name) else { return "terminal-marker" }
            return nil
        }
        func live() -> Bool { rejection() == nil }
        let deadline = ProcessInfo.processInfo.systemUptime + 8
        while let reason = rejection() {
            guard reason != "terminal-process-changed", reason != "terminal-modal", reason != "terminal-reader-stopped",
                  ProcessInfo.processInfo.systemUptime < deadline else {
                XCTFail("TSUGU_UI \(reason)")
                return
            }
            RunLoop.main.run(until: Date().addingTimeInterval(0.1))
        }
        func phase(_ stage: String) {
            let marker = "\nTSUGU_READER_PHASE \(name) \(stage)\n"
            FileHandle.standardOutput.write(Data(marker.utf8))
        }
        var key = 0
        func authorizeKey() -> Bool {
            phase("before-request")
            if let reason = rejection() {
                XCTFail("TSUGU_UI \(reason)")
                return false
            }
            let challenge = root.appendingPathComponent("request-\(key)")
            let ack = root.appendingPathComponent("ack-\(key)")
            guard !files.fileExists(atPath: ack.path), !files.fileExists(atPath: challenge.path) else {
                XCTFail("TSUGU_UI terminal-replay")
                return false
            }
            // The runner is a read-only observer of the reader directory.
            // Ask its parent to create the next one-use challenge.
            let message = "\nTSUGU_READER_REQUEST \(name) \(key)\n"
            FileHandle.standardOutput.write(Data(message.utf8))
            let end = ProcessInfo.processInfo.systemUptime + 5
            while !files.fileExists(atPath: ack.path) {
                if ProcessInfo.processInfo.systemUptime >= end {
                    XCTFail("TSUGU_UI terminal-no-ack")
                    return false
                }
                RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            }
            phase("after-ack")
            key += 1
            if let reason = rejection() {
                XCTFail("TSUGU_UI \(reason)")
                return false
            }
            phase("sending")
            return true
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
        phase("final-focus")
        guard live() else {
            XCTFail("TSUGU_UI terminal-end-focus")
            return
        }
    }
}
