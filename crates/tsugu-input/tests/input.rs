use tsugu_input::*;
use Key::{Backspace, Char, Enter, Escape, Space};
fn type_in(session: &mut Session, text: &str) -> String {
    text.chars()
        .map(|c| session.handle(Char(c)).commit)
        .collect()
}
#[test]
fn romaji_rules() {
    for (input, expected) in [
        ("nihongo", "にほんご"),
        ("konnichiha", "こんにちは"),
        ("n'ya", "んや"),
        ("gakkou", "がっこう"),
        ("kann", "かん"),
        ("shashin", "しゃしん"),
        ("macOSで😀", "まcOSで😀"),
        ("matcha", "まっちゃ"),
        ("nyuuryoku", "にゅうりょく"),
    ] {
        assert_eq!(romanize(input), expected, "{input}");
    }
    let mut s = Session::default();
    let mut rules = Rules::default();
    rules.set(",", "，");
    rules.set(".", "");
    s.set_rules(rules);
    type_in(&mut s, ",.");
    assert_eq!(s.flush(), "，.");
}
#[test]
fn mixed_unicode_indices() {
    let s = "に💻a\u{301}";
    assert_eq!(utf16_to_byte(s, 2), None);
    assert_eq!(byte_to_utf16(s, 4), None);
    for i in 0..=s.len() {
        if s.is_char_boundary(i) {
            assert_eq!(utf16_to_byte(s, byte_to_utf16(s, i).unwrap()), Some(i));
        }
    }
}
#[test]
fn edit_middle() {
    let mut s = Session::default();
    type_in(&mut s, "ka😀ku");
    assert_eq!(s.handle(Key::Left).cursor_utf16, 3);
    assert_eq!(s.handle(Backspace).preedit, "かく");
    type_in(&mut s, "ki");
    assert_eq!(s.handle(Key::Delete).preedit, "かき");
    assert_eq!(s.handle(Enter).commit, "かき");
    assert!(!s.handle(Enter).handled);
}
#[test]
fn conversion() {
    let mut d = Dictionary::empty();
    assert_eq!(
        d.import_mozc("x\t0\t1\t1\tA\nx\t0\t2\t2\tB\ny\t3\t4\t0\tY\ninvalid"),
        3
    );
    d.connect(1, 3, 20);
    assert_eq!(d.convert("xy😀", 2), ["BY😀", "AY😀"]);
    assert!(d.convert("x", 0).is_empty());
    d.insert("xy", "whole", 0);
    assert_eq!(d.convert("xy", 1), ["whole"]);
    assert_eq!(d.prefixes("xyz").count(), 3);
    assert_eq!(d.predict("x", 2), ["A", "B"]);
}
#[test]
fn import_export() {
    let mut d = Dictionary::empty();
    assert_eq!(
        d.import_skk(";; note\nあ /亜;annotation/阿/\nかk /書/[く/書/]/"),
        3
    );
    assert_eq!(d.export_skk(), "あ /亜/阿/\nかk /書/\n");
    let mut bytes = Vec::new();
    d.write_to(&mut bytes).unwrap();
    for i in 0..bytes.len() {
        assert!(Dictionary::read_from(&bytes[..i]).is_err())
    }
    assert_eq!(
        Dictionary::read_from(&bytes[..]).unwrap().export_skk(),
        d.export_skk()
    );
}
#[test]
fn segments_and_cancel() {
    let mut s = Session::default();
    type_in(&mut s, "nihongo");
    assert_eq!(s.handle(Space).preedit, "日本語");
    assert_eq!(s.handle(Escape).preedit, "にほんご");
    s.handle(Space);
    assert_eq!(s.handle(Key::Shrink).preedit, "日本ご");
    let out = s.handle(Key::CommitSegment);
    assert_eq!(out.commit, "日本");
    assert_eq!(out.preedit, "ご");
    assert_eq!(s.handle(Enter).commit, "ご");
    assert_eq!(s.reconvert("きょう").preedit, "今日");
    assert_eq!(s.handle(Key::Select(1)).commit, "京");
}
#[test]
fn skk() {
    let mut s = Session::new(Engine::Skk, Dictionary::default());
    assert_eq!(type_in(&mut s, "konnichiha"), "こんにちは");
    type_in(&mut s, "KaKu");
    assert_eq!(s.handle(Space).preedit, "▼描く");
    assert_eq!(s.handle(Enter).commit, "描く");
    type_in(&mut s, "Kyou");
    assert_eq!(s.handle(Space).preedit, "▼今日");
    assert_eq!(type_in(&mut s, "ha"), "今日は");
    type_in(&mut s, "/123");
    assert_eq!(s.handle(Space).preedit, "▼１２３");
    assert_eq!(s.handle(Space).preedit, "▼一二三");
    assert_eq!(s.flush(), "一二三");
}
#[test]
fn registration_and_isolation() {
    let d = Dictionary::default();
    let mut s = Session::new(Engine::Skk, d.clone());
    type_in(&mut s, "Tsugu");
    assert_eq!(s.handle(Space).preedit, "[つぐ]");
    type_in(&mut s, "継ぐ");
    assert_eq!(s.handle(Enter).commit, "継ぐ");
    assert_eq!(s.take_registration(), Some(("つぐ".into(), "継ぐ".into())));
    assert!(s.take_registration().is_none());
    assert!(d.exact("つぐ").is_empty());
    type_in(&mut s, "Tsugu");
    assert_eq!(s.handle(Space).preedit, "▼継ぐ");
    assert_eq!(s.handle(Key::Engine(Engine::Standard)).commit, "継ぐ");
}
#[test]
fn event_sequences_preserve_cursor_and_selection_bounds() {
    let mut s = Session::default();
    let keys = [
        Char('k'),
        Char('a'),
        Char('n'),
        Char('😀'),
        Char('語'),
        Char('K'),
        Char('h'),
        Char('y'),
        Char('あ'),
        Space,
        Enter,
        Backspace,
        Escape,
        Key::Left,
        Key::Right,
        Key::Up,
        Key::Down,
        Key::Select(usize::MAX),
        Key::Delete,
        Key::Mode(Mode::Hiragana),
        Key::Mode(Mode::Katakana),
        Key::Engine(Engine::Standard),
        Key::Engine(Engine::Skk),
        Key::Shrink,
        Key::Extend,
        Key::CommitSegment,
        Key::Tab,
    ];
    let mut seed = 1u64;
    for _ in 0..50000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let out = s.handle(keys[(seed >> 32) as usize % keys.len()]);
        assert!(utf16_to_byte(&out.preedit, out.cursor_utf16).is_some());
        assert!(out.selected < out.candidates.len().max(1));
    }
}
