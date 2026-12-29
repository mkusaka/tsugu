# Performance ledger

A release build on a shared Linux x86-64 host is an engineering baseline. It
does not sign off the Apple Silicon targets. Background builds and solver
runs caused substantial variance. Re-run on the target with a quiet machine.

| Path | Target | Local evidence | Open question |
|---|---|---|---|
| Key handling p99 | <1 ms | Median of five runs, standard 4.86 µs, SKK 0.94 µs, mixed 9.01 µs | End-to-end IMK dispatch and drawing |
| Romanization p99 | <100 µs | Run the percentile bench below | Custom input rules and long edits |
| Dictionary lookup p95 | <1 ms | Compact 200k synthetic readings 4.27 µs | Cold pages on target |
| Dictionary conversion p95 | <5 ms | Same 200k fixture 59.87 µs | Full matrix, longer readings |
| Neural conversion p95 | <50 ms | A warm zenz-v2 generation took about 263 ms | CPU misses on this host, GPU unmeasured |
| Phrase memory p95 | <5 ms | 26.99 µs for 1M exact hits in SQLite | Includes neither IPC nor client rendering |
| First LLM suggestion | 100–200 ms | 1.204 s for first Qwen token in one cold-prompt run | Prompt size, hardware, batching |
| IME RSS | <200 MB | Startup test process with mapped dictionary used 22,244 KiB | Complete IME and daemon separately |
| Idle CPU | Close to zero | Listener and workers block without input | Desktop sampling and energy log |

## Reproduction

Use [the input benchmark](../crates/tsugu-input/README.md) for before/after
results, dictionary composition, sample lengths and cold-start methodology.
See [inference](../crates/tsugu-inference/README.md) for quantization, prompts,
accuracy and cache experiments. Use [the Mac trials](../frontends/macos/TRIALS.md)
to collect on-device evidence. The key replay has 20,000 samples per scenario.

```sh
cargo +ohm bench -p tsugu-input --bench input
cargo +ohm bench -p tsugu-input --features bench --bench conversion
cargo +ohm run --release -p tsugu-completion --example history
cargo +ohm run --release -p tsugu-ime --example event_profile
```

## Scoped history

The history example inserts synthetic 14-byte phrase keys into a disposable
SQLite database. It executes indexed, permuted exact hits through the daemon's
memory layer. One warm run used 1,000 warmups then 10,000 samples per size.
Seeding bypasses learning, so the figures exclude spelling signatures, hit
updates, wire encoding and model work.

| Phrases | p50 µs | p95 µs | p99 µs |
| ---: | ---: | ---: | ---: |
| 1,000 | 4.69 | 6.90 | 91.64 |
| 100,000 | 9.38 | 14.82 | 204.76 |
| 1,000,000 | 10.66 | 26.99 | 342.68 |

## Deadlines and quality

The dictionary path works during background model startup. A generation timeout
can yield an already decoded, UTF-8-safe fragment. A stale client must still
discard the reply. A model taking multiple seconds is unsuitable for interactive
use at the default deadline. Never loosen typing latency targets to make a model
appear successful. A local diagnostic run of `python3 tests/model_e2e.py`
deliberately gives the code model 10 s and compiles only an allowlisted result.
The first two requests took 5.72 s and 2.50 s with four workers, excluding load.
These measure the full returned expression through the stdio daemon.
