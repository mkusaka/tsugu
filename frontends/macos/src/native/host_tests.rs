//! Main-thread AppKit probe. No event is posted to the OS, and no input
//! source, keyboard permission, document, pasteboard or user profile is used.
mod bridge;
mod faults;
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

type Callback = Cell<Option<Box<dyn FnOnce(&HostData)>>>;

struct HostData {
    view: Retained<NSTextView>,
    scope: Cell<&'static str>,
    on_read: Callback,
    on_insert: Callback,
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
    #[ivars = HostData]
    struct HostClient;

    impl HostClient {
        #[unsafe(method_id(bundleIdentifier))]
        fn bundle_id(&self) -> Retained<NSString> {
            NSString::from_str(self.ivars().scope.get())
        }

        #[unsafe(method(setMarkedText:selectionRange:replacementRange:))]
        fn mark_text(&self, text: &NSString, caret: NSRange, replacement: NSRange) {
            // SAFETY: NSString is accepted by NSTextInputClient. The relative
            // caret and document replacement range are both in UTF-16 units.
            unsafe {
                self.ivars().view.setMarkedText_selectedRange_replacementRange(text, caret, appkit_range(replacement));
            }
        }

        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, text: &NSString, replacement: NSRange) {
            // SAFETY: The test provides only NSString and a valid document
            // range or the input client's NSNotFound insertion sentinel.
            unsafe { self.ivars().view.insertText_replacementRange(text, appkit_range(replacement)); }
            if let Some(callback) = self.ivars().on_insert.take() {
                callback(self.ivars());
            }
        }

        #[unsafe(method(length))]
        fn length(&self) -> isize {
            self.ivars().view.string().length() as isize
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            self.ivars().view.selectedRange()
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            self.ivars().view.markedRange()
        }

        #[unsafe(method_id(attributedSubstringFromRange:))]
        fn substring(&self, range: NSRange) -> Option<Retained<NSAttributedString>> {
            // SAFETY: This selector allows a null actualRange out parameter.
            let result = unsafe {
                self.ivars().view.attributedSubstringForProposedRange_actualRange(range, std::ptr::null_mut())
            };
            if let Some(callback) = self.ivars().on_read.take() {
                callback(self.ivars());
            }
            result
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
        let object = HostClient::alloc(mtm).set_ivars(HostData {
            view: view.clone(),
            scope: Cell::new("test.tsugu.host"),
            on_read: Cell::default(),
            on_insert: Cell::default(),
        });
        // SAFETY: NSObject's init is the designated initializer for this bridge.
        let client: Retained<HostClient> = unsafe { msg_send![super(object), init] };
        match std::env::args().nth(2).as_deref() {
            Some("--tab-daemon") => return tab_probe(&client),
            Some("--tab-cancel") => return cancellation_probe(&client),
            Some("--offer") => return offer_probe(&client),
            _ => {}
        }
        let mut session = Session::default();
        let marked = Cell::new(false);
        let mut key = |code, flags, text: &str| {
            let event = key_event(code, flags, text);
            let translated = decode_key(&event, event.keyCode(), event.modifierFlags().bits());
            let units = NSString::from_str(text);
            assert_eq!(translated, decode_units(code, flags, || Some(&*units)));
            let Some(key) = translated else {
                return false;
            };
            let output = session.handle(key);
            if output.handled {
                deliver(&client, &marked, &output);
            }
            output.handled || tsugu_ime::keep_marked_navigation(key, flags, marked.get(), &output)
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
        // A forward delete during candidate selection must recover the
        // entire reading without touching the following punctuation.
        assert!(key(117, 1 << 23, "\u{f728}"));
        assert_eq!(view.string().to_string(), "駅😀にほんご。");
        assert_eq!(view.markedRange(), NSRange::new(3, 4));
        assert_eq!(view.selectedRange(), NSRange::new(7, 0));
        assert!(key(49, 0, " "));
        assert_eq!(view.string().to_string(), "駅😀日本語。");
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
        for (document, caret) in [("か\u{3099}。", 1), ("👩‍💻", 2), ("a\u{fffd}b", 1)] {
            view.setString(&NSString::from_str(document));
            assert!(read_window(&client, caret).is_none());
        }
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

        // A new roman unit before an existing one must not steal its
        // consonant. Check both ranges in a real UTF-16 client.
        view.setString(&NSString::from_str("😀。"));
        view.setSelectedRange(NSRange::new(2, 0));
        assert!(key(16, 0, "y"));
        assert!(key(31, 0, "o"));
        assert!(key(123, 0, "\u{f702}"));
        assert!(key(40, 0, "k"));
        assert_eq!(view.string().to_string(), "😀kよ。");
        assert_eq!(view.selectedRange(), NSRange::new(3, 0));
        assert!(key(0, 0, "a"));
        assert_eq!(view.string().to_string(), "😀かよ。");
        assert_eq!(view.markedRange(), NSRange::new(2, 2));
        assert_eq!(view.selectedRange(), NSRange::new(3, 0));
        assert!(key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.string().to_string(), "😀かよ。");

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

        // An uppercase key in the middle edits the reading. Only the
        // end of the reading can start an okuri lookup.
        for (code, flags, text) in [
            (16, SHIFT, "Y"),
            (31, 0, "o"),
            (32, 0, "u"),
            (123, 0, "\u{f702}"),
            (123, 0, "\u{f702}"),
            (40, SHIFT, "K"),
            (0, 0, "a"),
            (124, 0, "\u{f703}"),
        ] {
            assert!(key(code, flags, text));
        }
        let start = literal.encode_utf16().count();
        assert_eq!(view.string().to_string(), format!("{literal}▽かよう"));
        assert_eq!(view.markedRange(), NSRange::new(start, 4));
        assert_eq!(view.selectedRange(), NSRange::new(start + 3, 0));
        assert!(key(53, 0, "\u{1b}"));
        assert_eq!(view.string().to_string(), literal);
        assert!(!view.hasMarkedText());

        // Cancelling an okuri lookup must retain the two-kana unit kya.
        // The last Backspace removes both kana and the preedit marker.
        for (code, flags, text) in [
            (40, SHIFT, "K"),
            (16, 0, "y"),
            (0, 0, "a"),
            (45, 0, "n"),
            (34, SHIFT, "I"),
        ] {
            assert!(key(code, flags, text));
        }
        assert!(key(53, 0, "\u{1b}"));
        assert_eq!(view.string().to_string(), format!("{literal}▽きゃんい"));
        for expected in ["▽きゃん", "▽きゃ", ""] {
            assert!(key(51, 0, "\u{7f}"));
            assert_eq!(view.string().to_string(), format!("{literal}{expected}"));
            let length = expected.encode_utf16().count();
            assert_eq!(view.selectedRange(), NSRange::new(start + length, 0));
            assert_eq!(view.hasMarkedText(), length != 0);
            if length != 0 {
                assert_eq!(view.markedRange(), NSRange::new(start, length));
            }
        }

        // Uppercase okuri starts lookup as soon as the ending is complete.
        for (code, flags, text) in [(40, SHIFT, "K"), (0, 0, "a"), (40, SHIFT, "K")] {
            assert!(key(code, flags, text));
        }
        for (code, text) in [
            (123, "\u{f702}"),
            (124, "\u{f703}"),
            (125, "\u{f701}"),
            (126, "\u{f700}"),
            (48, "\t"),
        ] {
            assert!(key(code, 0, text));
            assert_eq!(view.string().to_string(), format!("{literal}▽かk"));
            assert_eq!(view.selectedRange(), NSRange::new(start + 3, 0));
        }
        assert!(!key(48, SHIFT, "\u{19}"));
        assert!(key(117, 1 << 23, "\u{f728}"));
        assert_eq!(view.string().to_string(), format!("{literal}▽かk"));
        assert_eq!(view.markedRange(), NSRange::new(start, 3));
        assert!(key(32, 0, "u"));
        assert_eq!(view.string().to_string(), format!("{literal}▼書く"));
        assert!(key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.string().to_string(), format!("{literal}書く"));
        assert_eq!(
            view.selectedRange(),
            NSRange::new(literal.encode_utf16().count() + 2, 0)
        );
        // Edit a registration in the middle, then retrieve it on the
        // next lookup. The synthetic session has no persistence adapter.
        let base = format!("{literal}書く");
        let start = base.encode_utf16().count();
        let reading = [
            (17, SHIFT, "T"),
            (1, 0, "s"),
            (32, 0, "u"),
            (5, 0, "g"),
            (32, 0, "u"),
            (49, 0, " "),
        ];
        for (code, flags, text) in reading {
            assert!(key(code, flags, text));
        }
        assert_eq!(view.string().to_string(), format!("{base}[つぐ]"));
        for (code, text) in [(16, "y"), (31, "o"), (123, "\u{f702}")] {
            assert!(key(code, 0, text));
        }
        for (code, text, expected) in [(40, "k", "kよ"), (0, "a", "かよ")] {
            assert!(key(code, 0, text));
            assert_eq!(view.string().to_string(), format!("{base}[つぐ]{expected}"));
            assert_eq!(view.markedRange(), NSRange::new(start, 6));
            assert_eq!(view.selectedRange(), NSRange::new(start + 5, 0));
        }
        assert!(key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.string().to_string(), format!("{base}かよ"));
        for (code, flags, text) in reading {
            assert!(key(code, flags, text));
        }
        assert_eq!(view.string().to_string(), format!("{base}かよ▼かよ"));
        assert!(key(36, 0, "\r"));
        assert!(!view.hasMarkedText());
        assert_eq!(view.string().to_string(), format!("{base}かよかよ"));
        assert_eq!(view.selectedRange(), NSRange::new(start + 4, 0));
        assert_eq!(
            session.take_registration(),
            Some(("つぐ".into(), "かよ".into()))
        );
        assert_eq!(session.take_registration(), None);
        println!("AppKit NSTextView passed UTF-16 selection, cancellation, kana conversion, katakana, ASCII and SKK");
        faults::reconversion(&client);
        faults::completion(&client);
        faults::reactivation(&client);
        bridge::hosted_benchmark();
        if !cfg!(debug_assertions) {
            measure_delivery(&client);
        }
    });
}

// Time decoding through synchronous NSTextView delivery. Event construction,
// resetting the synthetic document and checking the result are outside the
// measured interval. No TIS selection, display refresh or IMK IPC is involved.
fn measure_delivery(client: &HostClient) {
    const WARM: usize = 16;
    const RUNS: usize = 128;
    let view = &client.ivars().view;
    let mut session = Session::default();
    let marked = Cell::new(false);
    let mut typing = Vec::with_capacity(RUNS * 7);
    let mut converting = Vec::with_capacity(RUNS);
    let mut committing = Vec::with_capacity(RUNS);
    for run in 0..WARM + RUNS {
        view.setString(&NSString::from_str("駅😀。"));
        view.setSelectedRange(NSRange::new(3, 0));
        for (code, text) in [
            (45, "n"),
            (34, "i"),
            (4, "h"),
            (31, "o"),
            (45, "n"),
            (5, "g"),
            (31, "o"),
            (49, " "),
            (36, "\r"),
        ] {
            let event = key_event(code, 0, text);
            let start = std::time::Instant::now();
            let key = decode_key(&event, event.keyCode(), event.modifierFlags().bits()).unwrap();
            let out = session.handle(key);
            deliver(client, &marked, &out);
            let elapsed = start.elapsed().as_nanos();
            assert!(out.handled);
            if run >= WARM {
                match code {
                    49 => converting.push(elapsed),
                    36 => committing.push(elapsed),
                    _ => typing.push(elapsed),
                }
            }
            if code == 49 {
                assert_eq!(view.markedRange(), NSRange::new(3, 3));
                assert_eq!(view.string().to_string(), "駅😀日本語。");
            }
        }
        assert!(!view.hasMarkedText() && !marked.get());
        assert_eq!(view.string().to_string(), "駅😀日本語。");
        assert_eq!(view.selectedRange(), NSRange::new(6, 0));
    }
    for (stage, mut ns) in [
        ("reading", typing),
        ("conversion", converting),
        ("commit", committing),
    ] {
        ns.sort_unstable();
        let pct = |p: usize| ns[(p * ns.len()).div_ceil(100) - 1];
        println!(
            "AppKit delivery stage={stage} n={} p50_ns={} p95_ns={} p99_ns={}",
            ns.len(),
            pct(50),
            pct(95),
            pct(99)
        );
    }
}

// This probe supplies a synthetic, explicitly allowed host, without registering
// an IMK server or inspecting the actual foreground app. Use the real worker,
// deadline, client reads, validation and insertion from the native path.
const TAB_SCOPE: &str = "org.tsugu.tab-probe";

fn tab_context(client: &HostClient) -> Option<Context> {
    let selection = client.ivars().view.selectedRange();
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

// Use a real presentation ticket and the normal acceptance path. Only the
// server-owned candidate window and foreground-app lookup are absent.
fn tab_offer(state: &State, ctx: &Context, text: &str) {
    assert!(ctx.allows_insertion(text));
    state.displayed.set(Some(std::time::Instant::now()));
    state
        .suggestion
        .replace(Some((ctx.clone(), text.to_owned())));
    state.present(vec![text.to_owned()]);
}

fn tab_result(client: &HostClient) -> (Context, String) {
    let job = settings()
        .worker
        .submit_for(tab_context(client).unwrap(), settings().timeout)
        .expect("completion queue");
    wait_for_reply(job)
}

fn wait_for_reply(job: Pending) -> (Context, String) {
    loop {
        match job.poll() {
            Poll::Wait => std::thread::sleep(std::time::Duration::from_millis(1)),
            Poll::Ready(ctx, text) => return (ctx, text),
            Poll::Cancelled => panic!("no text completion from disposable daemon"),
        }
    }
}

// Hold the response until the NSTextView has already changed, including
// edits that leave both the UTF-16 caret and document length unchanged.
fn stale_probe(client: &HostClient) {
    use std::time::Duration;
    let view = &client.ivars().view;
    for (document, caret) in [
        ("Thanks FOR .", 11),
        ("Thanks for !", 11),
        ("Thanks for .", 10),
    ] {
        view.setString(&NSString::from_str("Thanks for ."));
        view.setSelectedRange(NSRange::new(11, 0));
        let original = tab_context(client).unwrap();
        assert!(!original.preview_valid(Some(&original), Duration::from_secs(5)));
        let job = settings()
            .worker
            .submit_for(original.clone(), settings().timeout)
            .unwrap();
        view.setString(&NSString::from_str(document));
        view.setSelectedRange(NSRange::new(caret, 0));
        let (ctx, text) = wait_for_reply(job);
        assert_eq!(ctx, original);
        assert_eq!(text, "the update");
        let state = State::default();
        tab_offer(&state, &ctx, &text);
        assert!(!state.accept(
            client,
            false,
            |_| tab_context(client),
            || panic!("stale prediction")
        ));
        assert!(state.suggestion.borrow().is_none());
        assert_eq!(view.string().to_string(), document);
        assert_eq!(view.selectedRange(), NSRange::new(caret, 0));
        assert!(!view.hasMarkedText());
    }
    println!("AppKit stale Tab rejection passed");
}

// The disposable peer signals via stdin once it has received the first
// request and sent an incomplete frame. No keyboard events leave this view.
fn cancellation_probe(client: &HostClient) {
    assert!(std::env::var_os("TSUGU_HOME").is_some());
    assert_eq!(settings().allow, [TAB_SCOPE]);
    let view = &client.ivars().view;
    let pending = settings()
        .worker
        .submit_for(tab_context(client).unwrap(), settings().timeout)
        .unwrap();
    let mut signal = String::new();
    std::io::stdin().read_line(&mut signal).unwrap();
    assert_eq!(signal, "cancel\n");
    assert!(matches!(pending.poll(), Poll::Wait));
    view.setString(&NSString::from_str("海😀。"));
    view.setSelectedRange(NSRange::new(3, 0));
    drop(pending);
    let (ctx, text) = tab_result(client);
    assert_eq!(text, "です");
    assert!(ctx.preview_valid(tab_context(client).as_ref(), std::time::Duration::ZERO));
    insert(client, &text);
    assert_eq!(view.string().to_string(), "海😀です。");
    assert_eq!(view.selectedRange(), NSRange::new(5, 0));
    assert!(!view.hasMarkedText());
    println!("AppKit blocked Tab cancellation passed");
}

// Use a disposable peer and a synthetic, opted-in app identity. The
// request worker, reply decoding, anchor check and session are production code.
fn offer_probe(client: &HostClient) {
    use std::time::Instant;
    assert!(std::env::var_os("TSUGU_HOME").is_some());
    // The disposable policy includes a separate app missing each grant.
    assert_eq!(settings().precompute, [TAB_SCOPE]);
    assert!(settings().rank_allow.iter().any(|id| id == TAB_SCOPE));
    assert!(settings().generation_allow.iter().any(|id| id == TAB_SCOPE));
    assert!(settings().left_allow.is_empty());
    let view = &client.ivars().view;
    let session = RefCell::new(Session::default());
    let marked = Cell::new(false);
    let timer = warmup::Warmup::default();
    let now = Instant::now();
    // Resolve the trailing n before pressing Space. Drive the idle timer
    // with logical time so slow hosted workers never affect the debounce.
    for (i, c) in "nihonn".chars().enumerate() {
        let out = session.borrow_mut().handle(Key::Char(c));
        assert_eq!(timer.arm(i as u64 + 1, now, &out), i == 5);
        deliver(client, &marked, &out);
    }
    assert_eq!(timer.fire(6, now + warmup::DELAY), warmup::Action::Start);
    let passive_context = Context {
        scope: TAB_SCOPE.into(),
        caret: 0,
        prefix: session.borrow().reading(),
        suffix: String::new(),
    };
    assert_eq!(passive_context.prefix, "にほん");
    let before = (
        view.string().to_string(),
        view.markedRange(),
        view.selectedRange(),
    );
    assert_eq!(before.0, "駅😀にほん。");
    let passive = NativePending::passive(passive_context.clone()).unwrap();
    loop {
        match passive.poll() {
            Some(Poll::Wait) => std::thread::sleep(std::time::Duration::from_millis(1)),
            None => break,
            Some(Poll::Cancelled) => panic!("missing passive response"),
            Some(Poll::Ready(..)) => panic!("passive response escaped to the UI"),
        }
    }
    drop(passive);
    assert_eq!(
        before,
        (
            view.string().to_string(),
            view.markedRange(),
            view.selectedRange()
        )
    );
    let initial = session.borrow_mut().handle(Key::Space);
    deliver(client, &marked, &initial);
    assert_eq!(initial.preedit, "日本");
    let context = Context {
        scope: TAB_SCOPE.into(),
        caret: 0,
        prefix: session.borrow().reading(),
        suffix: String::new(),
    };
    assert_eq!(context, passive_context);
    assert!(!initial.candidates.iter().any(|s| s == "受動候補"));
    let capture = |revision| RankAnchor::capture(client, revision, Some(view.markedRange()));
    let anchor = capture(7).unwrap();
    let submit = || {
        settings()
            .ranker
            .submit_for(context.clone(), rank_timeout(true))
            .unwrap()
    };
    let obsolete = submit();
    let mut signal = String::new();
    std::io::stdin().read_line(&mut signal).unwrap();
    assert_eq!(signal, "cancel\n");
    assert!(matches!(obsolete.poll(), Poll::Wait));
    drop(obsolete);

    let submitted = Instant::now();
    let active = NativePending {
        generation: panel::Generation::capture(),
        submitted,
        anchor: Some(anchor),
        job: submit(),
    };
    let (returned, reply) = loop {
        match active.poll() {
            Some(Poll::Wait) => std::thread::sleep(std::time::Duration::from_millis(1)),
            Some(Poll::Ready(ctx, response)) => break (ctx, response),
            _ => panic!("missing anchored Space response"),
        }
    };
    assert_eq!(returned, context);
    let apply = |scope: &str, revision, time| {
        let mut current = context.clone();
        current.scope = scope.into();
        rank_reply(
            &session,
            returned.clone(),
            anchor,
            capture(revision).map(|a| (current, a)),
            time,
            &reply,
        )
    };
    let abstention = serde_json::to_string(&(vec!["二本"], Option::<String>::None)).unwrap();
    assert!(rank_reply(
        &session,
        returned.clone(),
        anchor,
        Some((context.clone(), anchor)),
        submitted,
        &abstention
    )
    .is_none());
    // Even an identical reading and range cannot revive a superseded request.
    assert!(apply(TAB_SCOPE, 8, submitted).is_none());
    assert!(apply("org.tsugu.other", 7, submitted).is_none());
    assert!(apply(TAB_SCOPE, 7, submitted - rank_timeout(true)).is_none());
    let caret = view.selectedRange();
    // Move only the caret inside the same mark. Directly setting the
    // selection can cancel composition on some NSTextView versions.
    mark(client, &initial.preedit, 1);
    assert_eq!(view.selectedRange(), NSRange::new(4, 0));
    assert_eq!(capture(7).unwrap().mark, anchor.mark);
    assert!(apply(TAB_SCOPE, 7, submitted).is_none());
    mark(client, &initial.preedit, initial.cursor_utf16);
    assert_eq!(capture(7), Some(anchor));
    let Some(RankUpdate::Panel(mut candidates)) = apply(TAB_SCOPE, 7, submitted) else {
        panic!("expected a single panel-only offer")
    };
    assert_eq!(candidates.pop().as_deref(), Some("日本🇯🇵"));
    assert_eq!(candidates, initial.candidates);
    assert_eq!(view.string().to_string(), "駅😀日本。");
    assert_eq!(view.selectedRange(), caret);
    assert_eq!(view.markedRange(), NSRange::new(3, 2));
    assert!(apply(TAB_SCOPE, 7, submitted).is_none());
    let chosen = session.borrow_mut().handle(Key::Select(candidates.len()));
    assert_eq!(chosen.commit, "日本🇯🇵");
    deliver(client, &marked, &chosen);
    assert_eq!(view.string().to_string(), "駅😀日本🇯🇵。");
    assert!(!view.hasMarkedText());
    println!("AppKit passive offer discard passed");
    println!("AppKit candidate offer passed");
}

fn tab_probe(client: &HostClient) {
    assert!(std::env::var_os("TSUGU_HOME").is_some());
    assert_eq!(settings().allow, [TAB_SCOPE]);
    let view = &client.ivars().view;
    stale_probe(client);
    faults::tab(client);
    let state = State::default();
    for (prefix, first, rest, suffix) in [
        ("Thanks for ", "t", "he update", "."),
        ("Good", " ", "morning", "."),
        ("Done", ".", " Next", "."),
        ("Hello", ",", " world", "!"),
        ("Line one", "\n", "Line two", "."),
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
            tab_offer(&state, &ctx, &text);
            let mut requested = false;
            assert!(state.accept(
                client,
                partial,
                |_| tab_context(client),
                || requested = true
            ));
            assert!(requested);
            assert!(state.suggestion.borrow().is_none());
            assert!(state.presentation.current().is_none());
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
