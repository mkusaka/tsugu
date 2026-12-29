//! Main-thread AppKit probe. No event is posted to the OS, and no input
//! source, keyboard permission, document, pasteboard or user profile is used.
use super::*;
use objc2::runtime::NSObject;
use objc2_app_kit::{NSEventModifierFlags, NSTextInputClient, NSTextView};
use objc2_foundation::{NSPoint, NSRect, NSSize};

// IMK calls the "selectionRange" selector. An AppKit text view implements
// "selectedRange" instead. Bridge only the selectors used in this test.
// Actual selection, storage, marked ranges and replacement belong to AppKit.
define_class!(
    // SAFETY: An NSObject local to the main thread. Its retained text view
    // outlives each synchronous delivery and never crosses threads.
    #[unsafe(super(NSObject))]
    #[name = "TsuguHostTextClient"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Retained<NSTextView>]
    struct HostClient;

    impl HostClient {
        #[unsafe(method(setMarkedText:selectionRange:replacementRange:))]
        fn mark_text(&self, text: &NSString, caret: NSRange, replacement: NSRange) {
            // SAFETY: NSString is accepted by NSTextInputClient. The relative
            // caret and document replacement range are both in UTF-16 units.
            unsafe {
                self.ivars().setMarkedText_selectedRange_replacementRange(text, caret, replacement);
            }
        }

        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, text: &NSString, replacement: NSRange) {
            // SAFETY: The test provides only NSString and a valid document
            // range or the input client's NSNotFound insertion sentinel.
            unsafe { self.ivars().insertText_replacementRange(text, replacement); }
        }

        #[unsafe(method(length))]
        fn length(&self) -> isize {
            self.ivars().string().length() as isize
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            self.ivars().markedRange()
        }

        #[unsafe(method_id(attributedSubstringFromRange:))]
        fn substring(&self, range: NSRange) -> Option<Retained<NSAttributedString>> {
            // SAFETY: This selector allows a null actualRange out parameter.
            unsafe {
                self.ivars().attributedSubstringForProposedRange_actualRange(range, std::ptr::null_mut())
            }
        }
    }
);

pub(super) fn run() {
    objc2::rc::autoreleasepool(|_| {
        let mtm = MainThreadMarker::new().expect("AppKit requires the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let view = NSTextView::initWithFrame(
            NSTextView::alloc(mtm),
            NSRect::new(NSPoint::default(), NSSize::new(640.0, 240.0)),
        );
        view.setEditable(true);
        view.setContinuousSpellCheckingEnabled(false);
        view.setString(&NSString::from_str("駅😀。"));
        view.setSelectedRange(NSRange::new(3, 0));
        let object = HostClient::alloc(mtm).set_ivars(view.clone());
        // SAFETY: NSObject's init is the designated initializer for this bridge.
        let client: Retained<HostClient> = unsafe { msg_send![super(object), init] };
        let mut session = Session::default();
        let marked = Cell::new(false);
        let mut key = |code, flags, text: &str| {
            let chars = NSString::from_str(text);
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown, NSPoint::default(), NSEventModifierFlags::from_bits_retain(flags),
                0.0, 0, None, &chars, &chars, false, code,
            ).expect("AppKit key event");
            let Some(key) = decode_key(&event, event.keyCode(), event.modifierFlags().bits())
            else {
                return false;
            };
            let output = session.handle(key);
            if output.handled {
                deliver(&client, &marked, &output);
            }
            output.handled
        };
        assert!(!key(0, tsugu_ime::COMMAND, "a"));
        assert_eq!(view.string().to_string(), "駅😀。");
        assert!(key(0, 0, "😀"));
        assert_eq!(view.markedRange(), NSRange::new(3, 2));
        assert_eq!(view.selectedRange(), NSRange::new(5, 0));
        assert!(key(53, 0, "\u{1b}"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.string().to_string(), "駅😀。");
        for (code, text) in [
            (45, "n"),
            (34, "i"),
            (4, "h"),
            (31, "o"),
            (45, "n"),
            (5, "g"),
            (31, "o"),
            (49, " "),
        ] {
            assert!(key(code, 0, text));
        }
        assert_eq!(view.string().to_string(), "駅😀日本語。");
        assert_eq!(view.markedRange(), NSRange::new(3, 3));
        assert_eq!(
            ranking_window(&client, None),
            Some(("駅😀".into(), NSRange::new(3, 3)))
        );
        assert!(key(36, 0, "\r"));
        assert!(!key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.selectedRange(), NSRange::new(6, 0));
        assert_eq!(
            read_window(&client, 6),
            Some(("駅😀日本語".into(), "。".into()))
        );
        replace(&client, "言葉", NSRange::new(3, 3));
        assert_eq!(view.string().to_string(), "駅😀言葉。");
        println!("AppKit NSTextView passed key decoding, cancellation, conversion, commit and UTF-16 replacement");
    });
}
