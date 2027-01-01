use tsugu_input::Dictionary;

#[test]
fn genitive_uses_only_attested_compounds_with_the_same_spelling() {
    let mut d = Dictionary::empty();
    for (key, word, cost) in [
        ("よさん", "予算", 20),
        ("の", "の", 10),
        ("を", "を", 10),
        ("へんせい", "変性", 90),
        ("へんせい", "編成", 120),
        ("へんせい", "偏性", 175),
        ("をみる", "を見る", 10),
    ] {
        d.insert(key, word, cost);
    }
    let mut cache = Default::default();
    let text = "よさんのへんせい";
    assert_eq!(d.convert_cached(text, 2, &mut cache)[0], "予算の変性");
    d.insert("よさんへんせい", "予算編成", 50);
    assert_eq!(
        d.convert_cached(text, 2, &mut cache),
        ["予算の編成", "予算の変性"]
    );
    assert_eq!(d.convert(text, 1), ["予算の編成"]);
    assert_eq!(d.convert("よさんをへんせい", 1), ["予算を変性"]);
    assert_eq!(
        d.convert_cached("よさんのへんせいをみる", 1, &mut cache),
        ["予算の編成を見る"]
    );
    d.insert("よさんへんせい", "余算編成", 30);
    assert_eq!(d.convert(text, 1), ["予算の変性"]);
}
