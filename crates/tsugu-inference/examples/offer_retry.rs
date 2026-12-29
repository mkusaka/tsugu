//! Compare an interrupted offer followed by an async retry with an exact
//! replay. Use a fixed checkpoint, since wall-clock deadlines are noisy.
use std::cell::Cell;
use std::time::Instant;
use tsugu_inference::Model;

fn main() -> Result<(), String> {
    for key in ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2"] {
        let model = Model::load(std::env::var_os(key).ok_or("missing fixture")?)?;
        let scoped = model.scoped("offer-retry", "kana");
        for reading in ["にほんご", "へんかん", "きょうはいいてんきです"] {
            let run = |budget| {
                let checks = Cell::new(0);
                let start = Instant::now();
                let result = scoped.offer("", reading, &|| {
                    checks.set(checks.get() + 1);
                    checks.get() > budget
                });
                (result, checks.get(), start.elapsed().as_micros())
            };
            scoped.clear();
            let (reference, checks, _) = run(usize::MAX);
            let mut samples = [vec![], vec![], vec![]];
            for _ in 0..9 {
                scoped.clear();
                let (incomplete, _, first) = run(checks * 3 / 4);
                assert!(incomplete.is_none());
                let (retry, _, second) = run(usize::MAX);
                assert_eq!(retry, reference);
                let (replay, _, third) = run(usize::MAX);
                assert_eq!(replay, reference);
                for (sample, us) in samples.iter_mut().zip([first, second, third]) {
                    sample.push(us);
                }
            }
            let [first, second, third] = samples.map(|mut v| {
                v.sort_unstable();
                v[4]
            });
            println!("{key} {reading} offered={} n=9 median_us interrupted={first} retry={second} replay={third}",reference.is_some());
        }
    }
    Ok(())
}
