#![no_main]
use libfuzzer_sys::fuzz_target;
use tsugu_input::Dictionary;

// Each NUL separates two snapshots of the same composition. Never assume
// that an edit preserves the previous grapheme or identifier boundary.
fuzz_target!(|data: &[u8]| {
    if data.len() > 1024 {
        return;
    }
    let mut d = Dictionary::default();
    for (key, value, cost) in [
        ("ほん", "本", 1),
        ("を", "を", 1),
        ("かう", "買う", 70),
        ("かい", "買い", 90),
        ("かいたい", "解体", 60),
        ("たい", "たい", 1),
        ("する", "する", 1),
    ] {
        d.insert(key, value, cost);
    }
    let mut cache = Default::default();
    let mut current = String::new();
    for bytes in data.split(|&b| b == 0).take(8) {
        let snapshot = String::from_utf8_lossy(bytes);
        // Include edits inside a scalar sequence and a clipped dictionary
        // key even if the corpus contains just one snapshot.
        let cut = snapshot.char_indices().next_back().map_or(0, |(i, _)| i);
        for text in [snapshot.as_ref(), &snapshot[..cut], snapshot.as_ref()] {
            let actual = d.convert_cached(text, 4, &mut cache);
            assert_eq!(actual, d.convert(text, 4));
        }
        current = snapshot.into_owned();
    }
    d.insert(&current, "個人登録", -5000);
    assert_eq!(
        d.convert_cached(&current, 4, &mut cache),
        d.convert(&current, 4)
    );
});
