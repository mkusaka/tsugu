//! Tiny synthetic GGUF files with known behavior. No downloads or test secrets.
use std::cell::Cell;
use std::sync::Arc;
use tsugu_inference::Model;

#[path = "../src/test_gguf.rs"]
mod test_gguf;
use test_gguf::fixture;

#[test]
fn both_architectures_decode_and_stream() {
    for qwen in [false, true] {
        let model = Model::from_bytes(fixture(qwen)).unwrap();
        let mut chunks = Vec::new();
        model
            .stream("input", "", 4, &|| false, |text| {
                chunks.push(text.to_owned())
            })
            .unwrap();
        assert_eq!(chunks, ["x", "x", "x", "x"]);
        assert_eq!(model.complete("input", "", 0, &|| false).unwrap(), "");
        let fim = model.complete("fn ", "() {}", 3, &|| false);
        if qwen {
            assert_eq!(fim.unwrap(), "xxx");
        } else {
            assert!(fim.is_err());
        }
    }
}

#[test]
fn consumer_stop_is_successful_and_does_not_truncate_a_later_stream() {
    let model = Model::from_bytes(fixture(true)).unwrap();
    let scope = model.scoped("A", "python");
    for suffix in ["\n", "\r\n", "  ", "", "more"] {
        let mut value = String::new();
        scope
            .stream_until("test", suffix, 6, &|| false, |piece| {
                value.push_str(piece);
                value.len() == 2
            })
            .unwrap();
        assert_eq!(value, "xx");
        assert_eq!(
            scope.complete("test", suffix, 6, &|| false).unwrap(),
            "xxxxxx"
        );
        assert_eq!(
            scope.stream_until("test", suffix, 6, &|| true, |_| true),
            Err("cancelled".to_owned())
        );
    }
}

#[test]
fn cancelled_stream_does_not_leak_into_next_request() {
    let model = Model::from_bytes(fixture(true)).unwrap();
    let stop = Cell::new(false);
    let mut text = String::new();
    let outcome = model.stream("prefix", "suffix", 16, &|| stop.get(), |piece| {
        text.push_str(piece);
        stop.set(true)
    });
    assert!(outcome.is_err());
    assert_eq!(text, "x");
    assert_eq!(model.complete("other", "", 2, &|| false).unwrap(), "xx");
}

#[test]
fn long_prompt_is_bounded_and_cache_is_per_request() {
    let model = Arc::new(Model::from_bytes(fixture(false)).unwrap());
    let workers: Vec<_> = (1..=4)
        .map(|n| {
            let model = model.clone();
            std::thread::spawn(move || model.complete(&"語".repeat(500), "", n, &|| false).unwrap())
        })
        .collect();
    for (i, worker) in workers.into_iter().enumerate() {
        assert_eq!(worker.join().unwrap(), "x".repeat(i + 1));
    }
}

#[test]
fn teacher_forced_ranking_is_order_independent() {
    let model = Model::from_bytes(fixture(false)).unwrap();
    for options in [["a", "x"], ["x", "a"]] {
        assert_eq!(
            model
                .rerank("", "つぐ", &options.map(str::to_owned), &|| false)
                .unwrap(),
            ["x", "a"]
        );
    }
}
#[test]
fn reject_truncation_and_corrupt_counts() {
    let mut data = fixture(false);
    for i in (0..data.len() - 32).step_by(127) {
        assert!(Model::from_bytes(data[..i].to_vec()).is_err());
    }
    data[8..16].fill(255);
    assert!(Model::from_bytes(data).is_err());
}

#[test]
fn prefix_reuse_requires_both_scope_and_language() {
    let model = Model::from_bytes(fixture(true)).unwrap();
    let count = |scope: &str, language: &str| {
        let calls = Cell::new(0);
        assert_eq!(
            model
                .scoped(scope, language)
                .complete("test", "suffix", 1, &|| {
                    calls.set(calls.get() + 1);
                    false
                })
                .unwrap(),
            "x"
        );
        calls.get()
    };
    let cold = count("A", "rust");
    let warm = count("A", "rust");
    assert!(cold > warm);
    assert_eq!(count("B", "rust"), cold);
    assert_eq!(count("B", "python"), cold);
    assert_eq!(count("B", "python"), warm);
    model.scoped("B", "python").clear();
    assert_eq!(count("B", "python"), cold);
    assert_eq!(count("", "rust"), cold);
    assert_eq!(count("", "rust"), cold);
}
#[test]
fn cancellation_preserves_only_complete_suffix_safe_text() {
    let model = Model::from_bytes(fixture(true)).unwrap();
    let scope = model.scoped("A", "rust");
    let parts = Cell::new(0);
    let mut text = String::new();
    let result = scope.stream("test", "some suffix", 5, &|| parts.get() > 0, |chunk| {
        text.push_str(chunk);
        parts.set(parts.get() + 1);
    });
    assert_eq!(result, Err("cancelled".to_owned()));
    assert_eq!(text, "x");
    assert_eq!(
        scope.complete("test", "some suffix", 3, &|| false).unwrap(),
        "xxx"
    );
    assert_eq!(scope.complete("test", "xx", 3, &|| false).unwrap(), "");
}
#[test]
fn clear_from_callback_invalidates_outstanding_lease() {
    let model = Model::from_bytes(fixture(false)).unwrap();
    let scope = model.scoped("A", "rust");
    scope
        .stream("test", "", 1, &|| false, |_| scope.clear())
        .unwrap();
    let calls = Cell::new(0);
    scope
        .complete("test", "", 1, &|| {
            calls.set(calls.get() + 1);
            false
        })
        .unwrap();
    assert!(calls.get() > 2);
}

#[test]
#[ignore = "requires TSUGU_MODEL and the original Qwen2.5-Coder 0.5B Instruct Q4_K_M GGUF"]
fn qwen_rust_fim_and_incremental_edit() {
    let model =
        Model::load(std::env::var_os("TSUGU_MODEL").expect("model not configured")).unwrap();
    let scope = model.scoped("fixture", "rust");
    let prefix = "fn add(a: i32, b: i32) -> i32 {\n    ";
    let suffix = "\n}\n";
    let body = scope.complete(prefix, suffix, 12, &|| false).unwrap();
    assert_eq!(body, "a + b");
    let edited = format!("{prefix}a");
    let reused = scope.complete(&edited, suffix, 1, &|| false).unwrap();
    scope.clear();
    let fresh = scope.complete(&edited, suffix, 1, &|| false).unwrap();
    assert!(!fresh.is_empty());
    assert_eq!(reused, fresh);
}

#[test]
fn cancelled_prefill_resumes_only_in_the_same_scope() {
    let model = Model::from_bytes(fixture(true)).unwrap();
    let prompt = "a".repeat(48);
    let run = |scope: &str, budget: usize| {
        let checks = Cell::new(0);
        let scoped = model.scoped(scope, "rust");
        let result = scoped.complete(&prompt, "", 1, &|| {
            checks.set(checks.get() + 1);
            checks.get() > budget
        });
        (result, checks.get())
    };
    let (expected, cold) = run("baseline", usize::MAX);
    assert_eq!(expected.as_deref(), Ok("x"));
    // Stop during the final projection, before any text is delivered.
    let (interrupted, _) = run("editor", cold - 3);
    assert_eq!(interrupted.unwrap_err(), "cancelled");
    let (resumed, work) = run("editor", usize::MAX);
    assert_eq!(resumed, expected);
    assert!(work < cold);
    assert_eq!(run("another", usize::MAX).1, cold);
}

#[test]
fn shared_candidate_prefixes_use_fewer_steps_without_reordering_ties() {
    let model = Model::from_bytes(fixture(false)).unwrap();
    let run = |options: [&str; 5], budget: usize| {
        let polls = Cell::new(0);
        let ranked = model.rerank("", "つぐ", &options.map(str::to_owned), &|| {
            polls.set(polls.get() + 1);
            polls.get() > budget
        });
        (ranked, polls.get())
    };
    let shared = ["日本b", "日本x", "日本a", "日本", "日本x"];
    let (result, steps) = run(shared, usize::MAX);
    assert_eq!(
        result.unwrap(),
        ["日本", "日本x", "日本x", "日本b", "日本a"]
    );
    let (_, independent) = run(
        ["aaaaaab", "bbbbbbx", "cccccca", "dddddd", "eeeeeeX"],
        usize::MAX,
    );
    assert!(steps < independent);
    assert_eq!(run(shared, steps / 2).0.unwrap_err(), "cancelled");
}

#[test]
fn rerank_reuses_only_completed_scores_for_the_same_scoped_prompt() {
    let model = Model::from_bytes(fixture(false)).unwrap();
    let run = |doc: &str, language: &str, reading: &str, candidates: [&str; 3], limit| {
        let polls = Cell::new(0);
        let result = model.scoped(doc, language).rerank(
            "",
            reading,
            &candidates.map(str::to_owned),
            &|| {
                polls.set(polls.get() + 1);
                polls.get() > limit
            },
        );
        (result, polls.get())
    };
    let items = ["a", "x", "b"];
    let (cold, cost) = run("doc", "kana", "a", items, usize::MAX);
    assert_eq!(cold.unwrap(), ["x", "a", "b"]);
    let (warm, replay) = run("doc", "kana", "a", ["b", "a", "x"], usize::MAX);
    assert_eq!(warm.unwrap(), ["x", "b", "a"]);
    assert_eq!(replay, items.len() + 2);
    let (changed, partial) = run("doc", "kana", "a", ["a", "c", "x"], usize::MAX);
    assert_eq!(changed.unwrap(), ["x", "a", "c"]);
    assert!(replay < partial && partial < cost);
    for (doc, lang, reading) in [
        ("doc", "kana", "b"),
        ("doc", "other", "b"),
        ("other", "other", "b"),
        ("", "", "b"),
        ("", "", "b"),
    ] {
        assert_eq!(run(doc, lang, reading, items, usize::MAX).1, cost);
    }
    for budget in 0..cost {
        model.scoped("doc", "kana").clear();
        assert_eq!(
            run("doc", "kana", "a", items, budget).0.unwrap_err(),
            "cancelled"
        );
        assert_eq!(
            run("doc", "kana", "a", items, usize::MAX).0.unwrap(),
            ["x", "a", "b"]
        );
    }
}

#[test]
fn conversion_replay_survives_ranking_without_reusing_overwritten_kv() {
    let model = Model::from_bytes(fixture(false)).unwrap();
    let scope = model.scoped("document", "kana");
    let convert = |reading, limit| {
        let checks = Cell::new(0);
        let output = scope
            .convert("", reading, limit, &|| {
                checks.set(checks.get() + 1);
                false
            })
            .unwrap();
        assert_eq!(output, "x".repeat(limit));
        checks.get()
    };
    let cold = convert("かな", 4);
    let warm = convert("かな", 4);
    assert!(warm < cold);
    let candidates = ["xxx", "xxxx"].map(str::to_owned);
    // Interrupt independent candidate scoring after the first forward pass.
    let polls = Cell::new(0);
    let interrupted = scope.rerank("", "かな", &candidates, &|| {
        polls.set(polls.get() + 1);
        polls.get() > 10
    });
    assert_eq!(interrupted.unwrap_err(), "cancelled");
    assert_eq!(convert("かな", 4), warm);
    scope.rerank("", "かな", &candidates, &|| false).unwrap();
    assert_eq!(convert("かな", 4), warm);
    assert!(convert("かな", 2) < warm);
    assert!(convert("かな", 6) > warm);
    assert_eq!(scope.offer("", "かな", &|| false), None);
    assert_eq!(convert("かな", 4), warm);
    assert_eq!(convert("かに", 4), cold);
}

#[test]
fn scoped_completion_advances_under_repeated_short_budgets() {
    let model = Model::from_bytes(fixture(true)).unwrap();
    let scope = model.scoped("doc", "rust");
    for budget in 9..=14 {
        scope.clear();
        let mut complete = false;
        for _ in 0..12 {
            let checks = Cell::new(0);
            let mut text = String::new();
            let result = scope.stream(
                "test",
                "()",
                4,
                &|| {
                    checks.set(checks.get() + 1);
                    checks.get() > budget
                },
                |piece| text.push_str(piece),
            );
            assert!("xxxx".starts_with(&text));
            match result {
                Ok(()) => {
                    assert_eq!(text, "xxxx");
                    complete = true;
                    break;
                }
                Err(error) => assert_eq!(error, "cancelled"),
            }
        }
        assert!(complete, "budget {budget} failed to advance");
        // Reapply suffix filtering on a changed hole, even if the
        // original prompt had a fully verified greedy continuation.
        assert_eq!(scope.complete("test", "xx", 4, &|| false).unwrap(), "");
    }
}
