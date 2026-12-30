import AppKit
import Foundation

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

func key(_ code: UInt16, _ value: String, _ flags: NSEvent.ModifierFlags = []) {
    guard window.isKeyWindow, window.firstResponder === editor else { fail("focus") }
    guard context.selectedKeyboardInputSource == source else { fail("changed-source") }
    guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, characters: value, charactersIgnoringModifiers: value.lowercased(),
            isARepeat: false, keyCode: code) else { fail("event") }
    editor.keyDown(with: event)
    settle(0.15)
}

func check(_ stage: String, _ expected: String, marked: Bool) {
    settle(0.2)
    guard editor.hasMarkedText() == marked else { fail(stage + "-mark") }
    guard editor.string == expected else { fail(stage + "-content") }
    print("INPUT_HOST passed \(stage)")
}

if CommandLine.arguments.dropFirst().elementsEqual(["--prime"]) {
    // Elicit the normal first-use sheet in a separate disposable process.
    for (code, letter) in zip([45, 34, 4, 31, 45, 5, 31] as [UInt16], "nihongo") {
        if !window.isKeyWindow || window.firstResponder !== editor { break }
        key(code, String(letter))
    }
    settle(1)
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
key(36, "\r")
check("standard", "日本語", marked: false)
key(1, "\u{13}", [.control, .shift])
key(40, "K", .shift)
key(0, "a")
key(40, "K", .shift)
key(32, "u")
key(36, "\r")
check("skk", "日本語書く", marked: false)
