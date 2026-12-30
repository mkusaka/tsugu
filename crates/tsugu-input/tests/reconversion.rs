use tsugu_input::{Dictionary, Engine, Key, Session};

#[test]
fn reconversion_preserves_literal_text_and_recovers_multiple_readings() {
    let mut s = Session::default();
    assert_eq!(s.reconvert("今日は日本語です").preedit, "今日は日本語です");
    assert_eq!(s.reading(), "きょうはにほんごです");
    assert_eq!(s.handle(Key::Right).preedit, "今日は日本語です");
    assert_eq!(s.handle(Key::Space).preedit, "京は日本語です");
    assert_eq!(s.handle(Key::Enter).commit, "京は日本語です");
    s.reconvert("東京大学のcargo🦀謎");
    assert_eq!(s.reading(), "とうきょうだいがくのcargo🦀謎");
    assert_eq!(s.handle(Key::Enter).commit, "東京大学のcargo🦀謎");
}

#[test]
fn reconversion_chooses_full_coverage_before_cost_and_respects_overlays() {
    let mut d = Dictionary::empty();
    d.insert("あ", "甲", 30);
    d.insert("い", "乙丙", 50);
    d.insert("う", "甲乙", 1);
    d.insert("あk", "甲", 0);
    let path = std::env::temp_dir().join(format!("tsugu-reconvert-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let mut compact = d.clone();
    compact.compact();
    for dictionary in [d, compact, mapped] {
        let mut s = Session::new(Engine::Standard, dictionary);
        s.reconvert("甲乙丙");
        assert_eq!(s.reading(), "あい");
        s.dictionary_mut().insert("え", "甲", 0);
        s.reconvert("甲乙丙");
        assert_eq!(s.reading(), "えい");
        s.dictionary_mut().insert("お", "甲乙丙", 100);
        s.reconvert("甲乙丙");
        assert_eq!(s.reading(), "お");
    }
}

#[test]
fn fallback_respects_grapheme_boundaries_and_host_range_limit() {
    let mut d = Dictionary::default();
    d.insert("よし", "𠮷", 1);
    let mut s = Session::new(Engine::Standard, d);
    s.reconvert("𠮷と今日\u{fe00}");
    // The variation selector belongs to the final character of 今日.
    assert_eq!(s.reading(), "よしと今日\u{fe00}");
    for n in [63, 64] {
        let prefix = "😀".repeat(n);
        s.reconvert(&format!("{prefix}今日"));
        let suffix = if n == 63 { "きょう" } else { "今日" };
        assert_eq!(s.reading(), format!("{prefix}{suffix}"));
    }
}

#[test]
fn a_trailing_particle_cannot_outweigh_a_known_compound() {
    let mut d = Dictionary::empty();
    d.insert("ごご", "午後", 3000);
    d.insert("うま", "午", 10);
    d.insert("あとで", "後で", 20);
    let mut s = Session::new(Engine::Standard, d);
    s.reconvert("午後です");
    assert_eq!(s.reading(), "ごごです");
}

#[test]
fn selected_text_is_not_a_raw_keystroke_sequence() {
    let mut s = Session::default();
    for selection in ["cargo", "mainから", "kana/romaji", "foo-bar。"] {
        s.reconvert(selection);
        assert_eq!(s.reading(), selection);
        assert_eq!(s.handle(Key::Escape).preedit, selection);
        assert_eq!(s.flush(), selection);
    }
}
