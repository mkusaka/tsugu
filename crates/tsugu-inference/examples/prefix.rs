//! Measure first-token latency across a fixed edit sequence, without project data.
use std::time::Instant;
use tsugu_inference::Model;

fn main() -> Result<(), String> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a local code model")?;
    let model = Model::load(path)?;
    let scoped = model.scoped("fixture", "rust");
    let prompt = "fn add(a: i32, b: i32) -> i32 {\n    ";
    let edited = format!("{prompt}a");
    let suffix = "\n}\n";
    for (label, prefix) in [
        ("cold prompt", prompt),
        ("identical", prompt),
        ("edit", edited.as_str()),
        ("identical edit", edited.as_str()),
    ] {
        let start = Instant::now();
        let token = scoped.complete(prefix, suffix, 1, &|| false)?;
        println!("{label}: {:?}, {token:?}", start.elapsed());
    }
    scoped.clear();
    let start = Instant::now();
    let token = scoped.complete(&edited, suffix, 1, &|| false)?;
    println!("edit after eviction: {:?}, {token:?}", start.elapsed());
    Ok(())
}
