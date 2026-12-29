//! Isolate Kani-specific instrumentation from the production dependency graph.
#[cfg(kani)]
mod proofs {
    use tsugu_input::{byte_to_utf16, utf16_to_byte};

    #[kani::proof]
    #[kani::unwind(17)]
    fn offsets_round_trip() {
        // All combinations of one-, two-, three- and four-byte scalars.
        let mut text = String::new();
        for _ in 0..3 {
            let selector: u8 = kani::any();
            text.push(['a', 'é', 'あ', '💻'][(selector & 3) as usize]);
        }
        let offset: u8 = kani::any();
        let offset = usize::from(offset);
        if let Some(bytes) = utf16_to_byte(&text, offset) {
            assert!(text.is_char_boundary(bytes));
            assert_eq!(byte_to_utf16(&text, bytes), Some(offset));
        }
        if let Some(units) = byte_to_utf16(&text, offset) {
            assert_eq!(utf16_to_byte(&text, units), Some(offset));
        }
    }
}
