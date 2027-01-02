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

#[test]
fn editing_a_recovered_reading_composes_new_keys_and_preserves_host_ascii() {
    for (selection, expected) in [
        ("にほん", "にほかん"),
        ("今日", "きょかう"),
        ("cargoにほん", "cargoにほかん"),
        ("にほんcargo", "にほかんcargo"),
    ] {
        let mut s = Session::default();
        s.reconvert(selection);
        s.handle(Key::Escape);
        for _ in 0..if selection.ends_with("cargo") { 6 } else { 1 } {
            s.handle(Key::Left);
        }
        s.handle(Key::Char('k'));
        assert_eq!(s.handle(Key::Char('a')).preedit, expected);
        assert_eq!(s.handle(Key::Enter).commit, expected);
    }
}

#[test]
fn protected_ascii_follows_partial_commit_and_deletion() {
    let mut s = Session::default();
    s.reconvert("にほんcargo");
    assert_eq!(s.handle(Key::Right).preedit, "日本cargo");
    let partial = s.handle(Key::CommitSegment);
    assert_eq!(partial.commit, "日本");
    assert_eq!(partial.preedit, "cargo");
    s.handle(Key::Left);
    s.handle(Key::Left);
    assert_eq!(s.handle(Key::Backspace).preedit, "cago");
    assert_eq!(s.handle(Key::Delete).preedit, "cao");
    s.handle(Key::Left);
    s.handle(Key::Left);
    s.handle(Key::Char('k'));
    assert_eq!(s.handle(Key::Char('a')).preedit, "かcao");
    assert_eq!(s.handle(Key::Enter).commit, "かcao");
}

#[test]
fn literal_ascii_never_becomes_a_raw_typo_after_cancellation() {
    let mut s = Session::default();
    for selection in ["nihogno", "sudi", "kanki"] {
        let original = s.reconvert(selection);
        s.handle(Key::Escape);
        assert_eq!(s.handle(Key::Space).candidates, original.candidates);
        assert_eq!(s.handle(Key::Enter).commit, selection);
    }

    s.reconvert("Xsudi");
    s.handle(Key::Escape);
    for _ in 0..4 {
        s.handle(Key::Left);
    }
    assert_eq!(s.handle(Key::Backspace).preedit, "sudi");
    assert_eq!(s.handle(Key::Space).candidates, ["sudi"]);
    assert_eq!(s.flush(), "sudi");

    for c in "sudi".chars() {
        s.handle(Key::Char(c));
    }
    assert!(s.handle(Key::Space).candidates.iter().any(|v| v == "寿司"));
}

#[test]
fn mapped_mixed_surfaces_use_the_first_kanji_and_check_the_whole_word() {
    let mut d = Dictionary::empty();
    for (key, surface, price) in [
        ("にせ", "仕様", 1),
        ("しよう", "API仕様", 5),
        ("えーぴーあいしよう", "API仕様", 3),
        ("しようk", "API仕様", 0),
        ("おちゃ", "お茶", 2),
        ("しるし", "💻𠮷印", 2),
        ("もじ", "ABC", 2),
    ] {
        d.insert(key, surface, price);
    }
    let path = std::env::temp_dir().join(format!("tsugu-mixed-surface-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    for selection in ["API仕様", "API仕様書", "仕様", "お茶", "💻𠮷印", "ABC"] {
        assert_eq!(mapped.reading_for(selection), d.reading_for(selection));
    }
    let mut s = Session::new(Engine::Standard, mapped);
    s.reconvert("API仕様");
    assert_eq!(s.reading(), "えーぴーあいしよう");
    s.reconvert("API仕様書");
    assert_eq!(s.reading(), "APIにせ書");
}

#[test]
fn iteration_marks_and_compatibility_ideographs_count_toward_coverage() {
    let mut d = Dictionary::empty();
    d.insert("じ", "時", 1);
    d.insert("ときどき", "時々", 100);
    d.insert("さん", "山", 1);
    d.insert("やまざき", "山﨑", 100);
    let mut s = Session::new(Engine::Standard, d);
    s.reconvert("山﨑さんと時々");
    assert_eq!(s.reading(), "やまざきさんとときどき");
    // An unknown mark is still copied literally, not expanded heuristically.
    s.reconvert("﨑と々");
    assert_eq!(s.reading(), "﨑と々");
    s.dictionary_mut().insert("さき", "﨑", 10);
    s.reconvert("﨑");
    assert_eq!(s.reading(), "さき");
}

#[test]
fn fallback_uses_a_dictionary_kana_prefix_without_consuming_literal_text() {
    let mut d = Dictionary::empty();
    for (reading, word, cost) in [
        ("きん", "金", 1),
        ("めし", "飯", 1),
        ("おかね", "お金", 200),
        ("ごはん", "ご飯", 200),
        ("まちがい", "お金", 0),
        ("りゃく", "APIお金", 0),
    ] {
        d.insert(reading, word, cost);
    }
    let path = std::env::temp_dir().join(format!("tsugu-kana-prefix-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    for dictionary in [d, mapped] {
        let mut s = Session::new(Engine::Standard, dictionary);
        s.reconvert("APIお金とご飯です");
        assert_eq!(s.reading(), "APIおかねとごはんです");
        s.reconvert("金と飯です");
        assert_eq!(s.reading(), "きんとめしです");
    }
}

#[test]
fn fallback_penalizes_dependent_suffixes_as_standalone_readings() {
    let mut d = Dictionary::empty();
    d.import_mozc("じ\t2\t2\t1\t次\nつぎ\t1\t1\t4\t次\nおそ\t2\t2\t2\t遅\nおくれ\t1\t1\t5\t遅れ");
    d.connect(0, 2, 10);
    let path = std::env::temp_dir().join(format!("tsugu-reading-cost-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    for dictionary in [d, mapped] {
        assert_eq!(dictionary.reading_for("次").as_deref(), Some("じ"));
        let mut s = Session::new(Engine::Standard, dictionary);
        s.reconvert("次のひとが遅れている");
        assert_eq!(s.reading(), "つぎのひとがおくれている");
    }
}

#[test]
fn a_verified_alternate_reading_can_restore_an_ambiguous_selection() {
    let mut d = Dictionary::empty();
    d.import_mozc("た\t2\t2\t1\t足\nあし\t1\t1\t4\t足\nあし\t1\t1\t2\t葦");
    d.connect(0, 2, 10);
    let mut s = Session::new(Engine::Standard, d);
    let out = s.reconvert("足します");
    assert_eq!(out.preedit, "足します");
    assert_eq!(s.reading(), "たします");
    assert_eq!(s.handle(Key::Right).preedit, "足します");
    assert_eq!(s.handle(Key::Escape).preedit, "たします");
    assert_eq!(s.handle(Key::Enter).commit, "たします");
}

#[test]
fn sparse_term_lookup_checks_entire_words_at_each_grapheme_start() {
    let mut d = Dictionary::empty();
    // Two four-byte characters share their first three bytes.
    d.insert("よし", "𠮷", 2);
    d.insert("よしだ", "𠮷田", 4);
    d.insert("おかね", "お金", 2);
    d.insert("おかし", "お菓子", 2);
    d.insert("かし", "菓子", 1);
    let mut s = Session::new(Engine::Standard, d);
    s.reconvert("𠮶と𠮷と𠮷田とお金とお菓子");
    assert_eq!(s.reading(), "𠮶とよしとよしだとおかねとおかし");
    s.reconvert("𠮷\u{e0100}と𠮷田");
    assert_eq!(s.reading(), "𠮷\u{e0100}とよしだ");
}

#[test]
fn recover_katakana_readings_only_when_the_dictionary_returns_the_selection() {
    let mut d = Dictionary::empty();
    d.insert("こーど", "コード", 0);
    d.insert("こーど", "高度", 5);
    d.insert("へんこう", "変更", 0);
    d.insert("はし", "橋", 0);
    d.insert("はし", "ハシ", 1);
    let mut s = Session::new(Engine::Standard, d);
    let out = s.reconvert("コード");
    assert_eq!(s.reading(), "こーど");
    assert_eq!(out.preedit, "コード");
    assert_eq!(s.handle(Key::Space).preedit, "高度");
    assert_eq!(s.handle(Key::Enter).commit, "高度");

    let out = s.reconvert("cargo/コード変更");
    assert_eq!(s.reading(), "cargo/こーどへんこう");
    assert_eq!(out.preedit, "cargo/コード変更");
    assert_eq!(s.handle(Key::Escape).preedit, "cargo/こーどへんこう");

    for text in ["ハシ", "ミトウロク", "コード\u{fe00}"] {
        assert_eq!(s.reconvert(text).preedit, text);
        assert_eq!(s.reading(), text);
        assert_eq!(s.handle(Key::Enter).commit, text);
    }
}

#[test]
fn a_verified_verb_ending_can_replace_a_noun_followed_by_literal_kana() {
    let mut d = Dictionary::empty();
    d.insert("しょ", "書", 0);
    d.insert("しょく", "食", 0);
    d.insert("かく", "書く", 50);
    let mut s = Session::new(Engine::Standard, d);
    let out = s.reconvert("書くので");
    assert_eq!(s.reading(), "かくので");
    assert_eq!(out.preedit, "書くので");
    assert_eq!(s.handle(Key::Right).preedit, "書くので");
    assert_eq!(s.handle(Key::Escape).preedit, "かくので");

    // A longer word cannot win here if forward conversion spells it differently.
    s.dictionary_mut().insert("かく", "核", 1);
    s.reconvert("書くので");
    assert_eq!(s.reading(), "しょくので");
}

#[test]
fn explicit_reading_wins_equal_cost_reconversion_after_profile_reload() {
    let dir = std::env::temp_dir().join(format!("tsugu-reading-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("dictionary.tsv"), "あす\t0\t0\t0\t明日\n").unwrap();
    let mut s = Session::new(Engine::Skk, Dictionary::from_profile(&dir).unwrap());
    for c in "Myounichi".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Space).preedit, "[みょうにち]");
    for c in "明日".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Enter).commit, "明日");
    let (key, word) = s.take_registration().unwrap();
    assert_eq!(s.reconvert("明日").preedit, "明日");
    assert_eq!(s.reading(), key);
    std::fs::write(
        dir.join("registered.tsv"),
        format!("{key}\t0\t0\t0\t{word}\n"),
    )
    .unwrap();
    let mut fresh = Session::new(Engine::Standard, Dictionary::from_profile(&dir).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(fresh.reconvert("明日").preedit, "明日");
    assert_eq!(fresh.reading(), key);
    fresh.reconvert("明日です");
    assert_eq!(fresh.reading(), "みょうにちです");
}

#[test]
fn repeated_readings_ignore_okuri_and_respect_lower_costs() {
    let dir = std::env::temp_dir().join(format!("tsugu-reread-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut base = Dictionary::empty();
    base.insert("あす", "明日", 0);
    base.write_to(std::fs::File::create_new(dir.join("dictionary.bin")).unwrap())
        .unwrap();
    for (last, expected) in [("あす", "あす"), ("みょうにち", "みょうにち")] {
        std::fs::write(
            dir.join("registered.tsv"),
            format!("あす\t0\t0\t0\t明日\nみょうにち\t0\t0\t0\t明日\n{last}\t0\t0\t0\t明日\nあすk\t0\t0\t0\t明日\n"),
        ).unwrap();
        let mut d = Dictionary::from_profile(&dir).unwrap();
        assert_eq!(d.reading_for("明日").as_deref(), Some(expected));
        d.compact();
        assert_eq!(d.reading_for("明日").as_deref(), Some(expected));
        d.insert("あした", "明日", -50);
        assert_eq!(d.reading_for("明日").as_deref(), Some("あした"));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exact_selected_homophone_remains_reachable_beyond_the_shortlist() {
    let mut d = Dictionary::empty();
    for i in 0..40 {
        d.insert("こう", &format!("候補{i:02}"), i);
    }
    let ranked = d.convert("こう", 16);
    assert_eq!(ranked.len(), 16);
    let mut s = Session::new(Engine::Standard, d);
    for i in [0, 14, 15, 16, 39] {
        let surface = format!("候補{i:02}");
        let out = s.reconvert(&surface);
        assert_eq!(s.reading(), "こう");
        assert_eq!(out.preedit, ranked[0]);
        assert_eq!(out.candidates[..15], ranked[..15]);
        assert_eq!(out.candidates.iter().filter(|v| **v == surface).count(), 1);
        let index = out.candidates.iter().position(|v| *v == surface).unwrap();
        assert!(index < 16);
        assert_eq!(s.handle(Key::Select(index)).commit, surface);
    }
    let plain = s.reconvert("こう");
    assert_eq!(plain.candidates[..16], ranked);
}

#[test]
fn one_registration_overrides_a_mapped_homograph_even_after_compaction() {
    let dir = std::env::temp_dir().join(format!("tsugu-mapped-reading-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut base = Dictionary::empty();
    base.insert("あす", "明日", 0);
    base.write_to(std::fs::File::create_new(dir.join("dictionary.bin")).unwrap())
        .unwrap();
    std::fs::write(dir.join("registered.tsv"), "みょうにち\t0\t0\t0\t明日\n").unwrap();
    let mut d = Dictionary::from_profile(&dir).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(d.reading_for("明日").as_deref(), Some("みょうにち"));
    d.compact();
    assert_eq!(d.reading_for("明日").as_deref(), Some("みょうにち"));
    let mut session = Session::new(Engine::Standard, d);
    session.reconvert("明日です");
    assert_eq!(session.reading(), "みょうにちです");
}

#[test]
fn a_later_homograph_import_does_not_erase_an_explicit_reading() {
    let dir = std::env::temp_dir().join(format!("tsugu-later-reading-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("registered.tsv");
    std::fs::write(
        &path,
        "みょうにち\t0\t0\t0\t明日\nきょう\t0\t0\t0\t今日\nさくじつ\t0\t0\t0\t昨日\n",
    )
    .unwrap();
    let mut d = Dictionary::empty().with_overlays(&dir);
    d.insert("あす", "明日", 0);
    d.insert("きのう", "昨日", 0);
    assert_eq!(d.reading_for("明日").as_deref(), Some("みょうにち"));
    d.compact();
    assert_eq!(d.reading_for("明日").as_deref(), Some("みょうにち"));
    // Loading a newer explicit choice on one clone keeps the shared
    // preferences for all other words and leaves the first clone alone.
    std::fs::write(path, "あす\t0\t0\t0\t明日\n").unwrap();
    let updated = d.clone().with_overlays(&dir);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(updated.reading_for("明日").as_deref(), Some("あす"));
    assert_eq!(updated.reading_for("昨日").as_deref(), Some("さくじつ"));
    assert_eq!(updated.reading_for("今日").as_deref(), Some("きょう"));
    assert_eq!(d.reading_for("明日").as_deref(), Some("みょうにち"));
}

#[test]
fn verified_alternate_recovers_both_the_loanword_and_verb_reading() {
    let mut d = Dictionary::empty();
    d.insert("こーど", "コード", 0);
    d.insert("こーど", "高度", 5);
    d.insert("しょ", "書", 0);
    d.insert("しょく", "食", 0);
    d.insert("かく", "書く", 50);
    let mut s = Session::new(Engine::Standard, d);
    let out = s.reconvert("コードを書くので");
    assert_eq!(out.preedit, "コードを書くので");
    assert_eq!(s.reading(), "こーどをかくので");
    assert_eq!(s.handle(Key::Escape).preedit, "こーどをかくので");
    // A second surface can be valid without being the first result.
    s.dictionary_mut().insert("はし", "橋", 0);
    s.dictionary_mut().insert("はし", "ハシ", 10);
    let out = s.reconvert("ハシを書くので");
    assert_eq!(out.preedit, "ハシを書くので");
    assert_eq!(s.reading(), "ハシをかくので");
    assert_eq!(s.handle(Key::Enter).commit, "ハシを書くので");
}

#[test]
fn subject_compounds_can_restore_an_ambiguous_verb_without_changing_exact_lookup() {
    let mut d = Dictionary::empty();
    for (reading, surface, cost) in [
        ("あめ", "雨", 1),
        ("あめふり", "雨降り", 1),
        ("ふ", "降", 100),
        ("ふり", "降り", 5),
        ("おり", "降り", 2),
        ("おりそう", "降りそう", 1),
        ("かぜ", "風", 1),
    ] {
        d.insert(reading, surface, cost);
    }
    let mut s = Session::new(Engine::Standard, d);
    // A compound on its own does not prove the verb's plain form.
    s.reconvert("雨が降りそうです");
    assert_eq!(s.reading(), "あめがおりそうです");
    s.dictionary_mut().insert("ふる", "降る", 2);
    assert_eq!(s.reconvert("雨が降りそうです").preedit, "雨が降りそうです");
    assert_eq!(s.reading(), "あめがふりそうです");
    assert_eq!(s.handle(Key::Escape).preedit, "あめがふりそうです");
    s.reconvert("降りそう");
    assert_eq!(s.reading(), "おりそう");
    s.reconvert("風が降りそうです");
    assert_eq!(s.reading(), "かぜがおりそうです");
    s.reconvert("雨を降りそうです");
    assert_eq!(s.reading(), "あめをおりそうです");

    let dir = std::env::temp_dir().join(format!("tsugu-verb-choice-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("registered.tsv"), "おりそう\t0\t0\t0\t降りそう\n").unwrap();
    let mut custom = Session::new(Engine::Standard, s.dictionary().clone().with_overlays(&dir));
    std::fs::remove_dir_all(dir).unwrap();
    custom.reconvert("雨が降りそうです");
    assert_eq!(custom.reading(), "あめがおりそうです");
    s.dictionary_mut().insert("こーど", "コード", 1);
    s.reconvert("コードに雨が降りそうです");
    assert_eq!(s.reading(), "こーどにあめがふりそうです");
    // Only a verified first spelling can supersede the original reading.
    s.dictionary_mut()
        .insert("あめがふりそうです", "別の表記", -100);
    s.reconvert("雨が降りそうです");
    assert_eq!(s.reading(), "あめがおりそうです");
}

#[test]
fn polite_verbs_do_not_duplicate_the_final_kana_of_a_noun() {
    let mut d = Dictionary::empty();
    d.insert("あし", "足", 1);
    d.insert("たし", "足し", 2);
    d.insert("むし", "無視", 1);
    d.insert("めも", "メモ", 1);
    let mut s = Session::new(Engine::Standard, d);
    s.reconvert("足します");
    assert_eq!(s.reading(), "あしします");
    s.dictionary_mut().insert("たす", "足す", 1);
    for suffix in ["ます", "ました", "ません", "ませんでした"] {
        let selection = format!("メモを足し{suffix}");
        assert_eq!(s.reconvert(&selection).preedit, selection);
        assert_eq!(s.reading(), format!("めもをたし{suffix}"));
        assert_eq!(s.handle(Key::Enter).commit, selection);
    }
    s.reconvert("無視します");
    assert_eq!(s.reading(), "むしします");

    let dir = std::env::temp_dir().join(format!("tsugu-polite-choice-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("registered.tsv"), "あし\t0\t0\t0\t足\n").unwrap();
    let mut custom = Session::new(Engine::Standard, s.dictionary().clone().with_overlays(&dir));
    std::fs::remove_dir_all(dir).unwrap();
    custom.reconvert("足します");
    assert_eq!(custom.reading(), "あしします");
    s.dictionary_mut().insert("たします", "別の表記", -100);
    s.reconvert("足します");
    assert_eq!(s.reading(), "あしします");
    s.dictionary_mut().insert("べつ", "足します", 1);
    s.reconvert("足します");
    assert_eq!(s.reading(), "べつ");
}

#[test]
fn mapped_ties_preserve_earlier_row_visits_without_overriding_local_readings() {
    let mut d = Dictionary::empty();
    d.insert("あ", "山", 10);
    d.insert("い", "山", 10);
    d.insert("い", "一", 1);
    d.insert("う", "海", 5);
    let path = std::env::temp_dir().join(format!("tsugu-reverse-ties-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(mapped.reading_for("山").as_deref(), Some("あ"));
    let mut s = Session::new(Engine::Standard, mapped);
    s.reconvert("海と山");
    assert_eq!(s.reading(), "うとあ");
    // 一 occurs before 山 in index order and shares a row with it.
    s.reconvert("一と山");
    assert_eq!(s.reading(), "いとい");
    s.dictionary_mut().insert("え", "山", 10);
    s.reconvert("一と山");
    assert_eq!(s.reading(), "いとえ");
}

#[test]
fn reverse_index_combines_distinct_continuations_and_checks_collisions() {
    let mut d = Dictionary::empty();
    for (reading, surface) in [
        ("やま", "山"),
        ("やまみち", "山道"),
        ("さんちょう", "山頂"),
        ("ごはん", "ご飯"),
        ("ごはんや", "ご飯屋"),
        ("よしまる", "𠮷丸"),
        ("よし", "𠮷"),
        ("いち", "山a"),
        ("に", "山\u{a0}"),
    ] {
        d.insert(reading, surface, 1);
    }
    let path = std::env::temp_dir().join(format!("tsugu-reverse-tags-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    for selection in [
        "山",
        "山a",
        "山\u{a0}",
        "山頂",
        "山道",
        "ご飯屋",
        "𠮷丸",
        "𠮷",
    ] {
        assert_eq!(mapped.reading_for(selection), d.reading_for(selection));
    }
    let mut s = Session::new(Engine::Standard, mapped);
    s.reconvert("山の山道と山頂");
    assert_eq!(s.reading(), "やまのやまみちとさんちょう");
    s.reconvert("ご飯とご飯屋の𠮷丸と𠮷");
    assert_eq!(s.reading(), "ごはんとごはんやのよしまるとよし");
}

#[test]
fn nasal_verb_stems_require_dictionary_support_and_the_original_first_spelling() {
    for (noun, word, stem, ending) in [("せん", "選", "えら", "ぶ"), ("さん", "産", "う", "む")]
    {
        let mut d = Dictionary::empty();
        d.insert(noun, word, 1);
        d.insert(&format!("{stem}ん"), &format!("{word}ん"), 2);
        let mut s = Session::new(Engine::Standard, d);
        let target = format!("{word}んだ");
        s.reconvert(&target);
        assert_eq!(s.reading(), format!("{noun}んだ"));
        s.dictionary_mut()
            .insert(&format!("{stem}{ending}"), &format!("{word}{ending}"), 1);
        for suffix in ["んだ", "んで", "んだあと"] {
            let selected = format!("{word}{suffix}");
            assert_eq!(s.reconvert(&selected).preedit, selected);
            assert_eq!(s.reading(), format!("{stem}{suffix}"));
            assert_eq!(s.handle(Key::Enter).commit, selected);
        }
        s.dictionary_mut()
            .insert(&format!("{stem}んだ"), "別の表記", -100);
        s.reconvert(&target);
        assert_eq!(s.reading(), format!("{noun}んだ"));
    }
}

#[test]
fn nasal_inflections_do_not_override_a_better_forward_candidate() {
    let mut d = Dictionary::empty();
    // A synthetic homograph for the inflected reading blocks the
    // alternate until a matching longer form restores the whole spelling.
    d.insert("しん", "死", 1);
    d.insert("しん", "死ん", 2);
    d.insert("しぬ", "死ぬ", 1);
    let mut s = Session::new(Engine::Standard, d);
    s.reconvert("死んでいる");
    assert_eq!(s.reading(), "しんんでいる");
    s.dictionary_mut().insert("しんで", "死んで", 3);
    assert_eq!(s.reconvert("死んでいる").preedit, "死んでいる");
    assert_eq!(s.reading(), "しんでいる");
}
