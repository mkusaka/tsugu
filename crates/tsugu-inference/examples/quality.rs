//! Read JSON [context, reading] pairs on stdin and emit one JSON generation per line.
//! No reference answers enter the model. Generation has no interactive deadline.
//! Pass --offers after the model path to emit null when the confidence gate abstains.
#![forbid(unsafe_code)]

use std::io::{self, BufRead};
use tsugu_inference::Model;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("expected a local model")?;
    let offers = match args.next() {
        None => false,
        Some(flag) if flag == "--offers" && args.next().is_none() => true,
        _ => return Err("expected a model path and optional --offers".into()),
    };
    let model = Model::load(path)?;
    for line in io::stdin().lock().lines() {
        let [context, reading]: [String; 2] = serde_json::from_str(&line?)?;
        let candidate = if offers {
            model
                .scoped("fixture", "kana")
                .offer(&context, &reading, &|| false)
        } else {
            Some(model.convert(&context, &reading, 24, &|| false)?)
        };
        println!("{}", serde_json::to_string(&candidate)?);
    }
    Ok(())
}
