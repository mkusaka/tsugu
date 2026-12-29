//! Read JSON [context, reading] pairs on stdin and emit one JSON generation per line.
//! No reference answers enter the model. Generation has no interactive deadline.
#![forbid(unsafe_code)]

use std::io::{self, BufRead};
use tsugu_inference::Model;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let model = Model::load(std::env::args_os().nth(1).ok_or("expected a local model")?)?;
    for line in io::stdin().lock().lines() {
        let [context, reading]: [String; 2] = serde_json::from_str(&line?)?;
        let candidate = model.convert(&context, &reading, 24, &|| false)?;
        println!("{}", serde_json::to_string(&candidate)?);
    }
    Ok(())
}
