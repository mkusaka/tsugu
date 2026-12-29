use tsugu_input::{Composer, ConversionCache, Dictionary, Engine, Key, Mode, Session};

#[test]
fn edit_one_rendered_cluster_in_both_directions() {
    for (raw, displayed) in [
        ("ka\u{3099}", "か\u{3099}"),
        ("👩🏽‍💻", "👩🏽‍💻"),
        ("🇯🇵", "🇯🇵"),
        ("✈️", "✈️"),
        ("1️⃣", "1️⃣"),
        ("kya", "きゃ"),
    ] {
        let mut c = Composer::default();
        c.replace(&format!("前{raw}後"));
        c.left();
        let right = 1 + displayed.encode_utf16().count();
        let (text, cursor) = c.render(Mode::Hiragana, false);
        assert_eq!(text, format!("前{displayed}後"));
        assert_eq!(cursor, right);
        c.left();
        assert_eq!(c.render(Mode::Hiragana, false).1, 1);
        let mut forward = c.clone();
        forward.delete();
        assert_eq!(forward.raw(), "前後");
        c.right();
        assert_eq!(c.render(Mode::Hiragana, false).1, right);
        c.backspace();
        assert_eq!(c.raw(), "前後");
    }
}

#[test]
fn cursor_follows_a_newly_joined_cluster() {
    let mut c = Composer::default();
    c.replace("👩💻");
    c.left();
    c.insert('\u{200d}');
    assert_eq!(c.render(Mode::Hiragana, false), ("👩‍💻".into(), 5));
    c.backspace();
    assert!(c.raw().is_empty());
    c.replace("🇯中🇵");
    c.left();
    c.backspace();
    assert_eq!(c.render(Mode::Hiragana, false), ("🇯🇵".into(), 4));
    c.backspace();
    assert!(c.raw().is_empty());
}

#[test]
fn pending_roman_keys_remain_individually_editable() {
    let mut c = Composer::default();
    c.replace("sh");
    c.left();
    assert_eq!(c.render(Mode::Hiragana, false), ("sh".into(), 1));
    c.delete();
    assert_eq!(c.raw(), "s");
}

#[test]
fn cache_and_partial_commits_do_not_split_graphemes() {
    let mut d = Dictionary::empty();
    d.insert("か", "仮", 0);
    let mut cache = ConversionCache::default();
    assert_eq!(d.convert_cached("か", 1, &mut cache), ["仮"]);
    assert_eq!(
        d.convert_cached("か\u{3099}", 1, &mut cache),
        ["か\u{3099}"]
    );
    assert_eq!(d.segments("👩🏽‍💻🇯🇵").len(), 2);
    let mut s = Session::new(Engine::Standard, d);
    for c in "👩🏽‍💻🇯🇵".chars() {
        s.handle(Key::Char(c));
    }
    s.handle(Key::Space);
    assert_eq!(s.handle(Key::Shrink).cursor_utf16, 7);
    let out = s.handle(Key::CommitSegment);
    assert_eq!(out.commit, "👩🏽‍💻");
    assert_eq!(out.preedit, "🇯🇵");
    assert_eq!(s.handle(Key::Enter).commit, "🇯🇵");
}

#[test]
fn sparse_custom_trigger_lengths_survive_copy_on_write_and_removal() {
    let mut c = Composer::default();
    let trigger = "xy".repeat(2048);
    c.rules.set(&trigger, "👩🏽‍💻");
    c.replace(&trigger);
    let original = c.clone();
    assert_eq!(c.render(Mode::Hiragana, false), ("👩🏽‍💻".into(), 7));
    c.rules.set(&trigger, "");
    c.replace(&"ka".repeat(2048));
    assert_eq!(c.render(Mode::Hiragana, false).1, 2048);
    c.replace(&trigger);
    assert_ne!(c.render(Mode::Hiragana, false).0, "👩🏽‍💻");
    assert_eq!(original.render(Mode::Hiragana, false).0, "👩🏽‍💻");
}

#[test]
fn cache_rebuilds_graphemes_crossing_identifier_rollback() {
    let mut d = Dictionary::empty();
    d.insert("あ", "亜", 1);
    let mut cache = ConversionCache::default();
    // Prepend joins the following ASCII letter into a single grapheme.
    // Rolling an identifier back to its first ASCII byte can bisect it.
    for cluster in [
        "\u{600}\u{600}a",
        "\u{600}\u{600}\u{600}Z",
        "\u{110bd}1",
        "👩🏽‍💻",
        "🇯🇵",
        "か\u{3099}",
        "1️⃣",
    ] {
        for suffix in ["", "あ", "", "BC", "BCあ", "B", "\u{301}", "あ", ""] {
            let text = format!("{cluster}{suffix}");
            let cold = d.convert(&text, 4);
            assert!(!cold.is_empty());
            assert_eq!(d.convert_cached(&text, 4, &mut cache), cold, "{text:?}");
        }
    }
}
