# Implementation log

Work in progress. The milestone numbers refer to the gates in [design](design.md).
Use [the personal trial sequence](personal-input-spec.md) before claiming daily usability.

| Stage | Implemented | Evidence still needed |
| --- | --- | --- |
| M0 | Cargo workspace, CI definitions, local replay and benchmarks | CI run and larger reference corpus |
| M1 | Rust IMK server, candidates, bundle and per-client state | Actual input-source activation across applications |
| M2–3 | Editable composition, SKK/Mozc imports, compact dictionary and registration overlay | Large real lexicon RSS and cold startup |
| M4–5 | Weighted conversion, segmentation, prediction, keyboard editing | Comparative quality and daily writing |
| M6 | Explicit frequency learning, scoped history and reset | Longitudinal personalization |
| M7 | Independent SKK state and registration | Extended behavior comparison and live use |
| M8–9 | GGUF CPU inference, zenz conversion and reranking | Throughput on Apple Silicon and accuracy gains on held-out data |
| M10 | Opt-in app-scoped completion, candidate panel and partial acceptance | Application compatibility and adoption rate |
| M11 | Inline provider, symbol context, Tree-sitter Rust, FIM, Unix socket | Full editor run, related files, type resolution |
| M12–13 | Synthetic goldens, event stress, bounded proof and fuzz targets, E2E | Extended verification, mutation coverage and desktop runs |
| M14 | Lookup and conversion microbenchmarks, registration optimization | Power, CPU, Metal and Accelerate comparisons on real hardware |
| M15 | Bundle, install, upgrade, rollback and daemon management | Full recovery rehearsal on macOS |
| M16 | Trial protocol | All daily-use and release gates remain open |

## Experiments

- See [input measurements](../crates/tsugu-input/README.md) for the 200k-entry
  synthetic benchmark and the cost of dictionary mutation.
- The initial Linux sandbox denied AF_UNIX socket creation. The alternate
  `TSUGU_STDIO=1 python3 tests/e2e.py` path exercises the same request handlers
  and SQLite persistence. Socket isolation and concurrency still require the
  default test path on an unrestricted host. Do not report stdio as UDS latency.
- Keep model weights, local logs, user paths, personal corpora and application
  allowlists out of Git. Report aggregate measurements with platform, input
  length, model precision, sample count and cold/warm distinction.
