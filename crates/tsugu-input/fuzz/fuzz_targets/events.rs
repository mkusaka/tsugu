#![no_main]
use libfuzzer_sys::fuzz_target;
use tsugu_input::{utf16_to_byte, Engine, Key, Mode, Session};
fuzz_target!(|data: &[u8]| {
    let mut session = Session::default();
    // Decode valid Unicode spans even when a mutation breaks a neighboring byte.
    let text = String::from_utf8_lossy(&data[..data.len().min(2048)]);
    for c in text.chars().take(512) {
        let byte = u32::from(c);
        let key = match byte {
            0 => Key::Engine(Engine::Skk),
            1 => Key::Engine(Engine::Standard),
            2 => Key::Mode(Mode::Hiragana),
            3 => Key::Mode(Mode::Katakana),
            4 => Key::Mode(Mode::Ascii),
            5 => Key::Backspace,
            6 => Key::Delete,
            7 => Key::Left,
            8 => Key::Right,
            9 => Key::Tab,
            10 => Key::Enter,
            11 => Key::Escape,
            12 => Key::CommitSegment,
            13 => Key::Extend,
            14 => Key::Shrink,
            15 => Key::Char('😀'),
            16..=31 => Key::Select((byte - 16) as usize),
            32 => Key::Space,
            _ => Key::Char(c),
        };
        let out = session.handle(key);
        assert!(utf16_to_byte(&out.preedit, out.cursor_utf16).is_some());
        assert!(out.selected < out.candidates.len().max(1));
    }
});
