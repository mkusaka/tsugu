//! Seed a disposable on-disk history and sample the same path as daemon requests.
#[cfg(feature = "daemon")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, os::unix::fs::DirBuilderExt, time::Instant};
    use tsugu_completion::{memory::Memory, Request};
    let dir = std::env::temp_dir().join(format!("tsugu-history-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let path = dir.join("history.db");
    let request = Request {
        op: "complete".into(),
        scope: "synthetic".into(),
        language: "text".into(),
        ..Default::default()
    };
    let memory = Memory::open(&path)?;
    let mut db = rusqlite::Connection::open(&path)?;
    let mut previous = 0;
    for count in [1000, 100000, 1000000] {
        let tx = db.transaction()?;
        {
            let mut insert =
                tx.prepare("INSERT INTO memory VALUES('synthetic','text',?,'continuation',1)")?;
            for n in previous..count {
                insert.execute([format!("phrase{n:08}")])?;
            }
        }
        tx.commit()?;
        previous = count;
        let mut samples = Vec::with_capacity(10000);
        for i in 0..11000u64 {
            let r = Request {
                prefix: format!("phrase{:08}", i * 104729 % count),
                ..request.clone()
            };
            let now = Instant::now();
            let found = memory.apply(&r)?;
            let elapsed = now.elapsed();
            assert_eq!(found.as_deref(), Some("continuation"));
            if i >= 1000 {
                samples.push(elapsed)
            }
        }
        samples.sort_unstable();
        println!(
            "{count} records, p50 {:?}, p95 {:?}, p99 {:?}, bytes {}",
            samples[4999],
            samples[9499],
            samples[9899],
            fs::metadata(&path)?.len()
        );
    }
    Ok(())
}
#[cfg(not(feature = "daemon"))]
fn main() {}
