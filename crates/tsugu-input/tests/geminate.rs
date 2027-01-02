use tsugu_input::Dictionary;

#[test]
fn past_and_te_forms_need_a_matching_compound_and_a_real_verb() {
    let mut d = Dictionary::empty();
    for (r, s, cost) in [
        ("て", "手", 1),
        ("はた", "旗", 10),
        ("はたふり", "旗振り", 110),
        ("あめ", "雨", 10),
        ("が", "が", 1),
        ("を", "を", 1),
        ("た", "た", 2),
        ("ふっ", "降っ", 90),
        ("ふっ", "振っ", 105),
        ("ふり", "振り", 90),
        ("ふり", "降り", 100),
        ("ふる", "降る", 90),
        ("てぶり", "手振り", 210),
        ("あめふり", "雨降り", 200),
    ] {
        d.insert(r, s, cost);
    }
    let mut cache = Default::default();
    let text = "てをふった";
    assert_eq!(d.convert_cached(text, 1, &mut cache), ["手を降った"]);
    d.insert("ふる", "振る", 105);
    assert_eq!(d.convert_cached(text, 1, &mut cache), ["手を振った"]);
    assert_eq!(d.convert("あめがふった", 1), ["雨が降った"]);
    assert_eq!(d.convert("ふった", 1), ["降った"]);
    assert_eq!(d.convert("てのふった", 1), ["手の降った"]);
    // Conflicting direct and voiced compounds must not promote either.
    d.insert("てふり", "手降り", 15);
    assert_eq!(
        d.convert_cached(text, 2, &mut cache),
        ["手を降った", "手を振った"]
    );
    d.insert("て", "て", 0);
    assert_eq!(d.convert("はたをふって", 1), ["旗を振って"]);
    d.insert("はたふり", "別振り", 20);
    assert_eq!(d.convert("はたをふって", 1), ["旗を降って"]);
}

#[test]
fn voiced_nominal_needs_both_unvoiced_verb_forms() {
    let mut d = Dictionary::empty();
    for (r, s, c) in [
        ("て", "手", 1),
        ("を", "を", 1),
        ("てぶり", "手振り", 150),
        ("ふる", "降る", 90),
        ("ふる", "振る", 105),
        ("ふり", "降り", 90),
    ] {
        d.insert(r, s, c);
    }
    assert_eq!(d.convert("てをふる", 1), ["手を降る"]);
    d.insert("ふり", "振り", 105);
    assert_eq!(d.convert("てをふる", 1), ["手を振る"]);
    assert_eq!(d.convert("てをふり", 1), ["手を振り"]);
    assert_eq!(d.convert("ふる", 1), ["降る"]);
    d.insert("てふり", "手降り", 1);
    assert_eq!(d.convert("てをふる", 1), ["手を降る"]);
}
