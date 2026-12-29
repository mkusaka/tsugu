#![forbid(unsafe_code)]
use std::{
    fs::File,
    io::{self, Read},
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
            dict.write_to(File::create_new(dest)?)?;
            println!("{n}");
        }
        "ime" | "skk" => {
            let path = state_dir()?.join("dictionary.bin");
            let dict = if path.exists() {
                Dictionary::read_from(File::open(path)?)?
            } else {
                Dictionary::default()
            };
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
        "rpc" => {
            io::stdin().take(65536).read_to_string(&mut input)?;
            let r: Request = serde_json::from_str(&input)?;
            println!("{}", call(&r)?);
        }
        _ => {
            return Err(
                "usage: tsugu ime | skk | compile (skk|mozc) OUTPUT | rpc; reads stdin".into(),
            )
        }
    }
    Ok(())
}
