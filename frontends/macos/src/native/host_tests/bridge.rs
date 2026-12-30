//! Main-thread synthetic Foundation bridge benchmark. The existing hosted
//! AppKit probe exercises the real snapshot and rotation logic without an
//! IMK server, a physical keyboard or any document or profile reads.
use super::{candidate_array, panel};
use std::{cell::Cell, hint::black_box, time::Instant};

pub(super) fn hosted_benchmark() {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        || std::env::var("RUNNER_OS").as_deref() != Ok("macOS")
    {
        return;
    }
    for size in [4, 256] {
        trial(size);
    }
}

fn trial(size: usize) {
    const WARM: usize = 32;
    const SAMPLES: usize = 512;
    let values = (0..size)
        .map(|i| format!("合成候補{i}🗾"))
        .collect::<Vec<_>>();
    let presentation = panel::Presentation::default();
    let builds = Cell::new(0);
    let mut rebuilt = Vec::with_capacity(SAMPLES);
    let mut repeated = Vec::with_capacity(SAMPLES);
    for step in 0..WARM + SAMPLES {
        let selected = step % size;
        let read = || {
            presentation
                .snapshot(false, || {
                    builds.set(builds.get() + 1);
                    candidate_array(black_box(&values), selected)
                })
                .expect("active presentation")
        };
        // Include retirement of the previous ticket and creation of the next
        // immutable NSArray. The second read must retain that exact array.
        let start = Instant::now();
        presentation.claim();
        let new = black_box(read());
        let first_ns = start.elapsed().as_nanos();
        let start = Instant::now();
        let cached = black_box(read());
        let cached_ns = start.elapsed().as_nanos();
        assert_eq!(builds.get(), step + 1);
        assert!(std::ptr::eq(&*new, &*cached));
        assert_eq!(new.len(), size);
        // Validate the selected-first order outside both timed intervals.
        for index in [0, size - 1, (size - selected) % size] {
            assert_eq!(
                new.objectAtIndex(index).to_string(),
                values[(selected + index) % size]
            );
        }
        if step >= WARM {
            rebuilt.push(first_ns);
            repeated.push(cached_ns);
        }
    }
    assert!(presentation.release());
    assert!(presentation
        .snapshot(false, || panic!("released ticket"))
        .is_none());
    let arch = std::env::consts::ARCH;
    let debug = cfg!(debug_assertions);
    for (path, mut times) in [("new-ticket", rebuilt), ("same-ticket", repeated)] {
        times.sort_unstable();
        let percentile = |p: usize| times[(times.len() * p).div_ceil(100) - 1];
        println!(
            "AppKit candidate bridge arch={arch} debug={debug} size={size} path={path} warmup={WARM} n={SAMPLES} p50_ns={} p95_ns={}",
            percentile(50),
            percentile(95)
        );
    }
}
