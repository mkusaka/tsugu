use tsugu_input::Dictionary;

#[test]
fn only_promote_half_after_an_attested_counted_unit() {
    let mut d = Dictionary::empty();
    for (r, s, cost) in [
        ("ご", "5", 1),
        ("ねん", "年", 2),
        ("はん", "版", 90),
        ("はん", "半", 105),
        ("ばん", "版", 100),
        ("の", "の", 1),
    ] {
        d.insert(r, s, cost);
    }
    let mut cache = Default::default();
    let key = "ごねんはん";
    assert_eq!(d.convert_cached(key, 1, &mut cache), ["5年版"]);
    d.insert("ねんはん", "年半", 500);
    for (reading, expected) in [
        (key, "5年半"),
        ("ごねんはんの", "5年半の"),
        ("ごねんばん", "5年版"),
        ("ねんはん", "年版"),
        ("はん", "版"),
    ] {
        assert_eq!(d.convert_cached(reading, 1, &mut cache), [expected]);
    }
    d.insert(key, "五年半", 85);
    assert_eq!(d.convert_cached(key, 1, &mut cache), ["五年半"]);
}
