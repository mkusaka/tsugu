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

fn start_conversion() -> (Session, tsugu_input::Output) {
    let mut session = Session::default();
    for c in "nihon".chars() {
        session.handle(Key::Char(c));
    }
    let out = session.handle(Key::Space);
    (session, out)
}

#[test]
fn offered_candidate_requires_explicit_selection() {
    let (mut session, mut original) = start_conversion();
    let suggestion = "日本🇯🇵";
    let offered = session.offer_candidate("にほん", suggestion).unwrap();
    original.candidates.push(suggestion.into());
    assert_eq!(offered, original);
    assert!(session.offer_candidate("にほん", "追加").is_none());
    assert!(session
        .reorder_candidates(&[suggestion.to_owned()])
        .is_none());
    assert_eq!(session.handle(Key::Enter).commit, "日本");

    let (mut session, _) = start_conversion();
    let ranked = session.reorder_candidates(&["二本".into()]).unwrap();
    let offered = session.offer_candidate("にほん", suggestion).unwrap();
    assert_eq!(offered.preedit, ranked.preedit);
    assert_eq!(offered.cursor_utf16, ranked.cursor_utf16);
    let index = offered.candidates.len() - 1;
    assert_eq!(session.handle(Key::Select(index)).commit, suggestion);
    assert!(session.flush().is_empty());
}

#[test]
fn offers_reject_stale_unselected_and_non_conversion_input() {
    let (mut session, _) = start_conversion();
    assert!(session.offer_candidate("にほんご", "別").is_none());
    for key in [Key::Down, Key::Up, Key::Escape, Key::Tab] {
        session.handle(key);
        assert!(session.offer_candidate("にほん", "別").is_none());
    }
    session.handle(Key::Engine(tsugu_input::Engine::Skk));
    for c in "Nihon".chars() {
        session.handle(Key::Char(c));
    }
    session.handle(Key::Space);
    assert!(session.offer_candidate("にほん", "別").is_none());
}

#[test]
fn invalid_offers_leave_the_initial_selection_intact() {
    let (mut session, mut expected) = start_conversion();
    for value in [
        "",
        "　",
        "日本",
        "にほん",
        "a\n",
        "a\0",
        "\u{061c}a",
        "a\u{200e}",
        "a\u{202e}",
        "a\u{2066}",
        "a\u{2069}",
        "a\u{ee00}",
        "a\u{ee01}",
        "a\u{ee02}",
        "<|im_end|>",
        "<fim_prefix>",
        "</s>",
        "[PAD]",
        &"あ".repeat(86),
    ] {
        assert!(session.offer_candidate("にほん", value).is_none());
    }
    let valid = "語".repeat(85) + "a";
    expected.candidates.push(valid.clone());
    assert_eq!(session.offer_candidate("にほん", &valid), Some(expected));
}

#[test]
fn ranking_cannot_override_navigation_or_reenter_after_wraparound() {
    let (mut session, _) = start_conversion();
    assert_eq!(session.handle(Key::Down).preedit, "二本");
    assert!(session.reorder_candidates(&["日本".into()]).is_none());
    assert_eq!(session.handle(Key::Up).preedit, "日本");
    assert!(session.reorder_candidates(&["二本".into()]).is_none());
    assert_eq!(session.handle(Key::Enter).commit, "日本");
    for action in [Key::Left, Key::Right, Key::Shrink, Key::Extend] {
        let (mut session, _) = start_conversion();
        let current = session.handle(action);
        assert!(session.reorder_candidates(&["二本".into()]).is_none());
        assert_eq!(session.handle(Key::Enter).commit, current.preedit);
    }
}

#[test]
fn prediction_and_explicit_reconversion_do_not_open_background_ranking() {
    let mut s = Session::default();
    for c in "nihon".chars() {
        s.handle(Key::Char(c));
    }
    let predicted = s.handle(Key::Tab);
    assert!(s.reorder_candidates(&["二本".into()]).is_none());
    assert_eq!(s.flush(), predicted.preedit);
    let restored = s.reconvert("日本");
    assert!(s.reorder_candidates(&["二本".into()]).is_none());
    assert!(s.offer_candidate("にほん", "追加").is_none());
    assert_eq!(s.flush(), restored.preedit);
}
