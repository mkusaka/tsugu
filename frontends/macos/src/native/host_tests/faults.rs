//! Inject synchronous callbacks while the real NSTextView bridge is
//! returning a substring or completing a replacement. No server or
//! foreground application is consulted in this synthetic host.
use super::*;
use std::rc::Rc;

pub(super) fn reconversion(client: &HostClient) {
    let host = client.ivars();
    let view = &host.view;
    let original = "😀今日。";
    let range = NSRange::new(2, 2);
    let allowed = |scope: &str| scope == "test.tsugu.host";
    let state = Rc::new(State::default());
    let other = Rc::new(State::default());
    let transfer = || {
        let next = other.clone();
        host.on_read.set(Some(Box::new(move |_| {
            next.present(vec!["別".into()]);
        })));
    };
    for invalid in ["今日\u{2028}です", "今日\u{2029}です", "今日\u{fffd}です"] {
        view.setString(&NSString::from_str(invalid));
        let before = view.string().to_string();
        view.setSelectedRange(NSRange::new(0, view.string().length()));
        assert!(!state.begin_reconversion(client, allowed));
        assert!(state.presentation.current().is_none());
        assert_eq!(view.string().to_string(), before);
    }
    view.setString(&NSString::from_str(original));
    view.setSelectedRange(range);

    // A competing controller can open its list on the very first read.
    transfer();
    assert!(!state.begin_reconversion(client, allowed));
    assert!(other.presentation.current().is_some());
    assert!(state.reconversion.borrow().is_none());
    other.clear_panel();

    // A synchronous disconnect during the initial read changes only
    // the controller revision. No new presentation should be created.
    let old = state.clone();
    host.on_read.set(Some(Box::new(move |_| old.finish(None))));
    assert!(!state.begin_reconversion(client, allowed));
    assert!(state.presentation.current().is_none());

    // Both keyboard and panel callbacks must lose to a newer owner.
    for key in [Key::Enter, Key::Select(1)] {
        assert!(state.begin_reconversion(client, allowed));
        assert!(state.reselect(client, Key::Space, allowed));
        assert_eq!(state.candidates.borrow()[state.selected.get()], "京");
        transfer();
        assert!(!state.reselect(client, key, allowed));
        assert_eq!(view.string().to_string(), original);
        assert_eq!(view.selectedRange(), range);
        state.clear_panel();
        assert!(other.presentation.current().is_some());
        other.clear_panel();
    }

    // Reject an app or range change after fetching the old substring.
    assert!(state.begin_reconversion(client, allowed));
    host.on_read
        .set(Some(Box::new(|h| h.scope.set("test.tsugu.other"))));
    assert!(!state.reselect(client, Key::Select(1), allowed));
    assert!(state.presentation.current().is_none());
    host.scope.set("test.tsugu.host");
    assert!(state.begin_reconversion(client, allowed));
    host.on_read.set(Some(Box::new(|h| {
        h.view.setSelectedRange(NSRange::new(0, 2));
    })));
    assert!(!state.reselect(client, Key::Select(1), allowed));
    assert_eq!(view.string().to_string(), original);
    assert_eq!(view.selectedRange(), NSRange::new(0, 2));
    assert!(state.presentation.current().is_none());

    // A changed document may retain both the app and the UTF-16 range.
    view.setSelectedRange(range);
    assert!(state.begin_reconversion(client, allowed));
    view.setString(&NSString::from_str("😀明日。"));
    view.setSelectedRange(range);
    assert!(!state.reselect(client, Key::Select(1), allowed));
    assert_eq!(view.string().to_string(), "😀明日。");
    assert_eq!(view.selectedRange(), range);
    assert!(state.presentation.current().is_none());
    view.setString(&NSString::from_str(original));

    // A successful insert can synchronously open another list in the
    // same controller. Cleanup belongs to the old ticket only.
    view.setSelectedRange(range);
    assert!(state.begin_reconversion(client, allowed));
    let next = state.clone();
    host.on_insert
        .set(Some(Box::new(move |_| next.present(vec!["新".into()]))));
    assert!(state.reselect(client, Key::Select(1), allowed));
    assert_eq!(view.string().to_string(), "😀京。");
    assert_eq!(view.selectedRange(), NSRange::new(3, 0));
    assert!(state.presentation.current().is_some());
    assert_eq!(*state.candidates.borrow(), ["新"]);
    state.clear_panel();
    println!("AppKit reconversion passed disconnect, scope, range, panel transfer and reentrant insertion checks");
}

// A late completion can have the same scope, document, caret and
// controller revision as a newer presentation in the same application.
pub(super) fn completion(client: &HostClient) {
    let host = client.ivars();
    let view = &host.view;
    view.setString(&NSString::from_str("😀京。"));
    view.setSelectedRange(NSRange::new(3, 0));
    let (prefix, suffix) = read_window(client, 3).unwrap();
    let context = Context {
        scope: host.scope.get().into(),
        caret: 3,
        prefix,
        suffix,
    };
    let worker = Worker::new(|_| "都".into());
    let pending = NativePending {
        generation: panel::Generation::capture(),
        submitted: std::time::Instant::now(),
        anchor: None,
        job: worker.submit(context.clone()).unwrap(),
    };
    let other = Rc::new(State::default());
    let next = other.clone();
    host.on_read.set(Some(Box::new(move |_| {
        next.present(vec!["新".into()]);
    })));
    let window = read_window(client, 3).unwrap();
    assert_eq!(window, (context.prefix, context.suffix));
    assert_eq!(view.selectedRange(), NSRange::new(3, 0));
    assert!(pending.poll().is_none());
    assert!(other.presentation.current().is_some());
    other.clear_panel();
    assert!(pending.poll().is_none());
    println!("AppKit discarded a superseded completion with an unchanged document and caret");
}
