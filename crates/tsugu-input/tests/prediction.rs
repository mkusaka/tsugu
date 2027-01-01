use tsugu_input::{Dictionary, Engine, Key, Session};

#[test]
fn prediction_limits_unique_surfaces_without_discarding_pos_edges() {
    let mut base = Dictionary::empty();
    base.import_mozc("にほん\t1\t1\t1\t日本\nにほん\t2\t2\t2\t日本\nにほん\t3\t3\t3\t二本\nにほんご\t4\t4\t1\t日本語\nにほんこく\t5\t5\t1\t日本\nにほんし\t6\t6\t1\t日本史");
    let path = std::env::temp_dir().join(format!("tsugu-predict-{}.bin", std::process::id()));
    base.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mapped = Dictionary::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut compact = base.clone();
    compact.compact();
    for mut d in [base, compact, mapped] {
        assert_eq!(d.exact("にほん").len(), 3);
        assert!(d.predict("に", 0).is_empty());
        assert_eq!(d.predict("に", 3), ["日本", "二本", "日本語"]);
        assert_eq!(
            d.predict("に", usize::MAX),
            ["日本", "二本", "日本語", "日本史"]
        );
        d.insert("にほん", "日本語", 0);
        assert_eq!(d.predict("に", 4), ["日本語", "日本", "二本", "日本史"]);
        let mut s = Session::new(Engine::Standard, d);
        s.handle(Key::Char('に'));
        let out = s.handle(Key::Tab);
        assert_eq!(
            out.candidates,
            ["日本語", "日本", "二本", "日本史", "に", "ニ"]
        );
        assert_eq!(s.handle(Key::Tab).preedit, "日本");
        assert_eq!(s.handle(Key::Tab).preedit, "二本");
        assert_eq!(s.handle(Key::Enter).commit, "二本");
    }
}

#[test]
fn conversion_deduplicates_in_cost_order_across_panel_sizes() {
    let mut d = Dictionary::empty();
    // Each surface has two right contexts. The same prefix can also be
    // reached by both a literal and a lexical edge.
    let expected: Vec<_> = (0..64).map(|i| format!("💻候補{i}")).collect();
    for i in (0..64).rev() {
        for id in [i, i + 64] {
            d.import_mozc(&format!("こうほ\t0\t{id}\t{i}\t候補{i}"));
        }
    }
    d.insert("💻", "💻", 10);
    let mut cache = tsugu_input::ConversionCache::default();
    for limit in [0, 1, 8, 16, 17, 64, usize::MAX, 16, 8] {
        let count = limit.min(64);
        assert_eq!(d.convert_cached("こうほ", limit, &mut cache).len(), count);
        assert_eq!(
            d.convert_cached("💻こうほ", limit, &mut cache),
            expected[..count]
        );
    }
}

#[test]
fn large_mapped_search_preserves_kana_gaps_prefixes_and_overlays() {
    let mut base = Dictionary::empty();
    // Push the encoded lexicon past 1 MiB without populating thousands
    // of irrelevant rows or relying on a downloaded dictionary.
    for n in 0..18 {
        base.insert("fill", &format!("{n}{}", "x".repeat(60_000)), n);
    }
    let samples = [
        "A",
        "ぁ",
        "ぁ0",
        "ぁぁ",
        "ぁゖ",
        "ぁ゙",
        "かきく",
        "かな",
        "が",
        "ゖ",
        "ゖゖ",
        "ゖ語",
        "ゝ",
        "ア",
        "𠮷",
        "🦀",
    ];
    for key in samples {
        base.insert(key, key, 10);
    }
    let path = std::env::temp_dir().join(format!("tsugu-range-{}.bin", std::process::id()));
    base.write_to(std::fs::File::create_new(&path).unwrap())
        .unwrap();
    let mut loaded = Dictionary::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    for d in [&mut base, &mut loaded] {
        d.insert("かな", "仮名", 1);
        d.insert("かきけ", "追", 5);
    }
    for query in samples.into_iter().chain([
        "",
        "0",
        "あ",
        "か",
        "かき",
        "かきけ",
        "かきこ",
        "がぎ",
        "ん",
        "ゖー",
        "゙",
        "漢",
        "🦀か",
    ]) {
        assert_eq!(loaded.exact(query), base.exact(query), "{query}");
        assert_eq!(loaded.predict(query, 4), base.predict(query, 4), "{query}");
        assert_eq!(
            loaded.prefixes(query).collect::<Vec<_>>(),
            base.prefixes(query).collect::<Vec<_>>(),
            "{query}"
        );
    }
}
