use tsugu_input::Dictionary;

#[test]
fn object_and_attested_stem_disambiguate_final_auxiliaries_only() {
    let mut d = Dictionary::empty();
    for (key, surface, price) in [
        ("ほん", "本", 1),
        ("を", "を", 1),
        ("かい", "買い", 90),
        ("たい", "たい", 1),
        ("かいたい", "解体", 60),
        ("する", "する", 1),
        ("そう", "そう", 1),
        ("だ", "だ", 1),
        ("かいそう", "階層", 60),
    ] {
        d.insert(key, surface, price);
    }
    assert_eq!(d.convert("ほんをかいたい", 1)[0], "本を解体");
    d.insert("かう", "買う", 70);
    let mut cache = Default::default();
    for (keys, target) in [
        ("ほんをかいたい", "本を買いたい"),
        ("ほんをかいたいする", "本を解体する"),
        ("ほんをかいたい", "本を買いたい"),
        ("ほんをかいそうだ", "本を買いそうだ"),
        ("ほんをかいそう", "本を階層"),
        ("かいたい", "解体"),
    ] {
        let choices = d.convert_cached(keys, 8, &mut cache);
        assert_eq!(choices, d.convert(keys, 8));
        assert_eq!(choices[0], target);
        assert_eq!(d.convert(keys, 1)[0], target);
    }
    d.insert("かいたい", "解体", 0);
    assert_eq!(d.convert("ほんをかいたい", 1)[0], "本を解体");
}
