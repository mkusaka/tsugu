//! Isolate Kani-specific instrumentation from the production dependency graph.
#[cfg(kani)]
mod proofs {
    use tsugu_input::{byte_to_utf16, utf16_to_byte};

    // One concrete width pattern per harness bounds peak solver memory.
    #[inline(always)]
    fn check(text: &str) {
        let offset: u8 = kani::any();
        let offset = usize::from(offset);
        if let Some(bytes) = utf16_to_byte(text, offset) {
            assert!(text.is_char_boundary(bytes));
            assert_eq!(byte_to_utf16(text, bytes), Some(offset));
        }
        if let Some(units) = byte_to_utf16(text, offset) {
            assert_eq!(utf16_to_byte(text, units), Some(offset));
        }
    }
    macro_rules! cases {
        ($($name:ident => $text:literal),* $(,)?) => {$(
            #[kani::proof]
            #[kani::unwind(14)]
            fn $name() { check($text) }
        )*}
    }
    cases! {
        widths_111 => "aaa",
        widths_112 => "aaé",
        widths_113 => "aaあ",
        widths_114 => "aa💻",
        widths_121 => "aéa",
        widths_122 => "aéé",
        widths_123 => "aéあ",
        widths_124 => "aé💻",
        widths_131 => "aあa",
        widths_132 => "aあé",
        widths_133 => "aああ",
        widths_134 => "aあ💻",
        widths_141 => "a💻a",
        widths_142 => "a💻é",
        widths_143 => "a💻あ",
        widths_144 => "a💻💻",
        widths_211 => "éaa",
        widths_212 => "éaé",
        widths_213 => "éaあ",
        widths_214 => "éa💻",
        widths_221 => "ééa",
        widths_222 => "ééé",
        widths_223 => "ééあ",
        widths_224 => "éé💻",
        widths_231 => "éあa",
        widths_232 => "éあé",
        widths_233 => "éああ",
        widths_234 => "éあ💻",
        widths_241 => "é💻a",
        widths_242 => "é💻é",
        widths_243 => "é💻あ",
        widths_244 => "é💻💻",
        widths_311 => "あaa",
        widths_312 => "あaé",
        widths_313 => "あaあ",
        widths_314 => "あa💻",
        widths_321 => "あéa",
        widths_322 => "あéé",
        widths_323 => "あéあ",
        widths_324 => "あé💻",
        widths_331 => "ああa",
        widths_332 => "ああé",
        widths_333 => "あああ",
        widths_334 => "ああ💻",
        widths_341 => "あ💻a",
        widths_342 => "あ💻é",
        widths_343 => "あ💻あ",
        widths_344 => "あ💻💻",
        widths_411 => "💻aa",
        widths_412 => "💻aé",
        widths_413 => "💻aあ",
        widths_414 => "💻a💻",
        widths_421 => "💻éa",
        widths_422 => "💻éé",
        widths_423 => "💻éあ",
        widths_424 => "💻é💻",
        widths_431 => "💻あa",
        widths_432 => "💻あé",
        widths_433 => "💻ああ",
        widths_434 => "💻あ💻",
        widths_441 => "💻💻a",
        widths_442 => "💻💻é",
        widths_443 => "💻💻あ",
        widths_444 => "💻💻💻",
    }
}
