use tsugu_input::{romanize, Dictionary, Engine, Key, Mode, Rules, Session};

fn direct(session: &mut Session, raw: &str) -> String {
    let mut text = String::new();
    for c in raw.chars() {
        text.push_str(&session.handle(Key::Char(c)).commit);
    }
    text.push_str(&session.flush());
    text
}

#[test]
fn direct_skk_defers_the_consonant_before_ch() {
    let mut session = Session::new(Engine::Skk, Dictionary::empty());
    for input in ["matcha", "suitchi", "tcha", "matc", "tco", "tchi"] {
        assert_eq!(direct(&mut session, input), romanize(input), "{input}");
    }
    session.handle(Key::Mode(Mode::Katakana));
    assert_eq!(direct(&mut session, "suitchi"), "スイッチ");
}

#[test]
fn direct_skk_waits_for_longer_custom_rules_and_flushes_short_matches() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    let mut rules = Rules::default();
    rules.set("k", "短");
    rules.set("kato", "長");
    s.set_rules(rules.clone());
    for (input, expected) in [("k", "短"), ("ka", "か"), ("kato", "長"), ("kati", "かち")] {
        assert_eq!(direct(&mut s, input), expected, "{input}");
    }
    rules.set("kato", "");
    s.set_rules(rules);
    assert_eq!(s.handle(Key::Char('k')).commit, "");
    assert_eq!(s.handle(Key::Char('a')).commit, "か");
}

#[test]
fn loanword_sequences_work_as_whole_input_and_incremental_katakana() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    s.handle(Key::Mode(Mode::Katakana));
    for (input, expected) in [
        ("whisuki-", "ウィスキー"),
        ("who-ta-", "ウォーター"),
        ("twuru-", "トゥルー"),
        ("dwubai", "ドゥバイ"),
        ("swi-tsu", "スィーツ"),
        ("kwikku", "クィック"),
        ("gwe-n", "グェーン"),
    ] {
        assert_eq!(tsugu_input::katakana(&romanize(input)), expected, "{input}");
        assert_eq!(direct(&mut s, input), expected, "{input}");
    }
}

#[test]
fn direct_skk_and_batch_agree_on_every_non_command_rule() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    let mut missing: std::collections::BTreeSet<_> = ('ぁ'..='ゖ').collect();
    for line in include_str!("../src/romaji.txt").lines() {
        let (input, expected) = line.split_once(' ').unwrap();
        assert_eq!(romanize(input), expected, "{input}");
        // SKK reserves initial l and / for switching modes and lookup.
        if !input.starts_with(['l', '/']) {
            assert_eq!(direct(&mut s, input), expected, "{input}");
            let mut chars = expected.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                missing.remove(&c);
            }
        }
    }
    assert!(missing.is_empty(), "Missing direct input for {missing:?}");
}

#[test]
fn qualified_paths_and_numbered_identifiers_keep_separators() {
    for text in [
        "src/lib.rsを",
        "UTF-8で",
        "foo-bar/src/mod.rsの",
        "ISO-8601に",
    ] {
        assert_eq!(romanize(text), text);
    }
    for (raw, expected) in [
        ("ko-hi-", "こーひー"),
        ("ka/ki", "か・き"),
        ("API/", "API・"),
        ("A-", "Aー"),
        ("main", "まいん"),
    ] {
        assert_eq!(romanize(raw), expected);
    }
}

#[test]
fn literal_profile_keeps_the_word_when_punctuation_follows() {
    let dir = std::env::temp_dir().join(format!("tsugu-word-edit-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("literal-words.txt"), "main\nsudi\n").unwrap();
    let mut s = Session::new(Engine::Standard, Dictionary::from_profile(&dir).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
    for c in "sudi".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Space).candidates, ["sudi"]);
    assert_eq!(s.flush(), "sudi");
    for (raw, expected) in [
        ("main/", "main・"),
        ("main-", "mainー"),
        ("main.", "main。"),
        ("main..", "main。。"),
        ("main.rs", "main.rs"),
        ("mainichi", "まいにち"),
    ] {
        assert_eq!(direct(&mut s, raw), expected, "{raw}");
    }
}

#[test]
fn source_paths_keep_their_spelling_before_sentence_punctuation() {
    let mut s = Session::default();
    for (raw, expected) in [
        ("main.rs.", "main.rs。"),
        ("src/lib.rs..", "src/lib.rs。。"),
        ("./src/main.rsを", "./src/main.rsを"),
        ("../src/main.rs.", "../src/main.rs。"),
        ("../../lib.rs", "../../lib.rs"),
        (".github/workflows/ci.yml", ".github/workflows/ci.yml"),
        ("API.", "API。"),
        ("miro.", "みろ。"),
        ("./", "。・"),
        ("1.2", "1。2"),
    ] {
        assert_eq!(romanize(raw), expected, "{raw}");
        assert_eq!(direct(&mut s, raw), expected, "{raw}");
    }
}

#[test]
fn small_kana_in_standard_and_direct_katakana() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    s.handle(Key::Mode(Mode::Katakana));
    assert_eq!(direct(&mut s, "kuxwaxkaxke"), "クヮヵヶ");
    assert_eq!(romanize("lwalkalke"), "ゎゕゖ");
}

#[test]
fn direct_space_closes_pending_input_before_the_next_syllable() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    for pending in ["k", "sh", "tc", "ky", "xts"] {
        for c in pending.chars() {
            assert!(s.handle(Key::Char(c)).commit.is_empty());
        }
        let out = s.handle(Key::Space);
        assert!(out.handled, "{pending}");
        assert_eq!(out.commit, format!("{pending} "));
        assert!(out.preedit.is_empty());
        assert_eq!(s.handle(Key::Char('a')).commit, "あ");
        assert!(!s.handle(Key::Space).handled);
    }
    let mut rules = Rules::default();
    rules.set("k", "短");
    s.set_rules(rules);
    assert!(s.handle(Key::Char('k')).commit.is_empty());
    assert_eq!(s.handle(Key::Space).commit, "短 ");
    assert_eq!(s.flush(), "");
}

#[test]
fn explicit_paths_and_local_urls_do_not_require_a_file_extension() {
    for (raw, expected) in [
        ("./build", "./build"),
        ("../src/lib", "../src/lib"),
        ("../../tools/", "../../tools/"),
        ("/usr/local/bin", "/usr/local/bin"),
        ("/usr/local/bin/.", "/usr/local/bin/。"),
        ("/tmp/cache.", "/tmp/cache。"),
        ("http://localhost", "http://localhost"),
        ("https://localhost:8080/api", "https://localhost:8080/api"),
        ("http://127.0.0.1:8080/", "http://127.0.0.1:8080/"),
        ("ka/ki", "か・き"),
        ("/ka", "・か"),
        ("API/", "API・"),
        ("./12", "。・12"),
    ] {
        assert_eq!(romanize(raw), expected, "{raw}");
        let mut s = Session::default();
        for c in raw.chars() {
            s.handle(Key::Char(c));
        }
        assert_eq!(s.handle(Key::Space).preedit, expected, "{raw}");
        assert_eq!(s.handle(Key::Enter).commit, expected, "{raw}");
    }
}

#[test]
fn a_directory_is_one_literal_segment_before_a_japanese_particle() {
    let mut s = Session::default();
    for raw in ["./build", "/usr/local/bin/", "http://localhost:8080/api"] {
        for c in raw.chars().chain("を".chars()) {
            s.handle(Key::Char(c));
        }
        s.handle(Key::Space);
        let focus = s.handle(Key::Right);
        assert_eq!(s.reading(), raw);
        assert_eq!(focus.cursor_utf16, raw.len());
        let partial = s.handle(Key::CommitSegment);
        assert_eq!(partial.commit, raw);
        assert_eq!(partial.preedit, "を");
        assert_eq!(s.handle(Key::Enter).commit, "を");
    }
}

#[test]
fn partial_commit_does_not_reinterpret_a_reading_as_a_filename_or_literal_word() {
    let dir = std::env::temp_dir().join(format!("tsugu-cut-word-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("literal-words.txt"), "sudi\nkyoka\n").unwrap();
    let d = Dictionary::empty().with_overlays(&dir);
    std::fs::remove_dir_all(dir).unwrap();
    for (raw, head, tail) in [
        ("kasudi", "か", "すぢ"),
        ("kakyoka", "か", "きょか"),
        ("1.ha.ka", "1", "。は。か"),
        ("ka/kyo/main", "か", "・きょ・まいん"),
    ] {
        let mut s = Session::new(Engine::Standard, d.clone());
        for c in raw.chars() {
            s.handle(Key::Char(c));
        }
        let out = s.handle(Key::Space);
        assert_eq!(out.preedit, format!("{head}{tail}"));
        for _ in 1..out.preedit.chars().count() {
            s.handle(Key::Shrink);
        }
        let partial = s.handle(Key::CommitSegment);
        assert_eq!(partial.commit, head);
        assert_eq!(partial.preedit, tail, "{raw}");
        s.handle(Key::Space);
        assert_eq!(s.handle(Key::Escape).preedit, tail);
        if raw == "kakyoka" {
            s.handle(Key::Left);
            assert_eq!(s.handle(Key::Backspace).preedit, "か");
        } else {
            assert_eq!(s.handle(Key::Enter).commit, tail);
        }
    }
}

#[test]
fn repeated_segment_commits_preserve_the_flushed_reading_without_a_lexicon() {
    // Empty lexicon makes the unsegmented reading a reference even after
    // switching focus and resizing a segment across a romanization boundary.
    let dictionary = Dictionary::empty();
    let mut seed = 880009u64;
    let mut index = |n: usize| {
        seed = seed.wrapping_mul(6329217691382108193).wrapping_add(1);
        (seed >> 32) as usize % n
    };
    let chunks = [
        "ka",
        "n",
        "nn",
        "n'",
        "kyo",
        "tt",
        "shi",
        "u",
        "i",
        "t",
        "/",
        ".",
        "-",
        "1",
        "1.0",
        "main",
        "Cargo",
        "file.rs",
        "😀",
        "👩🏽‍💻",
        "🇯🇵",
        "\u{3099}",
        "\u{0600}",
        "\u{200d}",
        "。",
        "は",
    ];
    for _ in 0..512 {
        let mut s = Session::new(Engine::Standard, dictionary.clone());
        let mut raw = String::new();
        for _ in 0..2 + index(7) {
            raw.push_str(chunks[index(chunks.len())]);
        }
        for c in raw.chars() {
            s.handle(Key::Char(c));
        }
        for _ in 0..index(5) {
            s.handle(Key::Left);
        }
        let expected = s.handle(Key::Space).preedit;
        let mut committed = String::new();
        for _ in 0..4 {
            for _ in 0..1 + index(5) {
                s.handle([Key::Left, Key::Right, Key::Shrink, Key::Extend][index(4)]);
            }
            let out = s.handle(Key::CommitSegment);
            assert!(!out.commit.is_empty(), "{raw:?}");
            committed.push_str(&out.commit);
            if out.preedit.is_empty() {
                break;
            }
            s.handle(Key::Space);
        }
        committed.push_str(&s.flush());
        assert_eq!(committed, expected, "{raw:?}");
    }
}
