#![forbid(unsafe_code)]
use std::{
    fs::File,
    io::{self, BufWriter, Read, Write},
};
use tsugu_completion::{call, state_dir, Request};
use tsugu_input::{Dictionary, Engine, Key, Session};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut arg = || args.next().ok_or("missing argument");
    let op = arg()?;
    let mut input = String::new();
    match op.as_str() {
        "compile" => {
            let format = arg()?;
            let dest = arg()?;
            io::stdin().read_to_string(&mut input)?;
            let mut dict = Dictionary::empty();
            let n = match format.as_str() {
                "skk" => dict.import_skk(&input),
                "mozc" => dict.import_mozc(&input),
                _ => return Err("expected skk or mozc".into()),
            };
            if n == 0 {
                return Err("no valid entries".into());
            }
            if format=="mozc" {
                if let Some(matrix)=args.next(){
                    dict.import_mozc_connections(&std::fs::read_to_string(matrix)?)?;
                }
            }
            if args.next().is_some(){return Err("unexpected compiler arguments".into())}
            let mut dst=BufWriter::with_capacity(1024*1024,File::create_new(dest)?);
            dict.write_to(&mut dst)?;
            dst.flush()?;
            println!("{n}");
        }
        "ime" | "skk" => {
            let dict = Dictionary::from_profile(&state_dir()?)?;
            let mut session = Session::new(
                if op == "ime" {
                    Engine::Standard
                } else {
                    Engine::Skk
                },
                dict,
            );
            io::stdin().read_to_string(&mut input)?;
            for c in input.chars() {
                let o = session.handle(match c {
                    ' ' => Key::Space,
                    '\n' => Key::Enter,
                    '\t' => Key::Tab,
                    '\x1b' => Key::Escape,
                    '\x08' => Key::Backspace,
                    c => Key::Char(c),
                });
                print!("{}", o.commit);
                if !o.handled {
                    print!("{c}")
                }
            }
            print!("{}", session.flush());
        }
        "check-reconversion" => {
            // Keep the selection and both reference strings off argv and stdout.
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Case {
                selection: String,
                reading: String,
                #[serde(default)]
                moves: String,
                expected: String,
            }
            io::stdin().take(65537).read_to_string(&mut input)?;
            if input.len() > 65536 {
                return Err("oversized reconversion case".into());
            }
            let case: Case = serde_json::from_str(&input).map_err(|_| "invalid reconversion case")?;
            if case.selection.is_empty() || case.selection.encode_utf16().count() > 128
                || case.reading.is_empty() || case.moves.len() > 64 {
                return Err("invalid reconversion case".into());
            }
            let dict = Dictionary::from_profile(&state_dir()?)?;
            let mut session = Session::new(Engine::Standard, dict);
            let initial = session.reconvert(&case.selection);
            let mut matches = initial.commit.is_empty() && session.reading() == case.reading;
            for action in case.moves.bytes() {
                let out = session.handle(match action {
                    b'L' => Key::Left,
                    b'R' => Key::Right,
                    b'U' => Key::Up,
                    b'D' => Key::Down,
                    _ => return Err("invalid reconversion move".into()),
                });
                matches &= out.handled && out.commit.is_empty();
            }
            let end = session.handle(Key::Enter);
            matches &= end.handled && end.commit == case.expected;
            println!("{matches}");
        }
        "rpc" => {
            io::stdin().take(65536).read_to_string(&mut input)?;
            let r: Request = serde_json::from_str(&input)?;
            println!("{}", call(&r)?);
        }
        _ => {
            return Err(
                "usage: tsugu ime | skk | check-reconversion | compile skk OUTPUT | compile mozc OUTPUT [CONNECTION_FILE] | rpc; reads stdin".into(),
            )
        }
    }
    Ok(())
}
