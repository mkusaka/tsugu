//! Offline smoke test. Never echo the path or any user-supplied text.
use std::time::Instant;
use tsugu_inference::Model;

fn main() -> Result<(), String> {
    let started = Instant::now();
    let model = Model::load(
        std::env::args_os()
            .nth(1)
            .ok_or("supply a local GGUF model")?,
    )?;
    println!("Load: {:?}", started.elapsed());
    for reading in ["にほんご", "きょうはいいてんきです", "へんかん", "にほんご"]
    {
        let start = Instant::now();
        let text = model.convert("", reading, 24, &|| false)?;
        println!("{reading} -> {text} ({:?})", start.elapsed());
    }
    let start = Instant::now();
    let candidates = ["変換", "返還", "へんかん"].map(str::to_string);
    let ranked = model.rerank("日本語入力の", "へんかん", &candidates, &|| false)?;
    println!("Ranked: {ranked:?} ({:?})", start.elapsed());
    Ok(())
}
