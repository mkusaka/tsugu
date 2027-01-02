// The hosted driver appends this trial to InputHost's local event harness.
// No system events, UI automation, accessibility grants or pasteboard.
final class TabView: NSTextView {
    private(set) var ordinaryTabs = 0
    private(set) var ordinaryReturns = 0

    override func insertNewline(_ sender: Any?) {
        ordinaryReturns += 1
    }

    // A stale suggestion must yield the Tab command back to the application.
    override func insertTab(_ sender: Any?) {
        ordinaryTabs += 1
    }
}

// Each panel.show writes a new empty file. Consume each marker once so
// an earlier preview cannot satisfy the subsequent stale rejection trial.
let previewMarker = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent(".tsugu-hosted-stages/tab-preview")

func requirePreview(_ stage: String) {
    let until = ProcessInfo.processInfo.systemUptime + 2
    while !FileManager.default.fileExists(atPath: previewMarker.path) {
        guard ProcessInfo.processInfo.systemUptime < until else { fail(stage + "-missing") }
        settle(0.02)
    }
    do {
        try FileManager.default.removeItem(at: previewMarker)
    } catch {
        fail(stage + "-consume")
    }
    print("INPUT_HOST passed \(stage)")
}

func resetDocument(_ punctuation: String) {
    guard !FileManager.default.fileExists(atPath: previewMarker.path) else { fail("old-preview") }
    guard !editor.hasMarkedText() else { fail("reset-mark") }
    editor.string = punctuation
    editor.setSelectedRange(NSRange(location: 0, length: 0))
    settle(0.15)
}

func verifyCaret(_ expected: Int) {
    guard editor.selectedRange() == NSRange(location: expected, length: 0) else {
        fail("tab-caret")
    }
}

guard Bundle.main.bundleIdentifier == "org.tsugu.tests.InputTab" else { fail("tab-id") }
editor.isAutomaticTextReplacementEnabled = false
editor.isAutomaticTextCompletionEnabled = false
func japanesePrefix() {
    resetDocument("。")
    key(45, "n")
    key(34, "i")
    key(4, "h")
    key(31, "o")
    key(45, "n")
    key(5, "g")
    key(31, "o")
    key(49, " ")
    check("tab-conversion", "日本語。", marked: true)
    key(36, "\r")
    check("tab-committed", "日本語。", marked: false)
    verifyCaret(3)
}
japanesePrefix()
requirePreview("preview-japanese")
key(48, "\t")
check("tab-japanese", "日本語で書く。", marked: false)
verifyCaret(6)

// Accept exactly one grapheme. Require a fresh preview of the rest,
// then consume it without disturbing the original punctuation.
japanesePrefix()
requirePreview("preview-before-partial")
key(48, "\t", .shift)
check("tab-partial", "日本語で。", marked: false)
verifyCaret(4)
requirePreview("preview-remainder")
key(48, "\t")
check("tab-remainder", "日本語で書く。", marked: false)
verifyCaret(6)

// F10 selects Tsugu's direct ASCII mode.
key(109, "\u{f70d}")
func englishPrefix() {
    resetDocument(".")
    key(4, "h")
    key(34, "i")
    check("tab-prefix", "hi.", marked: false)
    verifyCaret(2)
}
englishPrefix()
requirePreview("preview-english")
key(48, "\t")
check("tab-english", "hi there.", marked: false)
verifyCaret(8)
guard editor.ordinaryTabs == 0 else { fail("tab-not-consumed") }

// The same English request has now completed a second time. Mutate only the left
// text through AppKit, with no input event and no change of UTF-16 offset.
englishPrefix()
requirePreview("preview-before-edit")
editor.textStorage?.replaceCharacters(in: NSRange(location: 0, length: 2), with: "go")
editor.setSelectedRange(NSRange(location: 2, length: 0))
verifyCaret(2)
key(48, "\t")
check("tab-stale", "go.", marked: false)
guard editor.ordinaryTabs == 1 else { fail("tab-not-returned") }
verifyCaret(2)
print("INPUT_HOST passed tab-fallback")

// Only Tab may accept a preview. Return belongs to the host, while
// Escape dismisses the preview and lets the following Tab pass through.
englishPrefix()
requirePreview("preview-before-return")
key(36, "\r")
check("tab-return", "hi.", marked: false)
verifyCaret(2)
guard editor.ordinaryReturns == 1 else { fail("return-not-returned") }
englishPrefix()
requirePreview("preview-before-escape")
key(53, "\u{1b}")
check("tab-escape", "hi.", marked: false)
verifyCaret(2)
key(48, "\t")
check("tab-after-escape", "hi.", marked: false)
verifyCaret(2)
guard editor.ordinaryTabs == 2, editor.ordinaryReturns == 1 else { fail("escape-not-cancelled") }
print("INPUT_HOST passed tab-dismissal")

// Let the native timer dismiss the proposal without first sending any
// event. A late Tab alone cannot prove the idle callback actually ran.
let expiredMarker = previewMarker.deletingLastPathComponent().appendingPathComponent("tab-expired")
guard !FileManager.default.fileExists(atPath: expiredMarker.path) else { fail("old-expiry") }
englishPrefix()
requirePreview("preview-before-expiry")
let expiryDeadline = ProcessInfo.processInfo.systemUptime + 7
while !FileManager.default.fileExists(atPath: expiredMarker.path) {
    guard ProcessInfo.processInfo.systemUptime < expiryDeadline else { fail("tab-expiry-missing") }
    settle(0.05)
}
check("tab-expiry", "hi.", marked: false)
verifyCaret(2)
key(48, "\t")
check("tab-after-expiry", "hi.", marked: false)
verifyCaret(2)
guard editor.ordinaryTabs == 3 else { fail("expiry-not-returned") }
print("INPUT_HOST passed tab-expiry-fallback")

// Change only the text after the caret. The prefix, total UTF-16 length,
// and insertion point still match the preview, but the context does not.
englishPrefix()
requirePreview("preview-before-suffix-edit")
editor.textStorage?.replaceCharacters(in: NSRange(location: 2, length: 1), with: "!")
editor.setSelectedRange(NSRange(location: 2, length: 0))
verifyCaret(2)
key(48, "\t")
check("tab-stale-suffix", "hi!", marked: false)
verifyCaret(2)
guard editor.ordinaryTabs == 4 else { fail("suffix-not-returned") }
print("INPUT_HOST passed tab-suffix-fallback")

// A leading space is itself one grapheme. The rest must come from a
// fresh request whose prefix contains that space, before the same dot.
englishPrefix()
requirePreview("preview-english-partial")
key(48, "\t", .shift)
check("tab-english-partial", "hi .", marked: false)
verifyCaret(3)
requirePreview("preview-english-remainder")
key(48, "\t")
check("tab-english-remainder", "hi there.", marked: false)
verifyCaret(8)

// F6 restores hiragana after F10. Exercise the real SKK okuri path.
// The first grapheme includes U+FE0F and advances two UTF-16 units.
resetDocument("。")
key(97, "\u{f709}")
key(1, "\u{13}", [.control, .shift])
key(40, "K", .shift)
key(0, "a")
key(40, "K", .shift)
key(32, "u")
check("tab-skk-conversion", "▼書く。", marked: true)
guard editor.markedRange() == NSRange(location: 0, length: 3) else { fail("tab-skk-range") }
key(36, "\r")
check("tab-skk-committed", "書く。", marked: false)
verifyCaret(2)
requirePreview("preview-skk-partial")
key(48, "\t", .shift)
check("tab-skk-partial", "書く✍️。", marked: false)
verifyCaret(4)
requirePreview("preview-skk-remainder")
key(48, "\t")
check("tab-skk-remainder", "書く✍️練習。", marked: false)
verifyCaret(6)
guard editor.ordinaryTabs == 4, editor.ordinaryReturns == 1 else { fail("tab-not-consumed") }
