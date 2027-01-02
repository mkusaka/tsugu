//! Test-only differential probe. Each backend runs in a separate process so
//! environment selection is isolated and two models never occupy RAM together.
use crate::{Cache, Model};
use std::process::Command;
mod ranking_time;

#[cfg(all(
    target_os = "macos",
    target_arch = "aarch64",
    any(feature = "metal", feature = "accelerate")
))]
use std::sync::atomic::Ordering;
#[cfg(all(
    target_os = "macos",
    target_arch = "aarch64",
    any(feature = "metal", feature = "accelerate")
))]
static CALLS: [std::sync::atomic::AtomicUsize; 2] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

// Called only after a successful hardware projection, never on CPU fallback.
#[cfg(all(
    target_os = "macos",
    target_arch = "aarch64",
    any(feature = "metal", feature = "accelerate")
))]
pub(crate) fn projected(batch: usize) {
    CALLS[usize::from(batch == 1)].fetch_add(1, Ordering::Relaxed);
}

const TEST: &str = "backend_parity::real_backend_parity";
const CHILD: &str = "TSUGU_PARITY_FIXTURE";
const MARKER: &str = "TSUGU_DISTRIBUTIONS=";
pub(super) const FIXTURES: [&str; 3] = ["TSUGU_ZENZ_V1", "TSUGU_ZENZ_V2", "TSUGU_MODEL"];

pub(super) fn fixture(key: &str) -> (Model, Vec<usize>) {
    fixture_with_storage(
        key,
        std::env::var("TSUGU_PARITY_PAGED").as_deref() == Ok("1"),
    )
}

fn fixture_with_storage(key: &str, paged: bool) -> (Model, Vec<usize>) {
    assert!(FIXTURES.contains(&key));
    let path = std::env::var_os(key).expect("missing parity fixture");
    let model = if paged {
        // The verified fixtures fit in RAM. Exercise the large-file path
        // without padding or copying them, even with preparation enabled.
        use std::{
            io::Read,
            sync::{Arc, Mutex},
        };
        let mut handle = std::fs::File::open(path).unwrap();
        let size = usize::try_from(handle.metadata().unwrap().len()).unwrap();
        let mut header = vec![0; size.min(32 << 20)];
        handle.read_exact(&mut header).unwrap();
        let source = crate::gguf::Source::Paged(Arc::new(Mutex::new(handle)));
        let parsed = crate::gguf::File::parse_header(&header, source, size).unwrap();
        drop(header);
        let model = Model::from_file(parsed).unwrap();
        assert_eq!(model.prepared_bytes(), 0);
        model
    } else {
        Model::load(path).unwrap()
    };
    let ids = if key == "TSUGU_MODEL" {
        let [pre, suf, mid] = model.tokenizer.fim.unwrap();
        let mut ids = vec![pre];
        ids.extend(
            model
                .tokenizer
                .encode("fn add(a: i32, b: i32) -> i32 {\n    "),
        );
        ids.push(suf);
        ids.extend(model.tokenizer.encode("\n}\n"));
        ids.push(mid);
        ids
    } else {
        model
            .tokenizer
            .encode(&model.kana_prompt.build("", "にほんご").unwrap())
    };
    assert!((2..=crate::PREFILL_TILE).contains(&ids.len()));
    (model, ids)
}

fn distributions(key: &str) -> Vec<Vec<f32>> {
    let (model, ids) = fixture(key);
    let mut cache = Cache::default();
    let mut rows = vec![model
        .scoped("", "")
        .prefill(&ids, &mut cache, &|| false)
        .unwrap()];
    let mut text = Vec::new();
    for step in 0..4 {
        let id = argmax(&rows[step]);
        if id == model.tokenizer.eos {
            break;
        }
        text.extend_from_slice(&model.tokenizer.pieces[id]);
        if step < 3 {
            rows.push(model.decoder.step(id, &mut cache, true, &|| false).unwrap());
        }
    }
    assert_eq!(rows.len(), 4);
    if key == "TSUGU_MODEL" {
        assert!(text.starts_with(b"a + b"));
    } else {
        assert_eq!(text, "日本語".as_bytes());
        assert_eq!(argmax(&rows[3]), model.tokenizer.eos);
    }
    #[cfg(all(
        target_os = "macos",
        target_arch = "aarch64",
        any(feature = "metal", feature = "accelerate")
    ))]
    if std::env::var("TSUGU_BACKEND").unwrap() != "cpu" {
        let [prefill, decode] = CALLS.each_ref().map(|c| c.load(Ordering::Relaxed));
        // One prefill tile, three decoding passes and four output heads.
        // Each zenz block has four projections. Qwen has seven, but its
        // 896 x 128 K/V matrices are below the Metal dispatch threshold.
        let backend = std::env::var("TSUGU_BACKEND").unwrap();
        let projections = match (key, backend.as_str()) {
            ("TSUGU_MODEL", "metal") => 24 * 5,
            ("TSUGU_MODEL", "accelerate") => 24 * 7,
            _ => 12 * 4,
        };
        assert_eq!(
            [prefill, decode],
            [projections, 3 * projections + 4],
            "unexpected CPU fallback in {backend} on {key}"
        );
        eprintln!(
            "{key} {backend} successful hardware projections batch={prefill} single={decode}"
        );
    }
    if key != "TSUGU_MODEL" && std::env::var("TSUGU_PARITY_PAGED").as_deref() != Ok("1") {
        let backend = std::env::var("TSUGU_BACKEND").unwrap();
        model.decoder.check_zenz_resumption(key, &ids, &backend);
        #[cfg(all(
            target_os = "macos",
            target_arch = "aarch64",
            any(feature = "metal", feature = "accelerate")
        ))]
        if backend != "cpu" {
            // Beyond the original 48 + 148, three complete prefills,
            // a fourth stopped after the last QKV, and three next tokens.
            let calls = CALLS.each_ref().map(|c| c.load(Ordering::Relaxed));
            assert_eq!(
                calls,
                [48 + 3 * 48 + 45, 148 + 3 * 50],
                "unexpected fallback or repeated projection in {backend} resume on {key}"
            );
        }
    }
    rows
}

pub(super) fn argmax(row: &[f32]) -> usize {
    row.iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap()
        .0
}

fn run(key: &str, backend: &str, mib: usize) -> Vec<Vec<f32>> {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            TEST,
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, key)
        .env(
            "TSUGU_BACKEND",
            if backend == "paged" { "cpu" } else { backend },
        )
        .env(
            "TSUGU_PARITY_PAGED",
            if backend == "paged" { "1" } else { "0" },
        )
        .env("TSUGU_PREPARE_MIB", mib.to_string())
        .output()
        .unwrap();
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{key} {backend} failed");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let rows = stdout
        .split_once(MARKER)
        .expect("missing child report")
        .1
        .lines()
        .next()
        .unwrap();
    serde_json::from_str(rows).unwrap()
}

pub(super) fn compare(key: &str, backend: &str, reference: &[Vec<f32>], actual: &[Vec<f32>]) {
    assert_eq!(actual.len(), reference.len());
    let mut peak = 0f32;
    let mut total = 0f64;
    let mut n = 0;
    for (step, (a, b)) in reference.iter().zip(actual).enumerate() {
        assert_eq!(a.len(), b.len());
        assert_eq!(argmax(a), argmax(b), "{key} {backend} step {step}");
        for (x, y) in a.iter().zip(b) {
            if backend == "paged CPU" {
                assert_eq!(x.to_bits(), y.to_bits(), "{key} paged CPU step {step}");
            }
            let d = (x - y).abs();
            assert!(d.is_finite());
            peak = peak.max(d);
            total += f64::from(d).powi(2);
            n += 1;
        }
    }
    let rms = (total / f64::from(n)).sqrt();
    println!("{key} reference vs {backend} n={n} max_abs={peak:.7} rms={rms:.7}");
    assert!(
        peak < 0.02 && rms < 0.002,
        "{key} {backend} logits diverged"
    );
}

#[test]
#[ignore = "requires public zenz-v1, zenz-v2 and Qwen GGUF fixtures"]
fn real_backend_parity() {
    if let Ok(key) = std::env::var(CHILD) {
        println!(
            "{MARKER}{}",
            serde_json::to_string(&distributions(&key)).unwrap()
        );
        return;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
    let metal = tsugu_apple::PackedMatrix::device_available();
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64", feature = "metal")))]
    let metal = false;
    #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "metal"))]
    if !metal {
        eprintln!("SKIP Metal parity: system_default reported no Metal device");
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64", feature = "metal")))]
    eprintln!("SKIP Metal parity: requires Apple Silicon and metal feature");
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate")))]
    eprintln!("SKIP Accelerate parity: requires Apple Silicon and accelerate feature");
    for key in FIXTURES {
        let reference = run(key, "cpu", 0);
        compare(key, "paged CPU", &reference, &run(key, "paged", 384));
        let prepared = run(key, "cpu", if key == "TSUGU_MODEL" { 128 } else { 256 });
        compare(key, "prepared CPU", &reference, &prepared);
        #[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "accelerate"))]
        compare(key, "accelerate", &reference, &run(key, "accelerate", 2048));
        if metal {
            compare(key, "metal", &reference, &run(key, "metal", 0));
        }
    }
}

#[test]
#[ignore = "requires Qwen GGUF, measures short paged output retries"]
fn interrupted_paged_qwen_logits() {
    use std::{cell::Cell, time::Instant};
    let (model, ids) = fixture_with_storage("TSUGU_MODEL", true);
    let scope = model.scoped("paged", "rust");
    let expected = scope
        .prefill(&ids, &mut Cache::default(), &|| false)
        .unwrap();
    let start = Instant::now();
    // 24 layers with four checks each, then two vocabulary tiles. After
    // cancellation each call can afford only two additional tile reads.
    for attempt in 1..=10 {
        let budget = if attempt == 1 { 98 } else { 2 };
        let count = Cell::new(0);
        match scope.acquire(ids.clone(), &|| {
            count.set(count.get() + 1);
            count.get() > budget
        }) {
            Err(error) => assert_eq!(error, "cancelled"),
            Ok(lease) => {
                let scores = &lease.entry.as_ref().unwrap().logits;
                assert!(attempt > 1);
                assert_eq!(scores.len(), expected.len());
                assert!(scores
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits()));
                println!(
                    "paged Qwen attempts={attempt} logits={} total_us={}",
                    scores.len(),
                    start.elapsed().as_micros()
                );
                return;
            }
        }
    }
    panic!("paged output failed to advance");
}

#[test]
#[ignore = "requires the pinned Palace-9 checkpoint, Python 3 and NumPy"]
fn palace_moe_reference() {
    let Some(path) = std::env::var_os("TSUGU_MOE") else {
        eprintln!("Set TSUGU_MOE to Palace-9 model.safetensors to compare MoE logits.");
        return;
    };
    let path = std::path::Path::new(&path);
    assert_eq!(path.file_name().unwrap(), "model.safetensors");
    let oracle = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/moe_reference.py"
        ))
        .arg(path.parent().unwrap())
        .env("OPENBLAS_NUM_THREADS", "1")
        .output()
        .expect("Python 3 required");
    assert!(
        oracle.status.success(),
        "{}",
        String::from_utf8_lossy(&oracle.stderr)
    );
    let cases: Vec<(String, Vec<usize>, Vec<f64>)> =
        serde_json::from_slice(&oracle.stdout).unwrap();
    assert_eq!(cases.len(), 18);
    let model = Model::load(path).unwrap();
    assert_eq!(model.prepared_bytes(), 0);
    let scoped = model.scoped("palace", "moves");
    let mut peak = 0f64;
    for (history, expected_ids, expected) in cases {
        // This checkpoint's raw-history contract explicitly prefixes BOS.
        let mut ids = vec![model.tokenizer.bos.unwrap()];
        ids.extend(model.tokenizer.encode(&history));
        assert_eq!(ids, expected_ids);
        let scores = model
            .decoder
            .batch(&ids, &mut Cache::default(), true, &|| false)
            .unwrap();
        assert_eq!(scores.len(), 261);
        assert_eq!(expected.len(), scores.len());
        for (&actual, &reference) in scores.iter().zip(&expected) {
            let delta = (f64::from(actual) - reference).abs();
            assert!(delta < 0.001, "{history} {actual} vs {reference}");
            peak = peak.max(delta);
        }
        let best = expected
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert_eq!(argmax(&scores), best);
        if history == "a" {
            assert_eq!(model.tokenizer.pieces[best], b"e");
        }
        if history == "aa" {
            assert_eq!(model.tokenizer.pieces[best], b"!");
        }
        let mut cache = Cache::default();
        let mut last = Vec::new();
        for &id in &ids {
            last = model.decoder.step(id, &mut cache, true, &|| false).unwrap();
        }
        assert!(last
            .iter()
            .zip(&expected)
            .all(|(&x, y)| (f64::from(x) - y).abs() < 0.001));
        assert_eq!(argmax(&last), best);
        scoped.clear();
        let mut retries = 0;
        loop {
            let polls = std::cell::Cell::new(0);
            match scoped.acquire(ids.clone(), &|| {
                polls.set(polls.get() + 1);
                polls.get() > 2
            }) {
                Err(error) => {
                    assert_eq!(error, "cancelled");
                    retries += 1;
                    assert!(retries < 64);
                }
                Ok(lease) => {
                    assert!(retries > 0);
                    assert_eq!(lease.entry.as_ref().unwrap().logits, scores);
                    break;
                }
            }
        }
    }
    println!("Palace-9 histories=18 logits=4698 max_abs={peak:.8}");
}
