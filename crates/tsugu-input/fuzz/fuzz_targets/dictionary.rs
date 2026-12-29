#![no_main]
use libfuzzer_sys::fuzz_target;
use tsugu_input::Dictionary;
fuzz_target!(|data: &[u8]| {
    if data.len() > 16384 {
        return;
    }
    let mut d = Dictionary::read_from(data).unwrap_or_else(|_| Dictionary::empty());
    if let Ok(text) = std::str::from_utf8(data) {
        d.import_skk(text);
        d.import_mozc(text);
    }
    let mut bytes = Vec::new();
    d.write_to(&mut bytes).unwrap();
    let loaded = Dictionary::read_from(bytes.as_slice()).unwrap();
    assert_eq!(loaded.export_skk(), d.export_skk_surfaces());
});
