//! Main-thread AppKit probe. No event is posted to the OS, and no input
//! source, keyboard permission, document, pasteboard or user profile is used.
use super::*;
use objc2::runtime::NSObject;
use objc2_app_kit::{NSEventModifierFlags, NSTextInputClient, NSTextView};
use objc2_foundation::{NSPoint, NSRect, NSSize};

// IMK's default insertion marker sets both fields to NSNotFound. The
// NSTextInputClient bridge uses NSNotFound as the location and supplies
// no explicit replacement length. Preserve every actual document range.
fn appkit_range(range: NSRange) -> NSRange {
    if range == INSERT {
        NSRange::new(INSERT.location, 0)
    } else {
        range
    }
}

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
                self.ivars().setMarkedText_selectedRange_replacementRange(text, caret, appkit_range(replacement));
            }
        }

        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, text: &NSString, replacement: NSRange) {
            // SAFETY: The test provides only NSString and a valid document
            // range or the input client's NSNotFound insertion sentinel.
            unsafe { self.ivars().insertText_replacementRange(text, appkit_range(replacement)); }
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

fn key_event(code: u16, flags: usize, text: &str) -> Retained<NSEvent> {
    let chars = NSString::from_str(text);
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::default(), NSEventModifierFlags::from_bits_retain(flags),
        0.0, 0, None, &chars, &chars, false, code,
    ).expect("AppKit key event")
}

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
        view.setAutomaticQuoteSubstitutionEnabled(false);
        view.setAutomaticTextReplacementEnabled(false);
        view.setAutomaticSpellingCorrectionEnabled(false);
        view.setString(&NSString::from_str("駅😀。"));
        view.setSelectedRange(NSRange::new(3, 0));
        let object = HostClient::alloc(mtm).set_ivars(view.clone());
        // SAFETY: NSObject's init is the designated initializer for this bridge.
        let client: Retained<HostClient> = unsafe { msg_send![super(object), init] };
        if std::env::args().nth(2).as_deref() == Some("--tab-daemon") {
            return tab_probe(&client);
        }
        let mut session = Session::default();
        let marked = Cell::new(false);
        let mut key = |code, flags, text: &str| {
            let event = key_event(code, flags, text);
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
        // Replace a selected non-BMP character without moving either neighbor.
        view.setString(&NSString::from_str("前😀後"));
        view.setSelectedRange(NSRange::new(1, 2));
        assert!(key(40, 0, "k"));
        assert!(key(0, 0, "a"));
        assert_eq!(view.markedRange(), NSRange::new(1, 1));
        assert_eq!(view.string().to_string(), "前か後");
        assert!(key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.selectedRange(), NSRange::new(2, 0));

        // Switching to direct ASCII flushes the pending katakana exactly once.
        view.setString(&NSString::from_str(""));
        view.setSelectedRange(NSRange::new(0, 0));
        assert!(key(98, 0, "\u{f70a}")); // F7
        for (code, text) in [
            (17, "t"),
            (14, "e"),
            (1, "s"),
            (32, "u"),
            (17, "t"),
            (31, "o"),
        ] {
            assert!(key(code, 0, text));
        }
        assert_eq!(view.string().to_string(), "テスト");
        assert_eq!(view.markedRange(), NSRange::new(0, 3));
        assert!(key(109, 0, "\u{f70d}")); // F10
        assert!(!view.hasMarkedText());
        for (code, flags, text) in [
            (15, SHIFT, "R"),
            (32, 0, "u"),
            (1, 0, "s"),
            (17, 0, "t"),
            (42, 0, "\\"),
            (39, SHIFT, "\""),
        ] {
            assert!(key(code, flags, text));
            assert!(!view.hasMarkedText());
        }
        let literal = "テストRust\\\"";
        assert_eq!(view.string().to_string(), literal);
        assert!(!key(53, 0, "\u{1b}"));

        // SKK's reading and candidate markers belong to preedit only.
        assert!(key(97, 0, "\u{f709}")); // F6
        assert!(key(1, tsugu_ime::CONTROL | SHIFT, "S"));
        for (code, flags, text) in [(40, SHIFT, "K"), (16, 0, "y"), (31, 0, "o"), (32, 0, "u")] {
            assert!(key(code, flags, text));
        }
        assert_eq!(view.string().to_string(), format!("{literal}▽きょう"));
        assert!(key(49, 0, " "));
        assert_eq!(view.string().to_string(), format!("{literal}▼今日"));
        assert!(key(53, 0, "\u{1b}"));
        assert_eq!(view.string().to_string(), format!("{literal}▽きょう"));
        assert!(key(53, 0, "\u{1b}"));
        assert_eq!(view.string().to_string(), literal);
        assert!(!view.hasMarkedText());

        // Uppercase okuri starts lookup as soon as the ending is complete.
        for (code, flags, text) in [
            (40, SHIFT, "K"),
            (0, 0, "a"),
            (40, SHIFT, "K"),
            (32, 0, "u"),
        ] {
            assert!(key(code, flags, text));
        }
        assert_eq!(view.string().to_string(), format!("{literal}▼書く"));
        assert!(key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.string().to_string(), format!("{literal}書く"));
        assert_eq!(
            view.selectedRange(),
            NSRange::new(literal.encode_utf16().count() + 2, 0)
        );
        println!("AppKit NSTextView passed UTF-16 selection, cancellation, kana conversion, katakana, ASCII and SKK");
    });
}

// This probe supplies a synthetic, explicitly allowed host, without registering
// an IMK server or inspecting the actual foreground app. Use the real worker,
// deadline, client reads, validation and insertion from the native path.
const TAB_SCOPE: &str = "org.tsugu.tab-probe";

fn tab_context(client: &HostClient) -> Option<Context> {
    let selection = client.ivars().selectedRange();
    if !tsugu_ime::can_read_context(
        false,
        &settings().allow,
        TAB_SCOPE,
        selection.location,
        selection.length,
    ) {
        return None;
    }
    let (prefix, suffix) = read_window(client, selection.location)?;
    Some(Context {
        scope: TAB_SCOPE.into(),
        caret: selection.location,
        prefix,
        suffix,
    })
}

fn tab_result(client: &HostClient) -> (Context, String) {
    let job = settings()
        .worker
        .submit_for(tab_context(client).unwrap(), settings().timeout)
        .expect("completion queue");
    loop {
        match job.poll() {
            Poll::Wait => std::thread::sleep(std::time::Duration::from_millis(1)),
            Poll::Ready(ctx, text) => return (ctx, text),
            Poll::Cancelled => panic!("no text completion from disposable daemon"),
        }
    }
}

fn tab_probe(client: &HostClient) {
    assert!(std::env::var_os("TSUGU_HOME").is_some());
    assert_eq!(settings().allow, [TAB_SCOPE]);
    let view = client.ivars();
    for (prefix, first, rest, suffix) in [
        ("Thanks for ", "t", "he update", "."),
        ("担当は", "👩‍💻", "です", "。"),
    ] {
        let mut committed = prefix.to_string();
        view.setString(&NSString::from_str(&format!("{prefix}{suffix}")));
        view.setSelectedRange(NSRange::new(prefix.encode_utf16().count(), 0));
        for (flags, expected) in [(SHIFT, first), (0, rest)] {
            let (ctx, text) = tab_result(client);
            assert_eq!(ctx.prefix, committed);
            assert_eq!(ctx.suffix, suffix);
            assert_eq!(
                text,
                if flags == SHIFT {
                    format!("{first}{rest}")
                } else {
                    rest.to_owned()
                }
            );
            let displayed = std::time::Instant::now();
            let event = key_event(48, flags, "\t");
            assert_eq!(event.keyCode(), 48);
            let partial = event.modifierFlags().bits() & SHIFT != 0;
            // A selection appearing before acceptance invalidates the reply.
            view.setSelectedRange(NSRange::new(ctx.caret, 1));
            assert!(!ctx.preview_valid(tab_context(client).as_ref(), displayed.elapsed()));
            view.setSelectedRange(NSRange::new(ctx.caret, 0));
            assert!(ctx.preview_valid(tab_context(client).as_ref(), displayed.elapsed()));
            let accepted = tsugu_ime::accepted_text(&text, partial);
            assert_eq!(accepted, expected);
            insert(client, accepted);
            committed.push_str(expected);
            assert_eq!(view.string().to_string(), format!("{committed}{suffix}"));
            assert_eq!(
                view.selectedRange(),
                NSRange::new(committed.encode_utf16().count(), 0)
            );
            assert!(!view.hasMarkedText());
            assert!(!ctx.preview_valid(tab_context(client).as_ref(), displayed.elapsed()));
        }
    }
    println!("AppKit bilingual Tab probe passed");
}
