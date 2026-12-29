//! A separate reference executable. No Tsugu code or input history is linked.
use cskk::{
    dictionary::CskkDictionary,
    skk_modes::{CompositionMode, InputMode},
    CskkContext,
};
use std::{env, fs, sync::Arc};

fn main() {
    let mut args = env::args().skip(1);
    let fixture = fs::read_to_string(args.next().expect("expected fixture")).unwrap();
    let dictionary = args.next().expect("expected dictionary");
    let assets = args.next().expect("expected CSKK assets");
    for row in fixture.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[1], "skk");
        let dict = CskkDictionary::new_static_dict(&dictionary, "utf-8", true).unwrap();
        let mut context = CskkContext::new_from_specified_paths(
            InputMode::Hiragana,
            CompositionMode::Direct,
            vec![Arc::new(dict)],
            &format!("{assets}/rule/kana_form.toml"),
            &format!("{assets}/rule/ascii_form.toml"),
            &format!("{assets}/rules"),
        );
        let mut keys = String::new();
        for c in fields[2].chars() {
            match c {
                '_' => keys.push_str("space"),
                '/' => keys.push_str("slash"),
                _ if c.is_ascii_alphanumeric() => keys.push(c),
                _ => panic!("unsupported fixture key"),
            }
            keys.push(' ');
        }
        keys.push_str("Return");
        context.process_key_events_string(&keys);
        println!(
            "{}\t{}",
            fields[0],
            context.poll_output().unwrap_or_default()
        );
    }
}
