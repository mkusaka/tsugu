use tsugu_input::{Key, Session};

#[test]
fn async_ranking_preserves_the_marked_range_and_never_injects_text() {
    let mut session = Session::default();
    let preferred = ["invented".to_owned(), "二本".to_owned()];
    assert!(session.reorder_candidates(&preferred).is_none());
    for c in "nihon".chars() {
        session.handle(Key::Char(c));
    }
    let first = session.handle(Key::Space);
    assert_eq!(first.preedit, "日本");
    let output = session.reorder_candidates(&preferred).unwrap();
    assert!(output.handled);
    assert!(output.commit.is_empty());
    assert_eq!(output.preedit, "二本");
    assert_eq!(output.cursor_utf16, 2);
    assert_eq!(output.selected, 0);
    assert_eq!(output.candidates[0], output.preedit);
    assert_eq!(output.candidates.len(), first.candidates.len());
    assert!(!output.candidates.contains(&preferred[0]));
    assert_eq!(session.handle(Key::Enter).commit, "二本");
    assert!(session.reorder_candidates(&preferred).is_none());
}
