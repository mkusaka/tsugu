//! Evaluate a fixed Rust completion without reading project source.
#[cfg(feature = "daemon")]
fn main() -> Result<(), String> {
    let path = std::env::args_os().nth(1).ok_or("expected local GGUF")?;
    let model = tsugu_inference::Model::load(path)?;
    let start = std::time::Instant::now();
    let prefix = "fn add(a: i32, b: i32) -> i32 {\n    ";
    let suffix = "\n}\n";
    let mut body = String::new();
    model.stream(prefix, suffix, 12, &|| false, |part| {
        if body.is_empty() {
            eprintln!("First token: {:?}", start.elapsed())
        }
        body.push_str(part);
    })?;
    eprintln!("Elapsed: {:?}", start.elapsed());
    println!("{prefix}{body}{suffix}");
    Ok(())
}
#[cfg(not(feature = "daemon"))]
fn main() {}
