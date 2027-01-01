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

## Completion replay and first-token latency

A follow-up on a shared Linux x86-64 EPYC 9V74 VM used Ohm 1.100.0-18,
mold, release optimization and four Rayon workers. Builds were active on
the host. The Qwen Q4_K_M fixture and zenz-v2 Q5_K_M inputs are documented
in the [inference tests](../crates/tsugu-inference/README.md).

| Path | Observed time |
| --- | ---: |
| Qwen first token, new prompt after load | 838.3 ms |
| Same prompt, reusing logits | 184.4 µs |
| One extra letter before the suffix, model inference | 284.6 ms |
| Same edited prompt after clearing model cache | 644.9 ms |
| Full add expression through stdio, new prompt after load | 2.494 s |
| Identical expression from daemon replay | About 1 ms |
| Matching one-letter edit, daemon replay, 100 samples | p50 177.8 µs, p95 607.2 µs |

Run `python3 tests/model_e2e.py` with the documented model for the last
three rows. The diagnostic uses a 10 s deadline and compiles only the
allowlisted expression. These rows exclude IMK rendering, editor debounce
and model loading. The default interactive timeout can expire before the
first complete expression arrives. The replay speedup applies only when
a complete answer is already available.

Four zenz-v2 conversions took 297, 474, 223 and 167 ms in the example.
The 50 ms neural target and the 100–200 ms cold completion target remain open.

## Dictionary response under neural load

Run `python3 tests/kana_e2e.py` with both documented zenz variables and
a release daemon. Each version receives 40 alternating synthetic readings
after loading and 40 more after recording a personal choice. The harness
checks candidate membership, duplicates, reset, unload and preference bypass.

The original callback-only cutoff checked the clock between operations.
A single projection could run past it. The server now lets one worker rank
candidates, queues at most one other job and waits up to 40 ms from request
acceptance. This leaves nominal headroom within the 50 ms IMK budget. The
dictionary lookup, history lock, OS scheduling and transport can still take
longer. A delayed reply cannot become the next request's result.

| Linux stdio trial | V1 warm p95 (ms) | V2 warm p95 (ms) |
| --- | ---: | ---: |
| Previous cooperative cutoff | 61.526 | 59.553 |
| Bounded worker, first trial | 41.956 | 43.118 |
| Bounded worker, repeat | 55.247 | 63.107 |
| Bounded worker, third trial | 40.770 | 45.012 |
| Request-thread disconnect detection | 41.273 | 48.113 |

All measured lists matched the dictionary ordering. This is fallback evidence.
It does not demonstrate that neural ranking completed or improved quality.
Two more Qwen daemon runs with a 10 s diagnostic budget took 1.118 and
1.955 seconds for the full expression, with typed-prefix replay p95 of
248.4 and 340.0 µs respectively.

## Apple Silicon hosted measurements

[macOS 26 ARM64 job](https://github.com/mkusaka/tsugu/actions/runs/52575062193/job/162676963471)
used an Apple M1 (Virtual), stock Cargo, release optimization and synthetic
input. The validation branch used the source at `1694d684` with a different
workflow. The first dictionary and input replay took 1.079 ms. The following
warm event measurements use 20,000 timed keys after 1,000 warm-up events.
They exclude client IPC and window drawing.

| Event path | p50 µs | p95 µs | p99 µs |
| --- | ---: | ---: | ---: |
| Standard | 0.667 | 4.292 | 4.459 |
| SKK | 0.458 | 0.750 | 0.916 |
| Mixed | 0.750 | 6.625 | 7.209 |

The separate input benchmark used 200,000 synthetic readings. The compact
index returned exact hits at 3.708 µs p95 and converted the sample at
62.292 µs p95. Romanization took 5.084 µs p99. The process suite measured
a warm history lookup through the Unix socket at 221.3 µs p95.

### Model experiments

Each row requested one backend for the release examples, with four Rayon
workers. The Qwen2.5-Coder 0.5B Q4_K_M prompt asks for a Rust add expression.
Measurements end at the first token after loading. The zenz-v2 Q5_K_M
column covers the four complete conversions in the example.

| Requested backend | Qwen new prompt ms | Identical ms | One-letter edit ms | zenz-v2 range ms |
| --- | ---: | ---: | ---: | ---: |
| CPU | 1485.05 | 0.368 | 245.00 | 112.1–843.1 |
| Accelerate | 378.64 | 0.482 | 367.84 | 136.2–640.2 |
| Metal | 1478.78 | 0.806 | 525.09 | 361.2–1095.3 |

All three produced the expected text. Eligible projections can fall back to
CPU. The backend label alone cannot establish GPU utilization. Accelerate
improved the first Qwen prompt in this trial but lost to CPU on the edit.
Keep the backend configurable and repeat on the target Mac before selecting
a new default. The 50 ms neural and 200 ms first-token targets remain open.

The daemon's 40 warm requests per version returned the full dictionary order.
V1 and V2 p95 were 43.883 and 45.158 ms with deadline fallback and 0.078
and 0.077 ms with a saved preference. These figures do not measure neural
quality. The hosted job cannot establish desktop acceptance, energy, idle
CPU or installed IME memory usage.

## Projection, tokenization and memory experiments

On a shared x86-64 Linux executor with Ohm release builds and mold, the
one-token projection benchmark compared 31 alternating pairs for 3072 × 768
matrices. These are serial kernel medians in microseconds. Run
`cargo +ohm test --release --locked -p tsugu-inference --lib --features probes -- projection_tests --include-ignored --test-threads=1 --nocapture`
with `CARGO_PROFILE_RELEASE_LTO=false` to repeat the comparison.

| Format | Earlier | Specialized |
| --- | ---: | ---: |
| Q8_0 | 1191 | 1033 |
| Q4_K | 1337 | 761 |
| Q5_K | 1890 | 828 |
| Q6_K | 2226 | 1258 |

An isolated Qwen tokenizer comparison used 100 warmups and 300 timed
pairs on 7040 bytes of Rust source. Exact token IDs matched. The median
fell from 1318 to 667 µs and p95 from 2888 to 1708 µs. A 36-byte prefix
fell from 4.06 to 2.56 µs median in 5000 pairs. The repeated-piece cache
lives for one encode call. A separate 31-pair test of normalization over
24 layers fell from 47.71 to 43.85 µs median for a single token. Batch
timing varied in both directions. Neither test includes the full decoder.

The [resident matrix option](../crates/tsugu-inference/README.md#resident-projection-experiment)
allocated 379,748,352 bytes per zenz checkpoint. Both passed independent
logit comparisons within 0.001. At a 2048 MiB budget, Qwen allocated
1,975,844,864 bytes of decoded matrices before the test process was killed.
At 768 MiB it completed with 805,109,760 bytes of decoded matrices. Fresh
FIM first token median was 854 ms over three trials on the shared executor.
These are pressure smoke tests, too small to compare tail latency. Keep
the option disabled by default.

## Scoped correction at 100,000 rows

Run `python3 tests/history_perf.py` with a release daemon. The fixture has
100,000 memory entries, 100,000 context associations and 852,300 deletion
signatures under one synthetic app and language. The original query scanned
scoped memory once per signature. The table below records the change to start the
join at the signature index and reuse its prepared statement. A covering
context index avoids a temporary sort.

| Stdio request | Before median (3 samples) | After median (100 samples) |
| --- | ---: | ---: |
| Typo match | 1015.143 ms | 0.354 ms |
| No match | 334.827 ms | 0.125 ms |

These shared Linux timings include IPC and concurrent builds. The typo hit
p95 was 5.133 ms. Context p95 was 0.096 ms and learned dictionary conversion
p95 was 0.868 ms. Adding the context index grew the test database from
46,538,752 to 51,007,488 bytes. The first startup through the status response
took 117 ms including the migration. The plan assertions also run on the
bundled SQLite version in Rust tests.

The current correction path tests distinct keys before fetching the most
frequent value for each valid edit. After 32 keys on a dense shorter
signature, it probes the remaining possible edits directly. For text with
at least eight probes and a match, it reads up to 32 rows of the repeated
text index in descending frequency order. The first valid edit or the 32nd
row sets an upper bound. If the index runs out first, each remaining
candidate has at most one hit. A tied score
keeps the earlier signature, then the earlier key and value. Context picks
the value for the winning key just as it does for an exact match.
`tests/history_perf.py` checks this with 1,001 alternatives for one key.

Learning a 48-byte ASCII key can insert 49 distinct signatures. The daemon
reuses a prepared insert across these rows and later requests. Relearning
still restores missing signatures in the same transaction as updating
the global and contextual counts.

## Hosted prepared weights

[Virtual M1, macOS 26, revision 171e9ec](https://github.com/mkusaka/tsugu/actions/runs/52590719780)
ran 20 checked requests per row with four Rayon workers and Accelerate
requested. Each sample starts after loading and clears the prompt cache,
except for the final repeat. Times are milliseconds.

| Operation | Packed p50 | Packed p95 | Prepared p50 | Prepared p95 |
| --- | ---: | ---: | ---: | ---: |
| V1 short | 101.74 | 129.77 | 79.09 | 98.63 |
| V1 long | 251.64 | 472.02 | 237.23 | 264.71 |
| V2 short | 86.26 | 220.79 | 95.12 | 118.24 |
| V2 long | 166.87 | 315.88 | 231.93 | 316.28 |
| Qwen first FIM token | 275.33 | 404.67 | 223.94 | 512.46 |
| Qwen repeat | 0.272 | 0.323 | 0.436 | 0.770 |

The short reading was へんかん and the long one きょうはいいてんきです.
The 2048 MiB per-model budget increased load time from 73 to 200 ms for
V1, 57 to 115 ms for V2 and 765 to 7857 ms for Qwen. Results vary with
request and backend. None of the fresh rows meet the target p95.

That job failed **after** measuring latency. The manual CPU benchmark
inherited Accelerate dispatch, then required bitwise identity between two
different floating-point reduction orders. The benchmark now explicitly
calls the CPU kernel on both sides. Accelerate retains independent bounded
error tests against f64. The failed job remains part of the evidence.

### Connection costs and bounded search

For a fixed right ID the incoming paths are ordered by increasing cost.
The transition and word cost are identical for all of them. Once the next
score no longer beats the worst retained score, stop scanning that group
and continue with the next right ID. Stable insertion keeps earlier ties.
On the [36-reading fixture](dictionary-evaluation.md), alternating optimized
and baseline converter runs at limit eight reduced matrix median latency
from 703 to 434 µs and p95 from 4287 to 2717 µs. All 3168 ordered results
matched over the two profiles, four limits (1, 8, 16 and 64) and eleven passes
including warmup. These are in-process measurements.

## CPU weight expansion

A 2 KiB lookup table expands the high bits of Q5_0 blocks. All 256 byte
patterns in each of four planes match the original bit shifts exactly.
In five Linux CPU runs of 31 trials each, median unpack time for 896 by
4864 weights fell by 25–35 percent. The separate alternating Qwen FIM
trials did not show a consistent end-to-end improvement. A four-token
packed projection experiment also failed to improve full inference
reliably and was discarded.

Run the isolated probes in an optimized build with
`cargo +ohm test --release -p tsugu-inference --features probes --lib benchmark_ -- --ignored --nocapture --test-threads=1`.
For interactive latency, record the extension's provider times and the
first-token benchmark separately.

## Hosted AppKit round trips

The desktop workflow first verifies standard and SKK output in a signed
client independent of the IME. On success a fresh client selects the same
input source and times 130 repetitions of seven letters, Space and Return.
It discards ten warmups, checks the exact growing document, mark and UTF-16
caret on every repetition and emits nearest-rank p50, p95 and p99 in
microseconds for 840 letters, 120 conversions and 120 commits. A failure
suppresses the report. Only the first reachability marker per hot stage
touches the filesystem during a thread's lifetime.

The timer spans NSTextView.keyDown, including synchronous AppKit, IMK
and editing work. It excludes explicit inter-key pauses, synthetic event
construction and display refresh. Compare with the portable event replay
to quantify integration overhead. Neither metric measures the time until
pixels appear. The hosted IME uses the bundled lexicon in this trial.

## Shared decoding and speculative kana work

[Apple model validation](https://github.com/mkusaka/tsugu/actions/runs/52692037857)
passed both nine-stage editor trials. With 2048 MiB of preparation budget,
20 resident Qwen trials yielded first-token p95 of 168.424 ms in isolation
and 285.380 ms in the mixed suite. The isolated first call took 452.741 ms.
The first-token measurement excludes the editor and the rest of the expression.
Background offers increased reference coverage from 14/24 to 19/24 for v1
and 18/24 for v2. Their respective p95 times were 214.933 and 170.658 ms.
A dictionary fallback inside 50 ms says nothing about neural quality.

With explicit precompute permission the controller coalesces edits for 90 ms,
then warms only the daemon's scoped model cache. A later Space still starts
a new request. The async quality suite reports identical retries separately.
They approximate a completed precomputation with no intervening change.
Track actual adoption, idle power and cancelled work before enabling this
on a personal profile.

Two simultaneous identical requests can share one complete Qwen decode.
Each caller retains its own deadline. A cancelled leader releases followers
to retry and reset invalidates all pending publications. A four-worker Ohm
release process on Linux took 5660 and 3898 ms for paired fresh distinct
scopes and 3444 and 3684 ms for two pairs sharing their scope and content.
These in-process samples exclude IPC. The sample size is small. Only the
reduction from two decoder invocations to one is a deterministic gate.

## Follow-up on Apple Silicon and final-layer pruning

[The follow-up Apple job](https://github.com/mkusaka/tsugu/actions/runs/52695875053)
with the Q5 lookup table passed both nine-stage editor trials. The isolated
20-prompt first-token p95 was 135.373 ms and mixed-suite p95 was 175.380 ms
at 2048 MiB budget. The prepared weights occupied 1,975,844,864 bytes.
This is daemon memory. The installed IME has a separate residency target.
The 36 public dictionary cases all matched in both session and daemon
trials, with warmed round-trip p95 of 0.782 ms over 180 samples.
Background candidate p95 reached 186.082 ms for v1 and 111.904 ms for v2.
These are individual runs on shared hosts. A cross-job comparison cannot
isolate the contribution of the table.

An experiment skipped unused final-layer attention and feed-forward rows
after writing the full K/V cache. The isolated 24-token Qwen final block
fell from 71.8 to 32.6 ms. All 151,936 next logits and K/V entries matched
in the packed and prepared final-block checks. The end-to-end comparison
reversed the decision. With four Linux workers and a fresh 25-token prompt,
24 pairs per budget used alternating order and a crossover. Only 8/24
packed calls improved, with p50 rising from 1355 to 1565 ms and p95 from
2789 to 3375 ms. At 128 MiB, 13/24 improved and the two batches disagreed.
Keep the original decoder and the additional tiled-versus-sequential test.

## Hosted variance and idle baseline

[The next model run](https://github.com/mkusaka/tsugu/actions/runs/52697403133)
passed duplicate decoding, disconnect, reset and scope isolation over Unix
sockets. Both shared pairs launched one decoder each. Immediate same-scope
offer retry p95 for v1 and v2 was 0.260 and 0.362 ms over 24 inputs each.
New Qwen prompts took 224.050 ms at p95 in isolation and 513.145 ms
in the mixed suite. The 200 ms objective remains open across hosted runs.
The public dictionary passed 36/36 with round-trip p95 of 0.414 ms.

On [the signed desktop](https://github.com/mkusaka/tsugu/actions/runs/52696352961/job/163084984567)
the installed IME was already running and had sampled peak RSS of
26,099,712 bytes over 61 samples in 62 seconds. The separately started
idle daemon peaked at 3,719,168 bytes. Both reported zero CPU usage
during this window. Portable median p99 was 6.042 µs for standard, 1.291 µs
for SKK and 8.833 µs for mixed input. The first-use sheet blocked IMK
routing, so these figures cannot qualify active typing or post-model idle.

## Longer sessions and inference experiments

[The Apple model job with synchronized reset](https://github.com/mkusaka/tsugu/actions/runs/52699674443)
passed both concurrency tests and nine editor checks per host. Warm
dictionary round trips measured 0.388 ms p95. Cold-prompt first-token
p95 with the model already resident varied from 243 ms in isolation
to 1040 ms in the mixed sequence. Separate first-response measurements
from retry hits and completed expressions.

A compact Q8 output projection experiment reduced payload from 544,538,624
to 153,151,488 bytes. All 151,936 logits matched for 17 steps. With both
representations resident, four Rayon workers and 20 alternating pairs on
Linux, median projection time rose from 38.0 to 99.4 ms and median fresh
FIM time rose from 1989 to 2333 ms. Only three projection pairs improved.
The compact layout was rejected. This result does not evaluate Apple GPU
execution.

The [row-local lattice experiment](dictionary-evaluation.md#editing-mixed-text-and-retiring-rows)
includes both long input and middle edits. An additional integrated Ohm
release replay returned initial Space p95 of 4.598 ms, edited Space p95
of 1.030 ms and Enter p99 of 0.793 ms over 100 traces. These measure the
portable session on Linux. Display and IMK transport remain separate.

## CPU prompt projection and early editor suggestions

The portable CPU path now shares each decoded row across three prompt
tokens while keeping eight accumulation lanes per token. It uses the
previous row kernel for narrow widths and leftover tokens. On the public
Qwen fixture the first 455,808 logits (three prompts) matched bitwise and
the emitted decisions matched. A separate regression covers 160 combinations
of input widths and token counts. This change leaves the Accelerate and
Metal kernels alone.

On a shared Linux AMD EPYC 9V74 with Ohm 1.100.0-18, mold, thin LTO and
128 MiB of prepared matrices, alternate the two kernels in the same process
for ten pairs per thread count. Use one resident Qwen GGUF, the fresh FIM
prompt, limit one, no scoped cache. Sample process user CPU at 100 Hz.

| Workers | Median wall ms | p95 wall ms | Median user CPU ms | Wall wins |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 3206 → 2289 | 7884 → 4087 | 3065 → 2085 | 9/10 |
| 4 | 2990 → 1853 | 3992 → 5035 | 3680 → 2510 | 8/10 |

The first triple implementation generated excessive shuffles with thin
LTO. Indexed outputs improved median CPU time in both reruns. The noisy
four-worker tail and absolute latency still warrant measurement on Apple.

The opt-in editor preview stops at a nonblank UTF-8 fragment after a soft
150 ms budget. The decoder withholds possible suffix overlap. The ordinary
timeout, reset and scope rules still apply. A loaded-model Linux preflight
before the CPU change took 6518 ms for one byte under concurrent load.
It then returned the full expression on explicit completion and on replay.
This slow first token illustrates why stopping early cannot by itself meet
the display target. The model workflow measures the socket path separately.

## Hosted Apple measurements with a resident model

[The macOS Accelerate run](https://github.com/mkusaka/tsugu/actions/runs/52717539235)
passed reference model tests, socket revocation, both editor checks and
the public dictionary benchmark. With 384 MiB for prepared matrices,
the fresh-scope socket p50/p95 was 479/526 ms for the full expression
and 197/240 ms for previews. All 20 previews were shorter than the full
answer. The 200 ms display target remains open. These timings exclude
the editor, debounce and display. Measure adoption separately.

Three independent dictionary replay processes measured initial Space
p95 of 1.492, 1.246 and 1.175 ms, with worst p99 of 1.890 ms. After edits
the corresponding p95 values were 0.597, 0.512 and 0.489 ms. These are
release-mode session operations on the full public dictionary, excluding
the native event loop. The [macOS socket suite](https://github.com/mkusaka/tsugu/actions/runs/52717539463)
measured 0.247 ms p95 for warm history. A later preview preflight in that
CI run failed on a stage name, fixed separately in 1658df7.

## Distinguishing a ranking reply from dictionary fallback

The optional `tsugud --stdio --rank-outcomes` mode returns a pair containing
an outcome label and the usual response. Ordinary stdio and socket replies
stay unchanged. A `returned` worker result includes abstentions. A `fallback`
covers unavailability, a busy worker, an error or expiry. A `learned`
response came directly from the profile. A `fixed` response comes from
quick conversion with exactly one dictionary candidate. This operation can
only reorder existing candidates, so it skips model loading and inference.
Full conversion and offer requests can add candidates and still use the
worker. Other operations use `other`.
No additional request content is recorded. Run `tests/daemon_quality.py`
with verified fixtures to count first calls separately from retries.

On a busy Linux CPU before partial layer checkpoints, none of the 24 first
requests per model returned a worker result inside the normal budget, with
or without quick ranking. The 500 ms background trials returned 3/24 for
zenz-v1 and 1/24 for v2. Neither supplied a new candidate. Immediate retries
returned 7/24 and 4/24 respectively. These measurements exclude editor
presentation. Do not use a fast dictionary fallback as neural latency.

### Avoiding redundant quick ranking

With `TSUGU_QUICK_RANK=1`, a worker can abstain before prefill if every
candidate shares its first token with another candidate. No first-token
probability can break such a tie. The worker still validates the inputs.

Three alternating pairs of release daemon runs per model on shared Linux
x86-64 with four Rayon workers compared the 24 first requests in
`tests/daemon_quality.py` before and after these two shortcuts. Model load
was excluded and each run used a fresh profile. Both zenz versions went
from 0/24 to 15/24 stdio replies within 40 ms in every pair. Eight replies
were fixed singletons and seven were worker abstentions. The remaining
nine used dictionary fallback. All ordered lists were identical, with
11/24 exact first choices. The median sum of all 24 round trips fell from
1,005 to 372 ms for v1 and 974 to 384 ms for v2. These savings come from
avoiding inference. A separate run of full conversion and offer returned
0/24 worker replies for both policies and models.

## First kana token within 40 ms

Set the two [verified zenz fixture variables](../crates/tsugu-inference/README.md#reproducibility).
For a packed CPU run, leave `TSUGU_BACKEND` and `TSUGU_PREPARE_MIB` unset.

```sh
cargo +ohm build --locked --release -p tsugu-inference --example first_token
for threads in 1 4; do
  for model in v1 v2; do
    echo "workers=$threads model=$model"
    RAYON_NUM_THREADS=$threads target/release/examples/first_token "$model-deadline" 5
  done
done
```

The probe loads the model once, warms it up and clears the prompt cache
before each trial. Each call requests one token for にほんご. A hit requires
日 to arrive in less than 40 ms, including the time after the last
cooperative cancellation check. A miss triggers an immediate retry in
the same scope with a fresh 40 ms budget, up to 12 calls per trial.

`hits_by_attempt` counts each trial once, at its first timely result.
`first` and `immediate_retry` are the first two bins. `missed` counts trials
that exhausted all attempts. Only `first / trials` measures first-call
success. The probe excludes dictionary search, daemon transport, ranking
and UI delivery. The ordinary `v1` and `v2` modes still time uncancelled
calls on different readings and report latency percentiles.

On a shared Linux x86-64 VM with an Ohm release build, neither the first
call nor the immediate retry met 40 ms in any of 20 trials. The first hit
fell between attempts 8 and 12 in 12 trials. With one worker, v1 reached
that point in 5/5 trials and v2 in 1/5. With four workers, v1 reached it
in 4/5 and v2 in 2/5. The other eight trials exhausted all 12 attempts.
A late retry does not satisfy the interactive target.

### Idle release and reload

Run `python3 -B tests/qwen_socket.py --eviction` with the pinned Qwen
fixture and a release daemon. The test uses a socket pair attached to
stdio and a disposable home. It checks the exact arithmetic completion,
leaves the daemon untouched for 21 seconds with a 10-second idle policy,
requires the model to be unloaded, then repeats the computation in the
same process. The normal listener and overlapping calls have a separate
test. RSS samples describe the process at four instants. An allocator
may keep pages after model eviction.

| Linux CPU run at ea16c7b | Resident bytes |
| --- | ---: |
| Before loading | 4,493,312 |
| After inference | 531,660,800 |
| After idle eviction | 27,955,200 |
| After reload and inference | 569,044,992 |

On the [macOS 15 hosted desktop](https://github.com/mkusaka/tsugu/actions/runs/53194891091)
at d434df4, the signed IME and a lazy daemon had median idle RSS of
14,729,216 and 3,801,088 bytes. Both reported zero CPU over 61 samples
across 62.49 seconds. The median of five synthetic p99s was 8.958 µs
for standard input, 2.000 µs for SKK and 12.667 µs for mixed input.
The same job failed selected-source routing. These measurements exclude
physical key delivery, model residency during use and battery impact.
