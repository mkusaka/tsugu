//! Compare keyed, offline reference outputs without logging personal input.
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    process::ExitCode,
};
use tsugu_input::{Dictionary, Engine, Key, Session};

fn evaluate(
    fixtures: &str,
    reference: Option<&str>,
    dictionary: Dictionary,
) -> Result<bool, &'static str> {
    let mut expected = HashMap::new();
    if let Some(reference) = reference {
        for row in reference
            .lines()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let (id, value) = row.split_once('\t').ok_or("invalid reference row")?;
            if expected.insert(id, value).is_some() {
                return Err("duplicate reference id");
            }
        }
    }
    let mut seen = HashSet::new();
    let (mut exact, mut matched, mut ref_exact) = (0, 0, 0);
    for row in fixtures
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        let [id, engine, input, gold] = fields.as_slice() else {
            return Err("invalid fixture row");
        };
        if !seen.insert(*id) {
            return Err("duplicate fixture id");
        }
        let mut session = Session::new(Engine::Skk, dictionary.clone());
        let actual = match *engine {
            "standard" => {
                session.handle(Key::Engine(Engine::Standard));
                for c in input.chars() {
                    session.handle(Key::Char(c));
                }
                session.handle(Key::Space);
                session.flush()
            }
            "skk" => {
                let mut value = String::new();
                for c in input.chars() {
                    value.push_str(
                        &session
                            .handle(if c == '_' { Key::Space } else { Key::Char(c) })
                            .commit,
                    );
                }
                value.push_str(&session.flush());
                value
            }
            _ => return Err("unknown engine"),
        };
        exact += usize::from(actual == *gold);
        if reference.is_some() {
            let other = expected.remove(id).ok_or("missing reference id")?;
            matched += usize::from(actual == other);
            ref_exact += usize::from(other == *gold);
        }
    }
    let count = seen.len();
    if count == 0 || !expected.is_empty() {
        return Err("empty fixture or unmatched reference ids");
    }
    println!("Tsugu exact: {exact}/{count}");
    if reference.is_some() {
        println!("Reference exact: {ref_exact}/{count}\nAgreement: {matched}/{count}")
    }
    Ok(exact == count)
}

fn main() -> Result<ExitCode, &'static str> {
    let mut args = env::args_os().skip(1);
    let load = |p| fs::read_to_string(p).map_err(|_| "cannot read evaluation data");
    let fixtures = args.next().map(load).transpose()?;
    let reference = args.next().map(load).transpose()?;
    let dictionary = if let Some(path) = args.next() {
        let bytes = fs::read(path).map_err(|_| "cannot read dictionary")?;
        Dictionary::read_from(bytes.as_slice()).map_err(|_| "invalid dictionary")?
    } else {
        Dictionary::default()
    };
    if args.next().is_some() {
        return Err("usage: compare [fixtures.tsv [reference.tsv [dictionary.bin]]]");
    }
    Ok(
        if evaluate(
            fixtures
                .as_deref()
                .unwrap_or(include_str!("../tests/golden.tsv")),
            reference.as_deref(),
            dictionary,
        )? {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

#[test]
fn differential() {
    let fixture = include_str!("../tests/golden.tsv");
    assert!(evaluate(fixture, None, Dictionary::default()).unwrap());
    assert!(evaluate(
        "a\tstandard\tnihon\t日本",
        Some("a\t二本"),
        Dictionary::default()
    )
    .unwrap());
    assert!(evaluate(fixture, Some("missing\tvalue"), Dictionary::default()).is_err());
}
