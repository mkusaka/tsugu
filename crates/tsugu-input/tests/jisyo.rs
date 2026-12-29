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
