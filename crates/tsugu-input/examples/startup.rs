//! One startup per invocation so independent processes can measure peak RSS.
use std::{
    env,
    fs::File,
    hint::black_box,
    io::{self, BufReader},
    time::Instant,
};
use tsugu_input::Dictionary;
fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let path = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let t = Instant::now();
    let dictionary = if mode == "mapped" {
        Dictionary::open(path)?
    } else if mode == "eager" {
        Dictionary::read_from(BufReader::new(File::open(path)?))?
    } else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let load = t.elapsed();
    let first = Instant::now();
    let candidates = dictionary.convert("にほんごにゅうりょく", 16);
    black_box(&candidates);
    println!(
        "load_us={} first_conversion_us={} candidate_count={}",
        load.as_micros(),
        first.elapsed().as_micros(),
        candidates.len()
    );
    #[cfg(target_os = "linux")]
    for line in std::fs::read_to_string("/proc/self/status")?.lines() {
        if line.starts_with("VmRSS:") || line.starts_with("VmHWM:") {
            println!("{line}")
        }
    }
    black_box(dictionary);
    Ok(())
}
