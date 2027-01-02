import AppKit
import Foundation
import Darwin

// Only the test window receives these events. Do not post system events or
// call into the input controller. macOS resolves the active server through TIS.
func fail(_ stage: String) -> Never {
    print("INPUT_HOST failed \(stage)")
    exit(1)
}

guard ProcessInfo.processInfo.environment["RUNNER_ENVIRONMENT"] == "github-hosted" else {
    fail("environment")
}
let app = NSApplication.shared
app.setActivationPolicy(.regular)
app.finishLaunching()
let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 640, height: 240),
                      styleMask: [.titled, .closable], backing: .buffered, defer: false)
let editor = NSTextView(frame: window.contentView!.bounds)
editor.isRichText = false
editor.isAutomaticSpellingCorrectionEnabled = false
window.contentView = editor
window.title = "Tsugu hosted input context"
window.center()
window.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)
window.makeFirstResponder(editor)

func settle(_ seconds: Double) {
    let end = Date().addingTimeInterval(seconds)
    while Date() < end {
        if let e = app.nextEvent(matching: .any, until: end, inMode: .default, dequeue: true) {
            app.sendEvent(e)
        }
    }
}

settle(1)
guard let context = editor.inputContext else { fail("context") }
context.activate()
settle(0.4)
let source = "org.tsugu.inputmethod.Tsugu"
guard context.selectedKeyboardInputSource == source else { fail("source") }

let contextOnly = CommandLine.arguments.dropFirst().elementsEqual(["--context-only"])

@discardableResult
func key(_ code: UInt16, _ value: String, _ flags: NSEvent.ModifierFlags = [],
         pause: Double = 0.15) -> UInt64 {
    guard app.isActive, app.keyWindow === window, window.isKeyWindow,
          window.firstResponder === editor, editor.window === window,
          window.attachedSheet == nil, app.modalWindow == nil else { fail("focus") }
    guard context.selectedKeyboardInputSource == source else { fail("changed-source") }
    guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, characters: value, charactersIgnoringModifiers: value.lowercased(),
            isARepeat: false, keyCode: code) else { fail("event") }
    let start = DispatchTime.now().uptimeNanoseconds
    // Exercise normal window dispatch with the actual key window and
    // first responder. Keep the event inside this process and never post
    // it to the system event stream.
    if contextOnly {
        // Diagnostic only. Do not fall back to window dispatch or insert
        // anything ourselves if the selected context declines the event.
        guard context.handleEvent(event) else { fail("context-declined") }
    } else {
        window.sendEvent(event)
    }
    let duration = DispatchTime.now().uptimeNanoseconds - start
    settle(pause)
    return duration
}

func check(_ stage: String, _ expected: String, marked: Bool) {
    settle(0.2)
    guard editor.hasMarkedText() == marked else { fail(stage + "-mark") }
    guard editor.string == expected else { fail(stage + "-content") }
    print("INPUT_HOST passed \(stage)")
}

if CommandLine.arguments.dropFirst().first == "--prime" {
    guard CommandLine.arguments.count == 3,
          CommandLine.arguments[2].range(of: "^TsuguTrial[0-9a-f]{12}$", options: .regularExpression) != nil
    else { fail("prime-marker") }
    window.title = CommandLine.arguments[2]
    // Prove actual IMK delivery if this disposable login has already
    // activated the source. Never infer activation from a missing sheet.
    func focused() -> Bool {
        app.isActive && window.isKeyWindow && window.firstResponder === editor &&
            context.selectedKeyboardInputSource == source &&
            NSWorkspace.shared.frontmostApplication?.processIdentifier == ProcessInfo.processInfo.processIdentifier
    }
    func probeDelivery() -> String {
        // A newly opened client can be behind Settings while the previous
        // sheet is closing. Wait for focus without activating another app.
        let deadline = ProcessInfo.processInfo.systemUptime + 2
        while !focused() && ProcessInfo.processInfo.systemUptime < deadline { settle(0.05) }
        guard focused() else { return "background" }
        guard editor.string.isEmpty, !editor.hasMarkedText() else { return "dirty" }
        for (code, letter) in zip([45, 34, 4, 31, 45, 5, 31] as [UInt16], "nihongo") {
            guard focused() else { return "interrupted" }
            key(code, String(letter))
            if !editor.hasMarkedText() && !editor.string.isEmpty { return "literal" }
        }
        settle(0.4)
        guard focused() else { return "interrupted" }
        guard editor.hasMarkedText() else { return "unmarked" }
        guard editor.string == "にほんご" else { return "reading" }
        key(49, " ")
        guard focused(), editor.hasMarkedText(), editor.string == "日本語" else { return "candidate" }
        key(36, "\r")
        settle(0.5)
        return focused() && !editor.hasMarkedText() && editor.string == "日本語" ? "delivered" : "commit"
    }
    let result = probeDelivery()
    FileHandle.standardOutput.write(Data("TSUGU_PRIME \(result)\n".utf8))
    // Keep this input context alive through XCTest. The parent terminates
    // its own child in all paths. Bound the lifetime even if the parent dies.
    let deadline = ProcessInfo.processInfo.systemUptime + 320
    // Compare the original context with a fresh process after confirmed
    // activation. Accept one fixed byte from the parent, never typed input.
    var channel = pollfd(fd: STDIN_FILENO, events: Int16(POLLIN), revents: 0)
    var checked = false
    while ProcessInfo.processInfo.systemUptime < deadline {
        settle(0.1)
        if !checked && poll(&channel, 1, 0) > 0 {
            checked = true
            guard FileHandle.standardInput.readData(ofLength: 1) == Data([1]) else {
                fail("prime-command")
            }
            window.makeKeyAndOrderFront(nil)
            app.activate(ignoringOtherApps: true)
            window.makeFirstResponder(editor)
            settle(0.5)
            // Clear only the known literal left by the first synthetic key.
            if result == "literal" && editor.string == "n" && !editor.hasMarkedText() {
                editor.string = ""
            }
            let stage = editor.inputContext === context ? probeDelivery() : "replaced"
            FileHandle.standardOutput.write(Data("TSUGU_RECHECK \(stage)\n".utf8))
        }
    }
    fail("prime-expired")
}
if CommandLine.arguments.dropFirst().elementsEqual(["--measure"]) {
    measureInput()
    exit(0)
}
key(45, "n")
key(34, "i")
check("first-kana", "に", marked: true)
key(4, "h")
key(31, "o")
key(45, "n")
key(5, "g")
key(31, "o")
check("reading", "にほんご", marked: true)
key(49, " ")
check("candidate", "日本語", marked: true)
if !contextOnly {
    key(117, "\u{f728}", .function)
    check("delete-restores-reading", "にほんご", marked: true)
    guard editor.markedRange() == NSRange(location: 0, length: 4),
          editor.selectedRange() == NSRange(location: 4, length: 0)
    else { fail("delete-reading-range") }
    key(49, " ")
    check("candidate-after-delete", "日本語", marked: true)
}
key(36, "\r")
check("standard", "日本語", marked: false)
if contextOnly {
    print("INPUT_HOST context-only reading and commit verified")
    exit(0)
}
key(1, "\u{13}", [.control, .shift])
key(40, "K", .shift)
key(0, "a")
key(40, "K", .shift)
key(32, "u")
key(36, "\r")
check("skk", "日本語書く", marked: false)

// Launch a fresh standard session only after the normal correctness trial.
// Include AppKit, IMK transport and document edits, exclude event creation,
// focus checks, artificial inter-key delays and display frame latency.
func report(_ kind: String, _ samples: [UInt64]) {
    let ordered = samples.sorted()
    func micros(_ percentile: Int) -> UInt64 {
        ordered[(ordered.count * percentile + 99) / 100 - 1] / 1000
    }
    print("INPUT_HOST warm \(kind) n=\(samples.count) p50_us=\(micros(50)) p95_us=\(micros(95)) p99_us=\(micros(99))")
}

func measureInput() {
    var letters = [UInt64]()
    var conversion = [UInt64]()
    var commit = [UInt64]()
    var expected = ""
    for round in 0..<130 {
        for (code, letter) in zip([45, 34, 4, 31, 45, 5, 31] as [UInt16], "nihongo") {
            let sample = key(code, String(letter), pause: 0.01)
            if round >= 10 { letters.append(sample) }
        }
        guard editor.hasMarkedText(), editor.string == expected + "にほんご" else {
            fail("timing-reading")
        }
        let space = key(49, " ", pause: 0.01)
        expected += "日本語"
        guard editor.hasMarkedText(), editor.string == expected else { fail("timing-candidate") }
        let enter = key(36, "\r", pause: 0.01)
        guard !editor.hasMarkedText(), editor.string == expected,
              editor.selectedRange() == NSRange(location: expected.utf16.count, length: 0)
        else { fail("timing-commit") }
        if round >= 10 {
            conversion.append(space)
            commit.append(enter)
        }
    }
    report("letter", letters)
    report("conversion", conversion)
    report("commit", commit)
}
