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
