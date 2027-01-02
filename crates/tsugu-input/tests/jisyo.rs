use tsugu_input::{Dictionary, Engine, Key, Output, Session};

fn convert(dictionary: &Dictionary, raw: &str, space: bool) -> Output {
    let mut session = Session::new(Engine::Skk, dictionary.clone());
    let mut out = Output::default();
    for key in raw.chars() {
        out = session.handle(Key::Char(key));
    }
    if space {
        out = session.handle(Key::Space);
    }
    out
}

#[test]
fn quoted_literals_preserve_separators_and_never_run_code() {
    let mut d = Dictionary::empty();
    let text = r#"かな /(concat "右\057左\073注");日本語注釈/(concat "x" "y")/(concat "y" (eval z))/(unknown)/(concat "\\057")/次/"#;
    assert_eq!(d.import_skk(text), 3);
    let words = d.exact("かな");
    assert_eq!(words[0].surface, "右/左;注");
    assert_eq!(words[1].surface, r"\057");
    assert_eq!(words[2].surface, "次");
    let special = ["[abc]", "(literal)", "a/b;c", "引用\"\\/;", "一\n二\r三"];
    for (i, word) in special.iter().enumerate() {
        d.insert("きごう", word, i as i32);
    }
    let exported = d.export_skk();
    assert!(exported.contains(";日本語注釈/"));
    assert!(!exported.contains("eval"));
    assert_eq!(exported.lines().count(), 2);
    let mut imported = Dictionary::empty();
    assert_eq!(imported.import_skk(&exported), special.len() + 3);
    assert_eq!(imported.export_skk(), exported);
    for (i, word) in special.iter().enumerate() {
        assert_eq!(imported.exact("きごう")[i].surface, *word);
    }
}

#[test]
fn matching_okuri_prioritizes_the_group_without_leaking_annotations() {
    let mut d = Dictionary::empty();
    let line = "かk /書;文章/描;絵/[く/描;絵画/]/[き/書/]/\n";
    d.import_skk(line);
    d.compact();
    assert_eq!(d.export_skk(), line);
    let out = convert(&d, "KaKu", false);
    assert_eq!(out.preedit, "▼描く");
    assert_eq!(out.candidates, ["描", "書"]);
    assert_eq!(convert(&d, "KaKi", false).preedit, "▼書き");
    let mut d = Dictionary::empty();
    d.import_skk("かk /[く/描/]/");
    assert_eq!(d.export_skk(), "かk /[く/描/]/\n");
    assert_eq!(convert(&d, "KaKu", false).preedit, "▼描く");
    assert!(convert(&d, "KaKi", false).candidates.is_empty());
}

#[test]
fn numeric_templates_preserve_runs_and_dictionary_order() {
    let mut d = Dictionary::empty();
    d.import_skk("だい#かい /第#1回/第#0回/第#2回/第#3回/第#5回/第#8回/第#9回/第#7回/\n#ねん#がつ /#0年#3月/#1年/#1年#0月#0日/");
    assert_eq!(
        convert(&d, "Dai12kai", true).candidates,
        [
            "第１２回",
            "第12回",
            "第一二回",
            "第十二回",
            "第壱拾弐回",
            "第１二回"
        ]
    );
    assert_eq!(
        convert(&d, "/2026nen04gatu", true).candidates,
        ["2026年四月"]
    );
    let out = convert(&d, "Dai100010001kai", true);
    assert!(out.candidates.contains(&"第一億一万一回".to_owned()));
    assert!(out.candidates.contains(&"第100,010,001回".to_owned()));
    assert!(out.candidates.iter().all(|s| !s.contains('#')));
    assert_eq!(convert(&d, "/001", true).candidates, ["００１", "〇〇一"]);
}

#[test]
fn numeric_relookup_is_single_step_and_long_digit_runs_are_lossless() {
    let mut d = Dictionary::empty();
    d.import_skk("7 /七番/\n# /#4/#0/#3/#1/");
    assert_eq!(
        convert(&d, "/7", true).candidates,
        ["七番", "7", "七", "７"]
    );
    let long = "9".repeat(30);
    let out = convert(&d, &format!("/{long}"), true);
    assert_eq!(out.candidates[0], long);
    assert_eq!(out.candidates.len(), 3);
}

#[test]
fn numeric_okuri_prefers_only_the_matching_group() {
    let mut d = Dictionary::empty();
    d.import_skk("#まいかk /#1枚書/[く/#0枚描;annotation/]/[き/#3枚書/]/");
    let out = convert(&d, "/12maikaKu", false);
    assert_eq!(out.candidates, ["12枚描", "１２枚書"]);
    assert_eq!(out.preedit, "▼12枚描く");
    assert_eq!(
        convert(&d, "/12maikaKi", false).candidates,
        ["十二枚書", "１２枚書"]
    );
    assert_eq!(convert(&d, "/12maikaKa", false).candidates, ["１２枚書"]);
}

#[test]
fn registration_keeps_latest_choice_and_hides_duplicate_pos_after_reload() {
    use std::{fs, time::SystemTime};
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("tsugu-skk-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    // Two POS costs for one surface must remain available to Standard, while
    // SKK presents the user with just one selectable string.
    fs::write(
        dir.join("dictionary.tsv"),
        "だい12かい\t1\t2\t80\t第12回\nだい12かい\t3\t4\t90\t第12回\n",
    )
    .unwrap();
    fs::write(dir.join("dictionary.skk"), "だい#かい /第#0回/第#1回/\n").unwrap();
    let mut s = Session::new(Engine::Skk, Dictionary::from_profile(&dir).unwrap());
    let mut log = String::new();
    let mut expected = vec!["第12回", "第１２回"];
    for surface in ["第拾弐回", "第十二回", "第12回", "第拾弐回"] {
        for c in "Dai12kai".chars() {
            s.handle(Key::Char(c));
        }
        assert_eq!(s.handle(Key::Space).candidates, expected);
        for _ in 0..expected.len() {
            s.handle(Key::Space);
        }
        for c in surface.chars() {
            s.handle(Key::Char(c));
        }
        assert_eq!(s.handle(Key::Enter).commit, surface);
        let (key, word) = s.take_registration().unwrap();
        assert_eq!(key, "だい12かい");
        assert_eq!(word, surface);
        assert!(s.take_registration().is_none());
        log.push_str(&format!("{key}\t0\t0\t0\t{word}\n"));
        expected.retain(|v| *v != surface);
        expected.insert(0, surface);
        assert_eq!(
            convert(s.dictionary(), "Dai12kai", true).candidates,
            expected
        );
        fs::write(dir.join("registered.tsv"), &log).unwrap();
        let fresh = Dictionary::from_profile(&dir).unwrap();
        assert_eq!(convert(&fresh, "Dai12kai", true).candidates, expected);
        assert_eq!(fresh.exact(&key).iter().filter(|w| w.left != 0).count(), 2);
        s = Session::new(Engine::Skk, fresh);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn space_resolves_a_single_nasal_okuri_and_matches_its_group() {
    let mut d = Dictionary::empty();
    d.import_skk("よn /読/[ん/詠/]/");
    let mut s = Session::new(Engine::Skk, d);
    for c in "YoN".chars() {
        s.handle(Key::Char(c));
    }
    let out = s.handle(Key::Space);
    assert!(out.handled);
    assert_eq!(out.candidates, ["詠", "読"]);
    assert_eq!(out.preedit, "▼詠ん");
    assert_eq!(s.handle(Key::Escape).preedit, "▽よん");
    assert_eq!(s.handle(Key::Backspace).preedit, "▽よ");
    assert_eq!(s.handle(Key::Char('N')).preedit, "▽よn");
    assert_eq!(s.handle(Key::Char('n')).preedit, "▼詠ん");
    assert_eq!(s.handle(Key::Enter).commit, "詠ん");
    assert_eq!(s.flush(), "");
}

#[test]
fn nasal_okuri_registration_keeps_the_marker_and_commits_once() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    for c in "YoN".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Space).preedit, "[よn]");
    s.handle(Key::Char('読'));
    assert_eq!(s.handle(Key::Enter).commit, "読ん");
    assert_eq!(s.take_registration(), Some(("よn".into(), "読".into())));
    assert!(s.take_registration().is_none());
}

#[test]
fn an_existing_okuri_registration_accepts_an_equivalent_spelling() {
    for (original, alternate, lookup, surface, expected) in [
        ("YoNn", "YoXn", "よn", "読", "読ん"),
        ("YoXn", "YoNn", "よx", "読", "読ん"),
        ("YoXn", "YoN'", "よx", "読", "読ん"),
        ("MaTi", "MaChi", "まt", "待", "待ち"),
        ("KanJi", "KanZi", "かんj", "感", "感じ"),
        ("ToHu", "ToFu", "とh", "問", "問ふ"),
        ("TaTya", "TaCha", "たt", "立", "立ちゃ"),
    ] {
        let mut s = Session::new(Engine::Skk, Dictionary::empty());
        for c in original.chars() {
            s.handle(Key::Char(c));
        }
        s.handle(Key::Char(surface.chars().next().unwrap()));
        assert_eq!(s.handle(Key::Enter).commit, expected);
        assert_eq!(s.take_registration(), Some((lookup.into(), surface.into())));
        for c in alternate.chars() {
            s.handle(Key::Char(c));
        }
        assert_eq!(s.handle(Key::Enter).commit, expected, "{alternate}");
        assert!(s.take_registration().is_none());
    }
}

#[test]
fn okuri_aliases_respect_the_typed_key_groups_and_active_rules() {
    let mut d = Dictionary::empty();
    d.import_skk("まt /[ち/待/]/[つ/松/]/");
    let out = convert(&d, "MaChi", false);
    assert_eq!(out.preedit, "▼待ち");
    assert_eq!(out.candidates, ["待"]);
    let mut rules = tsugu_input::Rules::default();
    rules.set("ti", "てぃ");
    let mut s = Session::new(Engine::Skk, d.clone());
    s.set_rules(rules);
    for c in "MaCh".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Char('i')).preedit, "[まc]");
    d.import_skk("まc /町/");
    assert_eq!(convert(&d, "MaChi", false).candidates, ["町"]);
}

#[test]
fn exhausting_an_alias_registers_under_the_typed_initial_only() {
    let mut d = Dictionary::empty();
    d.import_skk("たt /立/\n#まt /#1人待/");
    assert_eq!(convert(&d, "/2maChi", false).preedit, "▼２人待ち");
    let mut s = Session::new(Engine::Skk, d);
    for c in "TaChi".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Space).preedit, "[たc]");
    s.handle(Key::Char('裁'));
    assert_eq!(s.handle(Key::Enter).commit, "裁ち");
    assert_eq!(s.take_registration(), Some(("たc".into(), "裁".into())));
    assert_eq!(convert(s.dictionary(), "TaTi", false).candidates, ["立"]);
}

#[test]
fn registration_replay_recovers_valid_rows_around_damaged_bytes() {
    use std::fs;
    let dir =
        std::env::temp_dir().join(format!("tsugu-registration-replay-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut data = "こうほ\t1\t2\t4\t候補\n".as_bytes().to_vec();
    for _ in 0..512 {
        data.extend_from_slice("こうほ\t0\t0\t0\t候補\nこうほ\t0\t0\t0\t広報\n".as_bytes());
    }
    data.extend_from_slice("こうほ\t0\t0\t0\t".as_bytes());
    data.extend_from_slice(b"\xe3\x81\n");
    data.extend_from_slice(
        "こうほ\t0\t0\t0\t壊\t余分\nこうほ\t0\t0\t0\t後方\r\nこうほ\t0\t0\t0\t候補".as_bytes(),
    );
    fs::write(dir.join("registered.tsv"), &data).unwrap();
    let d = Dictionary::from_profile(&dir).unwrap();
    assert_eq!(fs::read(dir.join("registered.tsv")).unwrap(), data);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        convert(&d, "Kouho", true).candidates,
        ["候補", "後方", "広報"]
    );
    assert_eq!(d.exact("こうほ").len(), 4);
    assert_eq!(d.exact("こうほ")[3].left, 1);
}

#[test]
fn repeated_overlay_import_does_not_multiply_okuri_groups() {
    let mut d = Dictionary::empty();
    let text = "かk /書;文章/[く/描;絵/]/[き/書/]/\nまt /[つ/待/]/\n";
    d.import_skk(text);
    d.compact();
    for _ in 0..5 {
        let export = d.export_skk();
        d.import_skk(&export);
        assert_eq!(d.export_skk(), text);
    }
    d.import_skk("かk /[く/掻;動作/]/");
    assert_eq!(convert(&d, "KaKu", false).candidates, ["描", "掻", "書"]);
    assert!(d.export_skk().contains("[く/掻;動作/]/"));
}

#[test]
fn text_export_deduplicates_pos_variants_without_dropping_annotations() {
    let mut d = Dictionary::empty();
    d.import_mozc("かな\t1\t2\t10\t仮名\nかな\t3\t4\t20\t香奈\nかな\t5\t6\t30\t仮名\n");
    d.import_skk("かな /仮名;文字/香奈;人名/");
    assert_eq!(d.exact("かな").len(), 5);
    assert_eq!(d.export_skk_surfaces(), "かな /仮名/香奈/\n");
    let text = d.export_skk();
    assert_eq!(text, "かな /仮名;文字/香奈;人名/\n");
    let mut restored = Dictionary::empty();
    restored.import_skk(&text);
    assert_eq!(restored.export_skk(), text);
    for id in 7..70 {
        d.import_mozc(&format!("かな\t{id}\t{id}\t40\t香奈\n"));
    }
    d.compact();
    assert_eq!(d.export_skk(), text);
    assert_eq!(d.exact("かな").len(), 68);
}

#[test]
fn registering_two_okuri_preserves_the_preferred_stem_for_each_ending() {
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    for (raw, stem, expected) in [("KaKu", "描", "描く"), ("KaKi", "書", "書き")] {
        let mut out = Output::default();
        for c in raw.chars() {
            out = s.handle(Key::Char(c));
        }
        for _ in 0..out.candidates.len() {
            s.handle(Key::Space);
        }
        for c in stem.chars() {
            s.handle(Key::Char(c));
        }
        assert_eq!(s.handle(Key::Enter).commit, expected);
        assert_eq!(s.take_registration(), Some(("かk".into(), stem.into())));
    }
    let d = s.dictionary();
    assert_eq!(convert(d, "KaKu", false).candidates, ["描", "書"]);
    assert_eq!(convert(d, "KaKi", false).candidates, ["書", "描"]);
    assert_eq!(convert(d, "KaKe", false).candidates, ["書", "描"]);
    assert!(d.exact("かく").is_empty());
    assert!(d.exact("かき").is_empty());

    let exported = d.export_skk();
    let mut imported = Dictionary::empty();
    imported.import_skk(&exported);
    for raw in ["KaKu", "KaKi", "KaKe"] {
        assert_eq!(
            convert(&imported, raw, false),
            convert(d, raw, false),
            "{raw}"
        );
    }
    assert_eq!(imported.export_skk(), exported);
    assert_eq!(d.export_skk_surfaces(), "かk /書/描/\n");
}

#[test]
fn invalid_or_interrupted_okuri_headers_do_not_promote_other_rows() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tsugu-okuri-invalid-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut data = "#okuri-v1\tかk\tく\t描\nかk\t0\t0\t0\t描\n"
        .as_bytes()
        .to_vec();
    for broken in [
        "",
        "かk\t0\t0\t0\t掻",
        "かk\t0\t0\t0\t別\t余分",
        "かk\t0\t0\t0\t別\0",
    ] {
        data.extend_from_slice(
            format!("#okuri-v1\tかk\tく\t別\n{broken}\nかk\t0\t0\t0\t別\n").as_bytes(),
        );
    }
    data.extend_from_slice("#okuri-v1\tかk\tく\t別\n".as_bytes());
    data.extend_from_slice(b"\xff\n");
    data.extend_from_slice("かk\t0\t0\t0\t別\n#okuri-v1\tかk\tく\t別".as_bytes());
    fs::write(dir.join("registered.tsv"), &data).unwrap();
    let d = Dictionary::from_profile(&dir).unwrap();
    assert_eq!(fs::read(dir.join("registered.tsv")).unwrap(), data);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(convert(&d, "KaKu", false).preedit, "▼描く");
    assert_eq!(convert(&d, "KaKi", false).preedit, "▼別き");
}

#[test]
fn replayed_okuri_export_keeps_group_order_annotations_and_quoted_stems() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("tsugu-okuri-export-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("dictionary.skk"),
        "かk /書;文章/[く/掻;動作/]/[き/描;絵/]/\n",
    )
    .unwrap();
    fs::write(
        dir.join("registered.tsv"),
        "#okuri-v1\tかk\tく\t描/画\nかk\t0\t0\t0\t描/画\n#okuri-v1\tかk\tき\t書\nかk\t0\t0\t0\t書\n",
    ).unwrap();
    let mut original = Dictionary::empty().with_overlays(&dir);
    fs::remove_dir_all(dir).unwrap();
    original.compact();
    assert_eq!(
        convert(&original, "KaKu", false).candidates,
        ["描/画", "掻", "書"]
    );
    assert_eq!(
        convert(&original, "KaKi", false).candidates,
        ["書", "描", "描/画"]
    );
    let text = original.export_skk();
    assert!(text.contains("書;文章"));
    assert!(text.contains("[く/掻;動作/]/[き/描;絵/]/"));
    let mut migrated = Dictionary::empty();
    for _ in 0..3 {
        migrated.import_skk(&text);
        original.import_skk(&text);
        assert_eq!(original.export_skk(), text);
        assert_eq!(migrated.export_skk(), text);
        for raw in ["KaKu", "KaKi", "KaKe"] {
            assert_eq!(
                convert(&migrated, raw, false),
                convert(&original, raw, false)
            );
        }
    }
}

#[test]
fn custom_okuri_separator_cannot_escape_the_exported_group() {
    let mut rules = tsugu_input::Rules::default();
    rules.set("ku", "く/別");
    let mut s = Session::new(Engine::Skk, Dictionary::empty());
    s.set_rules(rules.clone());
    for c in "KaKu描".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Enter).commit, "描く/別");
    let text = s.dictionary().export_skk();
    assert!(text.contains(r#"[(concat "く\057別")/描/]/"#));
    let mut d = Dictionary::empty();
    d.import_skk(&text);
    assert_eq!(d.export_skk(), text);
    assert_eq!(d.exact("かk").len(), 1);
    d.insert("かk", "書", 0);
    let mut restored = Session::new(Engine::Skk, d);
    restored.set_rules(rules);
    for c in "KaKu".chars() {
        restored.handle(Key::Char(c));
    }
    assert_eq!(restored.handle(Key::Enter).commit, "描く/別");
}

#[test]
fn nasal_aliases_respect_groups_and_override_rules() {
    let mut d = Dictionary::empty();
    d.import_skk("よn /読/[ん/詠/]/");
    assert_eq!(convert(&d, "YoXn", false).candidates, ["詠", "読"]);
    let mut rules = tsugu_input::Rules::default();
    rules.set("xn", "ぬ");
    let mut s = Session::new(Engine::Skk, d.clone());
    s.set_rules(rules);
    for c in "YoX".chars() {
        s.handle(Key::Char(c));
    }
    // The configured ぬ can use nu, but must not promote the ん group.
    assert_eq!(s.handle(Key::Char('n')).preedit, "▼読ぬ");
    d.import_skk("よx /呼/");
    assert_eq!(convert(&d, "YoXn", false).candidates, ["呼"]);
    let mut d = Dictionary::empty();
    d.import_skk("よx /読/[ん/詠/]/");
    assert_eq!(convert(&d, "YoN", true).candidates, ["詠", "読"]);
    let mut rules = tsugu_input::Rules::default();
    rules.set("xn", "");
    let mut s = Session::new(Engine::Skk, d);
    s.set_rules(rules);
    for c in "YoN".chars() {
        s.handle(Key::Char(c));
    }
    assert_eq!(s.handle(Key::Space).preedit, "[よn]");
}
