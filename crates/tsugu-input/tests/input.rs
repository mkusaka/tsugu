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
        ("macOSで😀", "macOSで😀"),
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
    assert_eq!(d.export_skk(), "あ /亜;annotation/阿/\nかk /書/[く/書/]/\n");
    let mut bytes = Vec::new();
    d.write_to(&mut bytes).unwrap();
    for i in 0..bytes.len() {
        assert!(Dictionary::read_from(&bytes[..i]).is_err())
    }
    assert_eq!(
        Dictionary::read_from(&bytes[..]).unwrap().export_skk(),
        d.export_skk_surfaces()
    );
}
#[test]
fn segments_and_cancel() {
    let mut s = Session::default();
    type_in(&mut s, "nihongo");
    assert_eq!(s.handle(Space).preedit, "日本語");
    assert_eq!(s.handle(Escape).preedit, "にほんご");
    s.handle(Space);
    let shrink = s.handle(Key::Shrink);
    assert_eq!(shrink.preedit, "日本語");
    assert_eq!(shrink.cursor_utf16, 2);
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
#[test]
fn lexical_boundaries_and_registration_overlay() {
    let mut d = Dictionary::default();
    let original = d.export_skk();
    let completions = d.predict("に", 10);
    d.compact();
    assert_eq!(original, d.export_skk());
    assert_eq!(completions, d.predict("に", 10));
    assert_eq!(
        d.segments("きょうにほん")
            .iter()
            .map(|s| s.reading.as_str())
            .collect::<Vec<_>>(),
        ["きょう", "にほん"]
    );
    let mut clone = d.clone();
    clone.insert("きょう", "強", 0);
    clone.insert("きょ", "居", 0);
    assert_eq!(clone.exact("きょう")[0].surface, "強");
    assert_eq!(d.exact("きょう")[0].surface, "今日");
    let with_delta = clone.export_skk();
    clone.compact();
    assert_eq!(with_delta, clone.export_skk());
    let mut s = Session::new(Engine::Standard, d);
    type_in(&mut s, "kyounihon");
    assert_eq!(s.handle(Space).preedit, "今日日本");
    assert_eq!(s.handle(Key::Right).cursor_utf16, 2);
    assert_eq!(s.reading(), "きょう");
    assert_eq!(s.handle(Space).preedit, "京日本");
    assert_eq!(s.handle(Key::Right).preedit, "京日本");
    assert_eq!(s.reading(), "にほん");
    assert_eq!(s.handle(Key::Left).preedit, "京日本");
    let out = s.handle(Key::CommitSegment);
    assert_eq!(out.commit, "京");
    assert_eq!(out.preedit, "にほん");
    s.handle(Space);
    let out = s
        .reorder_candidates(&["fake".into(), "二本".into()])
        .unwrap();
    assert_eq!(out.preedit, "二本");
    assert!(!out.candidates.contains(&"fake".into()));
    assert_eq!(s.flush(), "二本");
    assert!(s.reorder_candidates(&[]).is_none());
}

#[test]
fn long_unknown_path_drops_on_small_stack() {
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let d = Dictionary::empty();
            for len in [4095, 4096, 4097] {
                let text = "x".repeat(len);
                assert_eq!(d.convert(&text, 64), [text]);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn mapped_snapshot_survives_source_truncation() {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!("tsugu-snapshot-{}.bin", std::process::id()));
    let mut f = std::fs::File::create_new(&path).unwrap();
    let mut source = Dictionary::default();
    source.connect(1, 2, -42);
    source.write_to(&mut f).unwrap();
    let mut d = Dictionary::open(&path).unwrap();
    f.set_len(0).unwrap();
    assert!(Dictionary::open(&path).is_err());
    f.write_all(b"invalid").unwrap();
    assert!(Dictionary::open(&path).is_err());
    drop(f);
    std::fs::remove_file(path).unwrap();
    assert_eq!(d.reading_for("日本語").as_deref(), Some("にほんご"));
    assert_eq!(d.export_skk(), source.export_skk());
    assert_eq!(d.predict("き", 8), source.predict("き", 8));
    assert_eq!(d.convert("にほんご", 10), source.convert("にほんご", 10));
    let mut bytes = Vec::new();
    let mut cloned = Vec::new();
    d.write_to(&mut bytes).unwrap();
    source.write_to(&mut cloned).unwrap();
    assert_eq!(bytes, cloned);
    d.insert("きょう", "強", 0);
    d.insert("きょ", "居", 0);
    assert_eq!(d.exact("きょう")[0].surface, "強");
    assert_eq!(d.predict("きょ", 2), ["居", "強"]);
    d.compact();
    assert_eq!(d.predict("きょ", 2), ["居", "強"]);
}

#[test]
fn technical_readings_and_loaded_candidates() {
    let mut d = Dictionary::default();
    d.insert("Rust", "ラスト", 100);
    d.insert("serde_json", "セリデ", 100);
    let mut binary = Vec::new();
    d.write_to(&mut binary).unwrap();
    let d = Dictionary::read_from(binary.as_slice()).unwrap();
    let mut s = Session::new(Engine::Standard, d.clone());
    type_in(&mut s, "Rustのserde_jsonをかくにん");
    assert_eq!(s.handle(Space).preedit, "Rustのserde_jsonを確認");
    assert_eq!(d.convert("Rust", 2), ["Rust", "ラスト"]);
    assert_eq!(
        romanize("std::io::Resultとfoo.barとAPI"),
        "std::io::Resultとfoo.barとAPI"
    );
    assert_eq!(romanize("nihongo."), "にほんご。");
    assert_eq!(d.segments("Rustの")[0].reading, "Rust");
}

#[test]
fn incremental_matches_fresh_on_append_edit_delete_and_dictionary_change() {
    let mut d = Dictionary::default();
    let mut cache = ConversionCache::default();
    let text = "きょうにほんごにゅうりょくのてすと😀Rustのserde_json";
    let mut boundaries: Vec<_> = text.char_indices().map(|(i, _)| i).collect();
    boundaries.push(text.len());
    for &i in boundaries.iter().chain(boundaries.iter().rev()) {
        let input = &text[..i];
        assert_eq!(
            d.convert_cached(input, 16, &mut cache),
            d.convert(input, 16)
        );
    }
    for input in [
        "きょう",
        "きょか",
        "きょうと",
        "きょう",
        "きょう😀",
        "きょう😁",
        "きょう",
    ] {
        assert_eq!(d.convert_cached(input, 5, &mut cache), d.convert(input, 5));
    }
    d.insert("きょう", "強", 0);
    assert_eq!(d.convert_cached("きょう", 5, &mut cache)[0], "強");
    assert_eq!(d.convert_cached("きょう", 1, &mut cache), ["強"]);
    assert_eq!(
        d.convert_cached(&"a".repeat(513), 5, &mut cache),
        ["a".repeat(513)]
    );
}
#[test]
fn correction_is_optional_and_never_replaces_literal() {
    let mut s = Session::default();
    type_in(&mut s, "nihogno");
    let out = s.handle(Space);
    assert!(out.candidates.contains(&"日本語".to_owned()));
    assert_ne!(out.preedit, "日本語");
    s.handle(Escape);
    s.set_typo_correction(false);
    assert!(!s.handle(Space).candidates.contains(&"日本語".to_owned()));
    s.flush();
    s.set_typo_correction(true);
    type_in(&mut s, "RustApi");
    assert_eq!(s.handle(Space).candidates, ["RustApi"]);
    assert_eq!(s.flush(), "RustApi");
    assert_eq!(s.reconvert("日本語").preedit, "日本語");
    assert_eq!(s.reading(), "にほんご");
    assert_eq!(s.flush(), "日本語");
}
#[test]
fn dense_connections_are_directional_atomic_and_round_trip() {
    let mut d = Dictionary::empty();
    d.import_mozc("x\t0\t1\t1\tA\nx\t0\t2\t2\tB\ny\t2\t0\t0\tY");
    assert_eq!(d.convert("xy", 1), ["AY"]);
    let matrix = "3\n0\n0\n0\n0\n0\n20\n0\n0\n0";
    assert_eq!(d.import_mozc_connections(matrix).unwrap(), 3);
    for malformed in ["0", "65535", "2\n1", "1\n0\n0", "2\n0\n0\n0\nx"] {
        assert!(d.import_mozc_connections(malformed).is_err());
    }
    assert_eq!(d.convert("xy", 1), ["BY"]);
    let mut data = Vec::new();
    d.write_to(&mut data).unwrap();
    assert_eq!(
        Dictionary::read_from(&data[..]).unwrap().convert("xy", 1),
        ["BY"]
    );
    d.connect(1, 2, -1);
    assert_eq!(d.convert("xy", 1), ["AY"]);
}

#[test]
fn mapped_matrix_preserves_ranking_and_rejects_truncation() {
    let mut d = Dictionary::empty();
    d.import_mozc("x\t0\t1\t1\tA\nx\t0\t2\t2\tB\ny\t2\t0\t0\tY");
    assert_eq!(d.convert("xy", 1), ["AY"]);
    let matrix = "3\n0\n0\n0\n0\n0\n20\n0\n0\n0";
    d.import_mozc_connections(matrix).unwrap();
    let name = format!("tsugu-matrix-{}.bin", std::process::id());
    let path = std::env::temp_dir().join(name);
    let mut file = std::fs::File::create_new(&path).unwrap();
    d.write_to(&mut file).unwrap();
    let loaded = Dictionary::open(&path).unwrap();
    file.set_len(7 + 9 * 4 - 1).unwrap();
    let truncated = Dictionary::open(&path);
    drop(file);
    std::fs::remove_file(path).unwrap();
    assert!(truncated.is_err());
    assert_eq!(loaded.convert("xy", 1), ["BY"]);
}

#[test]
fn streamed_matrix_and_mapped_rows_round_trip_with_strict_validation() {
    let mut d = Dictionary::empty();
    d.import_mozc_connections("2\n0\n-1\n25\n8").unwrap();
    d.connect(1, 1, -18);
    d.insert("あ", "阿", 1);
    d.insert("あ", "亜", 2);
    d.insert("い", "位", 3);
    let mut bytes = vec![];
    d.write_to(&mut bytes).unwrap();
    let path = std::env::temp_dir().join(format!("tsugu-stream-{}.bin", std::process::id()));
    std::fs::File::create_new(&path).unwrap();
    for n in 0..bytes.len() {
        std::fs::write(&path, &bytes[..n]).unwrap();
        assert!(Dictionary::open(&path).is_err());
    }
    std::fs::write(&path, &bytes).unwrap();
    let loaded = Dictionary::open(&path).unwrap();
    let mut copy = vec![];
    loaded.write_to(&mut copy).unwrap();
    assert_eq!(copy, bytes);
    assert_eq!(loaded.reading_for("阿").as_deref(), Some("あ"));
    let mut corrupt = bytes.clone();
    let key = corrupt
        .windows(3)
        .rposition(|v| v == "あ".as_bytes())
        .unwrap();
    // Each repeated row still requires a valid surface and sorted cost.
    for offset in [key, key + "あ".len() + 2] {
        corrupt.copy_from_slice(&bytes);
        corrupt[offset] = 0xff;
        std::fs::write(&path, &corrupt).unwrap();
        assert!(Dictionary::open(&path).is_err());
    }
    corrupt.copy_from_slice(&bytes);
    corrupt[key - 6..key - 2].copy_from_slice(&0i32.to_le_bytes());
    std::fs::write(&path, &corrupt).unwrap();
    assert!(Dictionary::open(&path).is_err());
    bytes.push(0);
    std::fs::write(&path, bytes).unwrap();
    assert!(Dictionary::open(&path).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn nominal_compound_guides_the_matched_object_without_replacing_alternatives() {
    let mut d = Dictionary::empty();
    for (reading, surface, cost) in [
        ("みず", "水", 10),
        ("ちーむ", "チーム", 10),
        ("を", "を", 10),
        ("と", "と", 10),
        ("くむ", "組む", 1200),
        ("くむ", "汲む", 1500),
        ("くみ", "組み", 1200),
        ("くみ", "汲み", 1500),
        ("ます", "ます", 10),
    ] {
        d.insert(reading, surface, cost);
    }
    let mut cache = ConversionCache::default();
    assert_eq!(d.convert_cached("みずをくむ", 1, &mut cache), ["水を組む"]);
    d.insert("みずくみ", "水汲み", 2200);
    d.insert("みずくみ", "水組み", 2800);
    d.compact();
    assert_eq!(d.convert_cached("みずをくむ", 1, &mut cache), ["水を汲む"]);
    assert_eq!(d.convert("みずをくむ", 2), ["水を汲む", "水を組む"]);
    assert_eq!(d.segments("みずをくむ").last().unwrap().surface, "汲む");
    for (reading, expected) in [
        ("みずをくみます", "水を汲みます"),
        ("ちーむをくむ", "チームを組む"),
        ("みずとくむ", "水と組む"),
        ("くむ", "組む"),
    ] {
        assert_eq!(d.convert_cached(reading, 1, &mut cache), [expected]);
    }
    d.insert("くむ", "組む", 0);
    assert_eq!(d.convert("みずをくむ", 1), ["水を組む"]);
}

#[test]
fn compound_requires_exact_spellings_and_cannot_invent_a_verb() {
    let mut d = Dictionary::empty();
    d.import_skk("おんがく /音楽/\nを /を/\nきく /聞く/\nおんがくきき /音楽聴き/");
    assert_eq!(d.convert("おんがくをきく", 1), ["音楽を聞く"]);
    d.insert("きく", "聴く", 1300);
    assert_eq!(d.convert("おんがくをきく", 1), ["音楽を聴く"]);
    d.insert("おんがくきき", "異表記聴き", 0);
    assert_eq!(d.convert("おんがくをきく", 1), ["音楽を聞く"]);
}

#[test]
fn prefix_search_crosses_gaps_and_rechecks_overlays_after_cache_hits() {
    let mut d = Dictionary::empty();
    d.insert("みず", "水", 50);
    d.insert("みずうみ", "湖", 40);
    d.insert("うみ", "海", 100);
    let path = std::env::temp_dir().join(format!("tsugu-prefix-{}.bin", std::process::id()));
    d.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let mut compact = d.clone();
    compact.compact();
    for mut dict in [d, compact, mapped] {
        let mut cache = ConversionCache::default();
        let reading = "みずうみ";
        for n in [1, 1, 4, 4, 1] {
            assert_eq!(
                dict.convert_cached(reading, n, &mut cache),
                dict.convert(reading, n)
            );
        }
        dict.insert(reading, "湖面", 0);
        dict.insert("みずうみべ", "湖辺", 3);
        dict.insert("👩🏽‍💻にほん", "開発", 10);
        assert_eq!(dict.convert_cached(reading, 1, &mut cache), ["湖面"]);
        for text in ["みずうみべで", "👩🏽‍💻にほん", "うみへ", "みずう", "なし", ""]
        {
            let expected: Vec<_> = text
                .char_indices()
                .flat_map(|(i, c)| {
                    let prefix = &text[..i + c.len_utf8()];
                    dict.exact(prefix).iter().map(move |word| (prefix, word))
                })
                .collect();
            assert_eq!(dict.prefixes(text).collect::<Vec<_>>(), expected);
        }
    }
}

#[test]
fn overlapping_compounds_promote_only_existing_modifier_candidates() {
    let mut d = Dictionary::empty();
    d.import_skk("た /た/多/\nげんごしょり /言語処理/\nたげんご /多言語/");
    let mut cache = ConversionCache::default();
    let input = "たげんごしょり";
    // The overlapping word itself must be present.
    assert_eq!(d.convert_cached(input, 1, &mut cache), ["た言語処理"]);
    d.import_skk("げんご /言語/");
    assert_eq!(d.convert_cached(input, 1, &mut cache), ["多言語処理"]);
    assert_eq!(d.convert(input, 2), ["多言語処理", "た言語処理"]);
    assert_eq!(d.segments(input)[0].surface, "多");
    d.insert(input, "利用者の登録語", 0);
    assert_eq!(d.convert_cached(input, 1, &mut cache), ["利用者の登録語"]);
}

#[test]
fn overlapping_compounds_preserve_lexical_kana_prefixes() {
    let mut d = Dictionary::empty();
    d.import_skk(
        "ご /ご/御/\nとうろく /登録/\nごとうろく /御登録/ご登録/\nとうろくじょうほう /登録情報/",
    );
    assert_eq!(
        d.convert("ごとうろくじょうほう", 2),
        ["ご登録情報", "御登録情報"]
    );
}

#[test]
fn mapped_row_pages_are_shared_across_threads_and_preserve_tail() {
    let mut source = Dictionary::empty();
    for i in 0..65 {
        source.insert(&format!("key{i:02}"), &format!("word{i:02}"), 1);
    }
    source.insert("key32", "second", 2);
    let path = std::env::temp_dir().join(format!("tsugu-row-pages-{}.bin", std::process::id()));
    source
        .write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let loaded = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    std::thread::scope(|scope| {
        let readers = [31, 32, 63, 64].map(|first| {
            let dict = &loaded;
            scope.spawn(move || {
                for i in (0..65).map(|j| (j + first) % 65) {
                    assert_eq!(
                        dict.exact(&format!("key{i:02}"))[0].surface,
                        format!("word{i:02}")
                    );
                }
                dict.exact("key32")
            })
        });
        for reader in readers {
            assert!(std::ptr::eq(reader.join().unwrap(), loaded.exact("key32")));
        }
    });
    assert_eq!(loaded.exact("key32")[1].surface, "second");
    assert_eq!(loaded.reading_for("word64").as_deref(), Some("key64"));
}

#[test]
fn matrix_preserves_signed_costs_when_widening_after_first_chunk() {
    let mut bytes = b"TSGD\x02".to_vec();
    bytes.extend(65u16.to_le_bytes());
    for at in 0..65 * 65 {
        let value = match at {
            1 => i32::from(i16::MIN),
            2047 => i32::from(i16::MAX),
            2048 => i32::MIN,
            4224 => i32::MAX,
            _ => 0,
        };
        bytes.extend(value.to_le_bytes());
    }
    bytes.push(0);
    let loaded = Dictionary::read_from(&bytes[..]).unwrap();
    let mut copy = vec![];
    loaded.write_to(&mut copy).unwrap();
    assert_eq!(copy, bytes);
}

#[test]
fn longer_kana_prefix_vetoes_an_earlier_compound_hint() {
    let mut d = Dictionary::empty();
    for (key, surface, cost) in [
        ("ご", "ご", 1),
        ("ご", "御", 2),
        ("とうろく", "登録", 2),
        ("ごとうろく", "御登録", 10),
        ("とうろくじょうほうへんこう", "登録情報変更", 10),
    ] {
        d.insert(key, surface, cost);
    }
    let reading = "ごとうろくじょうほうへんこう";
    let mut cache = ConversionCache::default();
    assert_eq!(d.convert_cached(reading, 1, &mut cache), ["御登録情報変更"]);
    d.insert("ごとうろくじょうほう", "ご登録情報", 0);
    assert_eq!(d.convert_cached(reading, 1, &mut cache), ["ご登録情報変更"]);
    assert_eq!(d.convert(reading, 2), ["ご登録情報変更", "御登録情報変更"]);
    assert_eq!(d.segments(reading)[0].surface, "ご");
}

#[test]
fn unchanged_segment_boundaries_preserve_manual_selection() {
    for key in [Key::Left, Key::Right, Key::Extend, Key::Shrink] {
        let mut s = Session::default();
        type_in(&mut s, "ha");
        s.handle(Space);
        let selected = s.handle(Space);
        assert_eq!(selected.preedit, "葉");
        assert_eq!(s.handle(key), selected, "{key:?}");
        assert_eq!(s.handle(Enter).commit, "葉");
    }

    // Shrinking the first segment cannot alter a choice made in the second.
    let mut s = Session::default();
    type_in(&mut s, "hakyou");
    s.handle(Space);
    s.handle(Key::Left);
    assert_eq!(s.handle(Space).preedit, "は京");
    let first = s.handle(Key::Left);
    assert_eq!(s.handle(Key::Shrink), first);
    assert_eq!(s.handle(Enter).commit, "は京");
}

#[test]
fn skk_registration_edits_use_composer_boundaries_and_prompt_offset() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    type_in(&mut s, "KaKu");
    assert_eq!(type_in(&mut s, "ki😀kya"), "");
    let left = s.handle(Key::Left);
    assert!(left.handled);
    assert_eq!(left.preedit, "[かk]き😀きゃ");
    assert_eq!(left.cursor_utf16, 7);
    assert_eq!(s.handle(Key::Left).cursor_utf16, 5);
    assert_eq!(s.handle(Key::Delete).preedit, "[かk]ききゃ");
    type_in(&mut s, "ka");
    assert_eq!(s.handle(Key::Right).cursor_utf16, 8);
    assert_eq!(s.handle(Backspace).preedit, "[かk]きか");
    assert_eq!(s.handle(Enter).commit, "きかく");
    assert_eq!(s.take_registration(), Some(("かk".into(), "きか".into())));
    type_in(&mut s, "KaKu");
    assert_eq!(s.handle(Enter).commit, "きかく");
}

#[test]
fn skk_reading_remains_editable_after_lookup() {
    let mut s = Session::new(Engine::Skk, Dictionary::default());
    type_in(&mut s, "Ni😀hon");
    assert_eq!(s.handle(Space).preedit, "[に😀ほん]");
    assert_eq!(s.handle(Escape).preedit, "▽に😀ほn");
    for cursor in [5, 4, 2] {
        let out = s.handle(Key::Left);
        assert!(out.handled);
        assert_eq!(out.cursor_utf16, cursor);
    }
    assert_eq!(s.handle(Key::Delete).preedit, "▽にほn");
    assert_eq!(s.handle(Space).preedit, "▼日本");
    assert_eq!(s.handle(Escape).cursor_utf16, 2);
    assert_eq!(s.handle(Key::Right).cursor_utf16, 3);
    assert_eq!(s.handle(Space).preedit, "▼日本");
    assert_eq!(s.handle(Enter).commit, "日本");
}

#[test]
fn correction_offers_adjacent_key_substitutions_without_auto_commit() {
    for (raw, surface) in [
        ("nihonfo", "日本語"),
        ("nihonho", "日本語"),
        ("sudi", "寿司"),
        ("toulyou", "東京"),
        ("kanhi", "漢字"),
    ] {
        let mut s = Session::default();
        type_in(&mut s, raw);
        let out = s.handle(Space);
        assert_ne!(out.preedit, surface);
        let index = out
            .candidates
            .iter()
            .position(|c| c == surface)
            .unwrap_or_else(|| panic!("{raw}: {:?}", out.candidates));
        assert_eq!(s.handle(Key::Select(index)).commit, surface);
        s.set_typo_correction(false);
        type_in(&mut s, raw);
        assert!(!s.handle(Space).candidates.iter().any(|c| c == surface));
    }
}

#[test]
fn a_subject_needs_an_attested_compound_to_bias_the_predicate() {
    let mut d = Dictionary::empty();
    for (key, surface, cost) in [
        ("なみ", "波", 50),
        ("かれ", "彼", 50),
        ("が", "が", 50),
        ("も", "も", 50),
        ("うつ", "撃つ", 900),
        ("うつ", "打つ", 1200),
        ("うち", "撃ち", 900),
        ("うち", "打ち", 1200),
        ("ます", "ます", 50),
    ] {
        d.insert(key, surface, cost);
    }
    let mut cache = ConversionCache::default();
    assert_eq!(d.convert_cached("なみがうつ", 1, &mut cache), ["波が撃つ"]);
    d.insert("なみうち", "波打ち", 2300);
    assert_eq!(d.convert_cached("なみがうつ", 1, &mut cache), ["波が打つ"]);
    assert_eq!(
        d.convert_cached("なみがうちます", 2, &mut cache),
        ["波が打ちます", "波が撃ちます"]
    );
    assert_eq!(
        d.convert_cached("かれがうちます", 1, &mut cache),
        ["彼が撃ちます"]
    );
    assert_eq!(d.convert("なみもうつ", 1), ["波も撃つ"]);
    let mut session = Session::new(Default::default(), d.clone());
    for c in "namigautu".chars() {
        session.handle(Key::Char(c));
    }
    assert_eq!(session.handle(Key::Space).preedit, "波が打つ");
    assert_eq!(session.handle(Key::Left).preedit, "波が打つ");
    assert_eq!(session.handle(Key::Enter).commit, "波が打つ");
    d.insert("うつ", "撃つ", 0);
    assert_eq!(d.convert("なみがうつ", 1), ["波が撃つ"]);
}

#[test]
fn entering_segment_mode_tracks_the_selected_path() {
    for direction in [Key::Right, Key::Left] {
        let mut s = Session::default();
        type_in(&mut s, "nihonkyou");
        assert_eq!(s.handle(Space).preedit, "日本今日");
        assert_eq!(s.handle(Key::Down).preedit, "二本今日");
        assert_eq!(s.handle(direction).preedit, "二本今日");
        assert_eq!(s.handle(Enter).commit, "二本今日");
    }
    let mut s = Session::default();
    type_in(&mut s, "nihonkyou");
    s.handle(Space);
    s.reorder_candidates(&["二本今日".to_owned()]).unwrap();
    assert_eq!(s.handle(Key::Right).preedit, "二本今日");
    let partial = s.handle(Key::CommitSegment);
    assert_eq!(partial.commit, "二本");
    assert_eq!(partial.preedit, "きょう");

    s.flush();
    type_in(&mut s, "nihonkyou");
    s.handle(Space);
    s.offer_candidate("にほんきょう", "別の表記").unwrap();
    assert_eq!(s.handle(Key::Up).preedit, "別の表記");
    assert_eq!(s.handle(Key::Left).preedit, "別の表記");
    assert_eq!(s.handle(Enter).commit, "別の表記");
}

#[test]
fn skk_mid_reading_inserts_before_the_next_roman_unit() {
    for spelling in ["ka", "Ka", "kA"] {
        let mut s = Session::new(Engine::Skk, Dictionary::empty());
        s.dictionary_mut().import_skk("かよう /火曜/");
        type_in(&mut s, "You");
        s.handle(Key::Left);
        s.handle(Key::Left);
        assert_eq!(type_in(&mut s, spelling), "");
        let next = s.handle(Key::Right);
        assert_eq!(next.preedit, "▽かよう", "{spelling}");
        assert_eq!(next.cursor_utf16, 3);
        assert_eq!(s.handle(Space).preedit, "▼火曜");
        assert_eq!(s.handle(Enter).commit, "火曜");
    }
}

#[test]
fn skk_mid_registration_inserts_before_the_next_roman_unit() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    type_in(&mut s, "Tsugu");
    assert_eq!(s.handle(Space).preedit, "[つぐ]");
    type_in(&mut s, "yo");
    s.handle(Key::Left);
    let pending = s.handle(Char('k'));
    assert_eq!(pending.preedit, "[つぐ]kよ");
    assert_eq!(pending.cursor_utf16, 5);
    assert_eq!(s.handle(Char('a')).preedit, "[つぐ]かよ");
    assert_eq!(s.handle(Enter).commit, "かよ");
    assert_eq!(s.take_registration(), Some(("つぐ".into(), "かよ".into())));
}

#[test]
fn resizing_an_earlier_segment_preserves_the_unchanged_suffix() {
    for (raw, initial, resized) in [
        ("nihonkyou", "日本京", "にほん京"),
        ("nihonhakyou", "日本は京", "日本は京"),
        ("nihonkyoukyou", "日本今日京", "日本きょう京"),
    ] {
        let mut s = Session::default();
        type_in(&mut s, raw);
        s.handle(Space);
        s.handle(Key::Left);
        assert_eq!(s.handle(Key::Down).preedit, initial);
        s.handle(Key::Right);
        assert_eq!(s.reading(), "にほん");
        let (change, undo) = if raw == "nihonkyou" {
            (Key::Shrink, Key::Extend)
        } else {
            (Key::Extend, Key::Shrink)
        };
        assert_eq!(s.handle(change).preedit, resized);
        assert_eq!(s.handle(undo).preedit, initial);
        let last = s.handle(Key::Left);
        assert_eq!(s.reading(), "きょう");
        assert_eq!(last.candidates[last.selected], "京");
        assert_eq!(s.handle(Enter).commit, initial);
    }
}

#[test]
fn voiced_compound_verbs_require_an_independent_unvoiced_form() {
    let mut d = Dictionary::empty();
    for (key, word, cost) in [
        ("め", "目", 20),
        ("ちゃ", "茶", 20),
        ("が", "が", 20),
        ("さめ", "冷め", 900),
        ("さめ", "覚め", 1100),
        ("さめる", "冷める", 850),
        ("めざめる", "目覚める", 1400),
        ("た", "た", 20),
    ] {
        d.insert(key, word, cost);
    }
    let mut cache = ConversionCache::default();
    assert_eq!(
        d.convert_cached("めがさめた", 1, &mut cache),
        ["目が冷めた"]
    );
    d.insert("さめる", "覚める", 1050);
    assert_eq!(
        d.convert_cached("めがさめた", 1, &mut cache),
        ["目が覚めた"]
    );
    assert_eq!(d.convert("めがさめた", 2), ["目が覚めた", "目が冷めた"]);
    assert_eq!(d.convert("ちゃがさめた", 1), ["茶が冷めた"]);
    assert_eq!(d.segments("めがさめた")[2].surface, "覚め");
}

#[test]
fn segmented_typos_keep_the_dictionary_panel_first() {
    let mut d = Dictionary::empty();
    d.insert("にほんご", "日本語", 1);
    d.insert("お", "尾", 1);
    d.insert("んひ", "先", 1);
    d.insert("おんご", "後", 1);
    d.insert("あ", "亜", 1);
    for raw in ["nihongoo", "nhiongo"] {
        let mut s = Session::new(Engine::Standard, d.clone());
        s.set_typo_correction(false);
        type_in(&mut s, raw);
        let base = s.handle(Space);
        s.flush();
        s.set_typo_correction(true);
        type_in(&mut s, raw);
        let corrected = s.handle(Space);
        assert_eq!(corrected.preedit, base.preedit);
        assert!(corrected.candidates.starts_with(&base.candidates));
        assert_eq!(corrected.candidates.last().unwrap(), "日本語");
        assert_eq!(s.handle(Key::Up).preedit, "日本語");
        assert_eq!(s.handle(Enter).commit, "日本語");
    }

    d.insert("にほんごお", "公認", 0);
    for raw in ["anihongo", "nihongoo"] {
        let mut s = Session::new(Engine::Standard, d.clone());
        type_in(&mut s, raw);
        assert!(!s
            .handle(Space)
            .candidates
            .iter()
            .any(|word| word == "日本語"));
    }
}

#[test]
fn missing_vowels_get_a_trial_after_early_dictionary_hits() {
    let mut d = Dictionary::empty();
    d.insert("にほん", "日本", 1);
    d.insert("にほん", "にほん", 9);
    d.insert("にほんが", "日本画", 8);
    d.insert("にほんご", "日本語", 2);
    d.insert("しと", "使徒", 1);
    d.insert("しと", "志登", 9);
    d.insert("しご", "死後", 8);
    d.insert("しごと", "仕事", 2);

    for (raw, first, target) in [("nihong", "日本", "日本語"), ("shigto", "使徒", "仕事")]
    {
        let mut c = Composer::default();
        c.replace(raw);
        let suggestions = c.corrections(&d);
        assert_eq!(suggestions[0], first);
        assert!(suggestions.iter().any(|s| s == target), "{suggestions:?}");
        assert!(suggestions.len() <= 3);
        assert_eq!(c.raw(), raw);
    }
}

#[test]
fn resizing_preserves_an_aligned_choice_before_a_resegmented_tail() {
    let mut s = Session::default();
    type_in(&mut s, "nihonkyounihon");
    assert_eq!(s.handle(Space).preedit, "日本今日日本");
    s.handle(Key::Right);
    s.handle(Key::Right);
    assert_eq!(s.handle(Key::Down).preedit, "日本京日本");
    s.handle(Key::Right);
    assert_eq!(s.handle(Key::Shrink).preedit, "日本京にほん");
    s.handle(Key::Left);
    s.handle(Key::Left);
    assert_eq!(s.reading(), "にほん");
    let changed = s.handle(Key::Shrink);
    assert_eq!(changed.preedit, "にほん京日本");
    assert!(changed.commit.is_empty());
    assert_eq!(s.handle(Key::Extend).preedit, "日本京日本");
    assert_eq!(s.handle(Key::Right).preedit, "日本京日本");
    assert_eq!(s.reading(), "きょう");
    assert_eq!(s.handle(Enter).commit, "日本京日本");
}

#[test]
fn repeated_segments_keep_the_choice_on_its_original_range_after_resizing() {
    for (steps, expected) in [(1, "京今日"), (2, "今日京")] {
        let mut s = Session::default();
        type_in(&mut s, "nihonkyoukyounihon");
        assert_eq!(s.handle(Space).preedit, "日本今日今日日本");
        s.handle(Key::Right);
        for _ in 0..steps {
            s.handle(Key::Right);
        }
        assert_eq!(s.handle(Key::Down).preedit, format!("日本{expected}日本"));
        for _ in steps..3 {
            s.handle(Key::Right);
        }
        assert_eq!(
            s.handle(Key::Shrink).preedit,
            format!("日本{expected}にほん")
        );
        for _ in 0..3 {
            s.handle(Key::Left);
        }
        assert_eq!(
            s.handle(Key::Shrink).preedit,
            format!("にほん{expected}日本")
        );
        assert_eq!(s.handle(Key::Extend).preedit, format!("日本{expected}日本"));
        for _ in 0..2 {
            s.handle(Key::Right);
        }
        let partial = s.handle(Key::CommitSegment);
        assert_eq!(partial.commit, format!("日本{expected}"));
        assert_eq!(partial.preedit, "にほん");
        assert_eq!(s.handle(Enter).commit, "にほん");
    }
}

#[test]
fn manually_returning_to_the_first_choice_keeps_its_path_after_a_dictionary_edit() {
    for direction in [Key::Left, Key::Right] {
        let mut s = Session::default();
        type_in(&mut s, "nihonkyou");
        let before = s.handle(Space);
        assert_ne!(s.handle(Key::Down).preedit, before.preedit);
        assert_eq!(s.handle(Key::Up), before);
        s.dictionary_mut().insert("きょう", "京", -100);
        let after = s.handle(direction);
        assert!(after.commit.is_empty());
        assert_eq!(after.preedit, before.preedit);
        assert_eq!(
            s.reading(),
            if direction == Key::Left {
                "きょう"
            } else {
                "にほん"
            }
        );
        assert_eq!(s.handle(Enter).commit, before.preedit);
    }
}

#[test]
fn alternating_focus_restores_each_occurrence_and_its_current_selection() {
    let mut s = Session::default();
    type_in(&mut s, "kyoukyounihon");
    assert_eq!(s.handle(Space).preedit, "今日今日日本");
    s.handle(Key::Right);
    let first = s.handle(Key::Down);
    assert_eq!(first.preedit, "京今日日本");
    let second = s.handle(Key::Right);
    assert_eq!(second.preedit, first.preedit);
    assert_ne!(second.selected, first.selected);
    for _ in 0..4 {
        assert_eq!(s.handle(Key::Left), first);
        assert_eq!(s.handle(Key::Right), second);
    }
    let changed = s.handle(Key::Down);
    assert_eq!(changed.preedit, "京京日本");
    s.handle(Key::Left);
    assert_eq!(s.handle(Key::Right), changed);
    let partial = s.handle(Key::CommitSegment);
    assert_eq!(partial.commit, "京京");
    assert_eq!(partial.preedit, "にほん");
    assert_eq!(s.handle(Space).preedit, "日本");
    assert_eq!(s.handle(Enter).commit, "日本");
}

#[test]
fn focus_rebuilds_after_dictionary_or_boundary_changes() {
    let mut s = Session::default();
    type_in(&mut s, "nihonkyou");
    s.handle(Space);
    s.handle(Key::Right);
    s.handle(Key::Right);
    s.dictionary_mut().insert("にほん", "新候補", -100);
    s.dictionary_mut().insert("きょう", "別候補", -100);
    let first = s.handle(Key::Left);
    assert_eq!(first.candidates[0], "新候補");
    assert_eq!(first.preedit, "日本今日");
    let second = s.handle(Key::Right);
    assert_eq!(second.candidates[0], "別候補");
    assert_eq!(second.preedit, "日本今日");
    s.handle(Key::Left);
    s.handle(Key::Shrink);
    let next = s.handle(Key::Right);
    assert_ne!(s.reading(), "きょう");
    assert!(!next.candidates.contains(&"別候補".to_owned()));
    s.handle(Key::Escape);
    s.handle(Key::Escape);
    type_in(&mut s, "kyounihon");
    s.handle(Space);
    assert_eq!(s.handle(Key::Right).candidates[0], "別候補");
    assert_eq!(s.handle(Key::Right).candidates[0], "新候補");
}
