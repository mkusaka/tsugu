use tsugu_input::{Composer, ConversionCache, Dictionary, Engine, Key, Mode, Session};

#[test]
fn edit_one_rendered_cluster_in_both_directions() {
    for (raw, displayed) in [
        ("ka\u{3099}", "か\u{3099}"),
        ("👩🏽‍💻", "👩🏽‍💻"),
        ("🇯🇵", "🇯🇵"),
        ("✈️", "✈️"),
        ("1️⃣", "1️⃣"),
        ("kya", "きゃ"),
    ] {
        let mut c = Composer::default();
        c.replace(&format!("前{raw}後"));
        c.left();
        let right = 1 + displayed.encode_utf16().count();
        let (text, cursor) = c.render(Mode::Hiragana, false);
        assert_eq!(text, format!("前{displayed}後"));
        assert_eq!(cursor, right);
        c.left();
        assert_eq!(c.render(Mode::Hiragana, false).1, 1);
        let mut forward = c.clone();
        forward.delete();
        assert_eq!(forward.raw(), "前後");
        c.right();
        assert_eq!(c.render(Mode::Hiragana, false).1, right);
        c.backspace();
        assert_eq!(c.raw(), "前後");
    }
}

#[test]
fn cursor_follows_a_newly_joined_cluster() {
    let mut c = Composer::default();
    c.replace("👩💻");
    c.left();
    c.insert('\u{200d}');
    assert_eq!(c.render(Mode::Hiragana, false), ("👩‍💻".into(), 5));
    c.backspace();
    assert!(c.raw().is_empty());
    c.replace("🇯中🇵");
    c.left();
    c.backspace();
    assert_eq!(c.render(Mode::Hiragana, false), ("🇯🇵".into(), 4));
    c.backspace();
    assert!(c.raw().is_empty());
}

#[test]
fn pending_roman_keys_remain_individually_editable() {
    let mut c = Composer::default();
    c.replace("sh");
    c.left();
    assert_eq!(c.render(Mode::Hiragana, false), ("sh".into(), 1));
    c.delete();
    assert_eq!(c.raw(), "s");
}

#[test]
fn cache_and_partial_commits_do_not_split_graphemes() {
    let mut d = Dictionary::empty();
    d.insert("か", "仮", 0);
    let mut cache = ConversionCache::default();
    assert_eq!(d.convert_cached("か", 1, &mut cache), ["仮"]);
    assert_eq!(
        d.convert_cached("か\u{3099}", 1, &mut cache),
        ["か\u{3099}"]
    );
    assert_eq!(d.segments("👩🏽‍💻🇯🇵").len(), 2);
    let mut s = Session::new(Engine::Standard, d);
    for c in "👩🏽‍💻🇯🇵".chars() {
        s.handle(Key::Char(c));
    }
    s.handle(Key::Space);
    assert_eq!(s.handle(Key::Shrink).cursor_utf16, 7);
    let out = s.handle(Key::CommitSegment);
    assert_eq!(out.commit, "👩🏽‍💻");
    assert_eq!(out.preedit, "🇯🇵");
    assert_eq!(s.handle(Key::Enter).commit, "🇯🇵");
}

#[test]
fn sparse_custom_trigger_lengths_survive_copy_on_write_and_removal() {
    let mut c = Composer::default();
    let trigger = "xy".repeat(2048);
    c.rules.set(&trigger, "👩🏽‍💻");
    c.replace(&trigger);
    let original = c.clone();
    assert_eq!(c.render(Mode::Hiragana, false), ("👩🏽‍💻".into(), 7));
    c.rules.set(&trigger, "");
    c.replace(&"ka".repeat(2048));
    assert_eq!(c.render(Mode::Hiragana, false).1, 2048);
    c.replace(&trigger);
    assert_ne!(c.render(Mode::Hiragana, false).0, "👩🏽‍💻");
    assert_eq!(original.render(Mode::Hiragana, false).0, "👩🏽‍💻");
}

#[test]
fn cache_rebuilds_graphemes_crossing_identifier_rollback() {
    let mut d = Dictionary::empty();
    d.insert("あ", "亜", 1);
    let mut cache = ConversionCache::default();
    // Prepend joins the following ASCII letter into a single grapheme.
    // Rolling an identifier back to its first ASCII byte can bisect it.
    for cluster in [
        "\u{600}\u{600}a",
        "\u{600}\u{600}\u{600}Z",
        "\u{110bd}1",
        "👩🏽‍💻",
        "🇯🇵",
        "か\u{3099}",
        "1️⃣",
    ] {
        for suffix in ["", "あ", "", "BC", "BCあ", "B", "\u{301}", "あ", ""] {
            let text = format!("{cluster}{suffix}");
            let cold = d.convert(&text, 4);
            assert!(!cold.is_empty());
            assert_eq!(d.convert_cached(&text, 4, &mut cache), cold, "{text:?}");
        }
    }
}

fn compose(s: &mut Session, text: &str) {
    for c in text.chars() {
        let out = s.handle(Key::Char(c));
        assert!(out.handled && out.commit.is_empty(), "{out:?}");
    }
}

#[test]
fn partial_commit_keeps_the_remaining_key_history() {
    let mut s = Session::default();
    for cluster in ["👩🏽‍💻", "🇯🇵", "か\u{3099}"] {
        compose(&mut s, &format!("kyou{cluster}kya"));
        assert_eq!(s.handle(Key::Space).preedit, format!("今日{cluster}きゃ"));
        assert_eq!(s.handle(Key::Right).cursor_utf16, 2);
        let partial = s.handle(Key::CommitSegment);
        assert_eq!(partial.commit, "今日");
        assert_eq!(partial.preedit, format!("{cluster}きゃ"));
        let edited = s.handle(Key::Backspace);
        assert_eq!(edited.preedit, cluster);
        assert_eq!(edited.cursor_utf16, cluster.encode_utf16().count());
        assert_eq!(s.handle(Key::Backspace).preedit, "");
        assert!(s.flush().is_empty());
    }
}

#[test]
fn splitting_a_mixed_clause_preserves_literal_identifier_suffixes() {
    let mut s = Session::default();
    compose(&mut s, "kyou💻Rust");
    assert_eq!(s.handle(Key::Space).preedit, "今日💻Rust");
    for _ in 0..3 {
        s.handle(Key::Shrink);
    }
    let partial = s.handle(Key::CommitSegment);
    assert_eq!(partial.commit, "今日💻R");
    assert_eq!(partial.preedit, "ust");
    assert_eq!(s.handle(Key::Left).cursor_utf16, 2);
    assert_eq!(s.handle(Key::Delete).preedit, "us");
    compose(&mut s, "tでkaku");
    assert_eq!(s.handle(Key::Enter).commit, "ustでかく");
}

#[test]
fn skk_okuri_cancel_and_registration_preserve_cluster_boundaries() {
    let mut s = Session::new(Engine::Skk, Dictionary::default());
    compose(&mut s, "KaKu");
    assert_eq!(s.handle(Key::Escape).preedit, "▽かく");
    assert_eq!(s.handle(Key::Backspace).preedit, "▽か");
    compose(&mut s, "Ku");
    assert_eq!(s.handle(Key::Enter).commit, "書く");

    compose(&mut s, "Tsugu");
    assert_eq!(s.handle(Key::Space).preedit, "[つぐ]");
    compose(&mut s, "継👩🏽‍💻か\u{3099}");
    assert_eq!(s.handle(Key::Backspace).preedit, "[つぐ]継👩🏽‍💻");
    assert_eq!(s.handle(Key::Backspace).preedit, "[つぐ]継");
    compose(&mut s, "ぐ");
    assert_eq!(s.handle(Key::Enter).commit, "継ぐ");
    assert_eq!(s.take_registration(), Some(("つぐ".into(), "継ぐ".into())));
    s.handle(Key::Engine(Engine::Standard));
    compose(&mut s, "Rustでtsugu");
    assert_eq!(s.handle(Key::Space).preedit, "Rustで継ぐ");
    assert_eq!(s.handle(Key::Engine(Engine::Skk)).commit, "Rustで継ぐ");
    assert!(s.flush().is_empty());
}

#[test]
fn partial_commit_preserves_every_grapheme_cut_of_mixed_readings() {
    use unicode_segmentation::UnicodeSegmentation;
    for input in [
        "kya🇯🇵Rust",
        "ka\u{3099}👩🏽‍💻kyan",
        "Rustでnihon",
        "API::newでkya",
    ] {
        let reading = tsugu_input::romanize(input);
        let clusters: Vec<_> = reading.graphemes(true).collect();
        for cut in 1..clusters.len() {
            let mut s = Session::new(Engine::Standard, Dictionary::empty());
            compose(&mut s, input);
            s.handle(Key::Space);
            for _ in cut..clusters.len() {
                s.handle(Key::Shrink);
            }
            let partial = s.handle(Key::CommitSegment);
            assert_eq!(partial.commit, clusters[..cut].concat());
            assert_eq!(partial.preedit, clusters[cut..].concat());
            assert_eq!(partial.cursor_utf16, partial.preedit.encode_utf16().count());
            assert_eq!(s.flush(), partial.preedit);
        }
    }
}

#[test]
fn skk_cancel_preserves_multi_kana_keys_in_stem_and_okuri() {
    let mut s = Session::new(Engine::Skk, Dictionary::default());
    for (keys, restored, stem, remaining) in [
        ("KaKya", "▽かきゃ", "▽か", ""),
        ("KyaKya", "▽きゃきゃ", "▽きゃ", ""),
        // Joining the raw strings directly would turn "hon" + "i" into ほに.
        ("HonI", "▽ほんい", "▽ほん", "ほ"),
    ] {
        compose(&mut s, keys);
        let cancelled = s.handle(Key::Escape);
        assert_eq!(cancelled.preedit, restored);
        assert!(cancelled.candidates.is_empty() && cancelled.commit.is_empty());
        assert_eq!(s.handle(Key::Backspace).preedit, stem);
        s.handle(Key::Backspace);
        assert_eq!(s.flush(), remaining);
        assert!(s.take_registration().is_none());
    }
}

#[test]
fn skk_unhandled_controls_never_consume_a_selection() {
    let mut s = Session::new(Engine::Skk, Dictionary::default());
    compose(&mut s, "KaKu");
    let selected = s.handle(Key::Space);
    for c in ['\t', '\n', '\u{1b}', '\u{7f}'] {
        let out = s.handle(Key::Char(c));
        assert!(!out.handled && out.commit.is_empty());
        assert_eq!(out.preedit, selected.preedit);
        assert_eq!(out.candidates, selected.candidates);
        assert_eq!(out.selected, selected.selected);
    }
    assert_eq!(s.handle(Key::Enter).commit, "描く");
}

#[test]
fn unicode_edits_match_a_plain_text_buffer() {
    use unicode_segmentation::UnicodeSegmentation;

    // Keep input literal. The reference buffer has no romanization or key history.
    let alphabet: Vec<_> = concat!(
        "前後かさきゃ👩🏽\u{200d}💻🇯🇵🇹🇼✈\u{fe0f}1\u{fe0f}\u{20e3}𠮷漢語각",
        "\u{600}\u{301}\u{3099}\u{309a}\u{200d}\u{fe0f}\u{20e3}"
    )
    .chars()
    .collect();
    let (seeds, edits) = if std::env::var("TSUGU_LONG_UNICODE_TEST").as_deref() == Ok("1") {
        (100, 10_000)
    } else {
        (4, 250)
    };
    for initial in 1..=seeds {
        let mut seed = initial as u64;
        let mut composer = Composer::default();
        composer.rules = tsugu_input::Rules::parse("");
        let mut text = String::new();
        let mut at = 0;
        for step in 0..edits {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let bounds: Vec<_> = text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            let slot = bounds.binary_search(&at).unwrap();
            let left = bounds[slot.saturating_sub(1)];
            let right = bounds[(slot + 1).min(bounds.len() - 1)];
            match (seed >> 40) % 10 {
                0 | 1 => {
                    composer.left();
                    at = left;
                }
                2 | 3 => {
                    composer.right();
                    at = right;
                }
                4 => {
                    composer.backspace();
                    text.drain(left..at);
                    at = left;
                }
                5 => {
                    composer.delete();
                    text.drain(at..right);
                }
                _ => {
                    let ch = alphabet[((seed >> 16) % alphabet.len() as u64) as usize];
                    composer.insert(ch);
                    text.insert(at, ch);
                    at += ch.len_utf8();
                }
            }
            // An edit may join two clusters. Advance to the new trailing edge.
            at = text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .find(|&i| i >= at)
                .unwrap_or(text.len());
            let (preedit, cursor) = composer.render(Mode::Hiragana, false);
            assert_eq!(preedit, text, "seed={initial} step={step}");
            assert_eq!(
                cursor,
                text[..at].encode_utf16().count(),
                "seed={initial} step={step}"
            );
            if text.len() > 128 {
                composer.clear();
                text.clear();
                at = 0;
            }
        }
    }
}

#[test]
fn standard_insertion_does_not_consume_the_next_completed_roman_unit() {
    for (suffix, inserted, intermediate, expected) in [
        ("yo", "ka", "kよ", "かよ"),
        ("sa", "te", "tさ", "てさ"),
        ("a", "na", "nあ", "なあ"),
        ("ha", "shi", "sは", "しは"),
    ] {
        let mut s = Session::default();
        compose(&mut s, suffix);
        s.handle(Key::Left);
        let out = s.handle(Key::Char(inserted.chars().next().unwrap()));
        assert_eq!(out.preedit, intermediate);
        assert_eq!(out.cursor_utf16, 1);
        compose(&mut s, &inserted[1..]);
        assert_eq!(s.reading(), expected);
        assert_eq!(s.handle(Key::Enter).commit, expected);
    }
}

#[test]
fn insertion_respects_custom_rules_pending_keys_and_deletion() {
    let mut rules = tsugu_input::Rules::default();
    rules.set("xv", "語");
    rules.set("kxv", "別");
    let mut s = Session::default();
    s.set_rules(rules);
    compose(&mut s, "xv");
    s.handle(Key::Left);
    compose(&mut s, "ka");
    assert_eq!(s.handle(Key::Enter).commit, "か語");
    compose(&mut s, "kxv");
    assert_eq!(s.handle(Key::Enter).commit, "別");

    // An unfinished suffix is still editable, including between pending keys.
    compose(&mut s, "sh");
    s.handle(Key::Left);
    compose(&mut s, "a");
    assert_eq!(s.handle(Key::Enter).commit, "さh");

    // Deleting the intervening unit lets the uncommitted k join the following yo.
    compose(&mut s, "sayo");
    s.handle(Key::Left);
    s.handle(Key::Left);
    compose(&mut s, "k");
    assert_eq!(s.handle(Key::Delete).preedit, "きょ");
    assert_eq!(s.handle(Key::Enter).commit, "きょ");
}

#[test]
fn an_edit_boundary_survives_partial_commit_and_mixed_reconversion() {
    let mut s = Session::default();
    s.reconvert("cargoにほん");
    s.handle(Key::Escape);
    s.handle(Key::Left);
    s.handle(Key::Left);
    compose(&mut s, "文");
    s.handle(Key::Left);
    compose(&mut s, "yo");
    s.handle(Key::Left);
    compose(&mut s, "ka");
    assert_eq!(s.handle(Key::Enter).commit, "cargoにかよ文ほん");

    compose(&mut s, "kyouyo");
    s.handle(Key::Left);
    compose(&mut s, "k");
    s.handle(Key::Space);
    s.handle(Key::Right);
    let partial = s.handle(Key::CommitSegment);
    assert_eq!(partial.commit, "今日");
    assert_eq!(partial.preedit, "kよ");
    s.handle(Key::Left);
    compose(&mut s, "a");
    assert_eq!(s.handle(Key::Enter).commit, "かよ");
}

#[test]
fn leaving_an_insertion_resolves_its_final_nasal() {
    let mut s = Session::default();
    compose(&mut s, "nigo");
    s.handle(Key::Left);
    compose(&mut s, "hon");
    let out = s.handle(Key::Right);
    assert_eq!(out.preedit, "にほんご");
    assert_eq!(out.cursor_utf16, 4);
    assert_eq!(s.handle(Key::Space).preedit, "日本語");
    assert_eq!(s.handle(Key::Escape).preedit, "にほんご");
}

#[test]
fn committing_a_literal_identifier_stops_at_the_next_roman_unit() {
    for (raw, moves, shrinks, committed, remaining) in [
        ("yo", 1, 1, "kA", "よ"),
        ("yo", 1, 2, "k", "Aよ"),
        ("yoka", 2, 1, "kAよ", "か"),
    ] {
        let mut s = Session::new(Engine::Standard, Dictionary::empty());
        compose(&mut s, raw);
        for _ in 0..moves {
            s.handle(Key::Left);
        }
        compose(&mut s, "kA");
        assert_eq!(
            s.handle(Key::Space).preedit,
            format!("{committed}{remaining}")
        );
        for _ in 0..shrinks {
            s.handle(Key::Shrink);
        }
        let out = s.handle(Key::CommitSegment);
        assert_eq!(out.commit, committed);
        assert_eq!(out.preedit, remaining);
        assert_eq!(s.handle(Key::Enter).commit, remaining);
    }
}

#[test]
fn okuri_cancel_retains_roman_units_before_a_nasal() {
    for keys in ["KyanI", "KyannI"] {
        let mut s = Session::new(Engine::Skk, Dictionary::empty());
        compose(&mut s, keys);
        assert_eq!(s.handle(Key::Escape).preedit, "▽きゃんい");
        assert_eq!(s.handle(Key::Backspace).preedit, "▽きゃん");
        assert_eq!(s.handle(Key::Backspace).preedit, "▽きゃ");
        s.handle(Key::Backspace);
        assert_eq!(s.flush(), "", "{keys}");
    }
}

#[test]
fn inserting_an_acronym_before_kana_preserves_the_existing_unit() {
    let mut s = Session::new(Engine::Standard, Dictionary::empty());
    compose(&mut s, "yo");
    s.handle(Key::Left);
    compose(&mut s, "API");
    let end = s.handle(Key::Right);
    assert_eq!(end.preedit, "APIよ");
    assert_eq!(end.cursor_utf16, 4);
    assert_eq!(s.handle(Key::Backspace).preedit, "API");
}

#[test]
fn editing_an_inserted_acronym_never_changes_the_surrounding_kana() {
    for (initial, expected) in [("yo", ""), ("kayo", "か")] {
        let mut s = Session::new(Engine::Standard, Dictionary::empty());
        compose(&mut s, initial);
        s.handle(Key::Left);
        compose(&mut s, "API");
        assert_eq!(s.reading(), format!("{expected}APIよ"));
        for tail in ["APよ", "Aよ", "よ"] {
            assert_eq!(
                s.handle(Key::Backspace).preedit,
                format!("{expected}{tail}")
            );
        }
        compose(&mut s, "API");
        for _ in 0..3 {
            s.handle(Key::Left);
        }
        for tail in ["PIよ", "Iよ", "よ"] {
            assert_eq!(s.handle(Key::Delete).preedit, format!("{expected}{tail}"));
        }
    }
}

#[test]
fn unicode_runs_keep_adjacent_custom_roman_keys_and_utf16_offsets() {
    let mut c = Composer::default();
    c.rules.set("vqq", "語");
    c.replace("👩🏽‍💻きょうvqq日APIのka");
    let expected = "👩🏽‍💻きょう語日APIのか";
    for item in [
        "か",
        "の",
        "I",
        "P",
        "A",
        "日",
        "語",
        "う",
        "ょ",
        "き",
        "👩🏽‍💻",
    ] {
        let (shown, cursor) = c.render(Mode::Hiragana, false);
        assert_eq!(shown, expected);
        let at = tsugu_input::utf16_to_byte(&shown, cursor).unwrap();
        assert!(shown[..at].ends_with(item));
        c.left();
    }
    assert_eq!(
        c.render(Mode::Katakana, false),
        ("👩🏽‍💻キョウ語日APIノカ".into(), 0)
    );
}
