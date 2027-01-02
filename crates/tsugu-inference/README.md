# Local inference

This crate reads local little-endian GGUF v2/v3 or single-file and indexed Qwen2 Safetensors checkpoints. It performs
no network access and does not bundle model weights. GPT-2 uses learned
positions, layer normalization, packed QKV and GELU. Qwen2 uses grouped-query
attention, RoPE, RMS normalization and SwiGLU. The matrix reader supports
F32, F16, BF16, Q8_0, Q5_0 and Q4_K through Q6_K. Unsupported layouts fail
before evaluation. Use trusted files and verify their checksums.

## Reproducibility

The following are the exact test artifacts. Their licenses are independent of
the source repository license. Both zenz models are by Keita Miwa under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
The Qwen artifact is from the [Qwen team](https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF).

| Variable | Model file | SHA-256 |
| --- | --- | --- |
| TSUGU_ZENZ_V1 | [zenz-v1 Q8_0](https://huggingface.co/Miwa-Keita/zenz-v1/blob/b818595733d1d0e74ec79df9422182835a18ba6e/ggml-model-Q8_0.gguf) | `e11c68203e20bd28e155b9d8751def7e3a52bcee079e52df1145f5ce5265fd14` |
| TSUGU_ZENZ_V2 | [zenz-v2 Q5_K_M](https://huggingface.co/Miwa-Keita/zenz-v2-gguf/blob/a4b653da54904aa8a5dfbf9e7428b1f0c6b2e50e/zenz-v2-Q5_K_M.gguf) | `22b8d8190bba8c9fec075ffb5b323b0f0d65c7c5f5ff82011799a0c3049d9662` |
| TSUGU_MODEL | [Qwen2.5-Coder-0.5B-Instruct Q4_K_M](https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct-GGUF/resolve/main/qwen2.5-coder-0.5b-instruct-q4_k_m.gguf) | `1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32` |

The alternative [Qwen2.5-Coder-0.5B-Instruct BF16 checkpoint](https://huggingface.co/Qwen/Qwen2.5-Coder-0.5B-Instruct/tree/ea3f2471cf1b1f0db85067f1ef93848e38e88c25)
uses Apache-2.0. Its `model.safetensors` SHA-256 is
`f9523886352217ded3aeeef552b381af79d568c6d49a4b9e423288cea56b0a44`.
For this variant, point `TSUGU_MODEL` to the weights and place
`config.json` and `tokenizer.json` from the same revision next to them.

Set the variables above locally. Run from the workspace root. The independent
Python oracle uses NumPy 2.3.5 and gguf 0.19.0 for validation only.

```sh
cargo +ohm test -p tsugu-inference
cargo +ohm test -p tsugu-inference --release --lib -- --ignored --nocapture --test-threads=1
cargo +ohm test -p tsugu-inference --release --test end_to_end -- --ignored
python crates/tsugu-inference/tests/reference.py "$TSUGU_ZENZ_V1"
python crates/tsugu-inference/tests/reference.py "$TSUGU_ZENZ_V2"
RAYON_NUM_THREADS=4 cargo +ohm run -p tsugu-inference --release --example zenz -- "$TSUGU_ZENZ_V2"
RAYON_NUM_THREADS=4 cargo +ohm run -p tsugu-inference --release --example prefix -- "$TSUGU_MODEL"
RAYON_NUM_THREADS=4 cargo +ohm run -p tsugu-completion --release --example fim -- "$TSUGU_MODEL"
```

The ordinary test suite synthesizes miniature GGUF files in memory and
checks both architectures, cancellation, stream boundaries, cache isolation,
ranking, malformed inputs and concurrent requests. With default features, only
the three explicitly ignored tests need the external model files. Enabling
`probes` adds optional measurements and real-model comparisons.

## Reference comparison

The Python implementation evaluates the full causal sequence afresh at
every step. Rust decodes a prompt in tiles of up to 32 tokens and then uses
per-layer cached keys and values. Greedy generation on both tested zenz
artifacts produced the following outputs in both implementations.

| Reading | Output |
| --- | --- |
| にほんご | 日本語 |
| きょうはいいてんきです | 今日はいい天気です |
| へんかん | 変換 |

For the first row the four argmax token IDs including EOS were 304, 358, 698
and 3. Across these four logits the largest observed absolute differences
were approximately 0.000006 for v1 and 0.000017 for v2. The test tolerates
0.001. Both artifacts declare token 2 as EOS, but produce token 3 followed
by padding. The tokenizer recognizes the specific vocabulary signature
and uses the trained end marker. The v2 scoring path optionally conditions
on 192 UTF-8 bytes of preceding text, converts readings to katakana, and
scores dictionary alternatives by summed log probability including EOS.

The Qwen FIM example initially generated the expected expression followed
by a repeated closing brace and a partial second function. The streaming
path now buffers possible suffix overlaps across token boundaries, up to
96 UTF-8 bytes, and suppresses special tokens. The resulting addition
function contained `a + b` and compiled to Rust metadata. Both the Q4_K_M
GGUF and the BF16 Safetensors checkpoint passed the same FIM regression
including an edit and a comparison against uncached decoding. The paged
BF16 run took 27.06 s for the entire test including loading and three
decodes in the shared VM. This is one fixture and does not establish
general code quality or tokenizer parity.

## Cache and cancellation

Unscoped requests keep no inference state between calls. The explicit
`model.scoped(scope, language)` interface reuses one prompt per model only
when both nonempty keys match. Choose a document-specific scope where
cross-document reuse is undesirable. Exact prompts reuse final logits.
Edits rewind every layer to the common token prefix and recompute the
changed tail. Greedy streaming retains verified decisions and corresponding
KV positions. Completed rankings release the candidate positions. A
cancelled ranking can retain one unfinished traversal for a matching retry.
An exact scoped kana offer can also resume up to
24 confidence decisions (including EOS or abstention). Decision i proves
the preceding token finished every layer. Scoped completion, offers and
conversion can also resume an intermediate layer of the next token, separately
from committed KV positions. That unfinished token supplies no decision
or score until its projection completes. Replay rechecks UTF-8, cancellation,
output limits and context echoes even if a reading-only prompt is identical.
Editing the prompt, streaming or running new candidate steps discards the
offer checkpoint. Replaying cached candidate scores leaves it untouched.
Concurrent requests never share mutable
tensors. Only the newest request may restore its prompt, and `clear()`
invalidates outstanding leases. No mutex is held across user callbacks.

The model accepts at most 8 GiB of input. GGUF headers are capped at
32 MiB with at most 262,144 elements per metadata array and 524,288 total
array strings. Files above 512 MiB use bounded reads. Generated output
is capped at 64 KiB. Cancellation is cooperative at layer and projection
boundaries. Paged vocabulary scoring also polls between file tiles of at
most 16 MiB. A matching scoped retry can reuse completed output rows
from the interrupted projection. No partial score is visible to callers.
A single file read, tile or resident projection can still overrun a deadline. The active context is bounded by
the architecture, 8,192 tokens and 256 MiB of logical KV data per call.
The 64 MiB retention cap covers KV vector capacity and any interrupted
prompt tile including its hidden rows. Allow extra space for committed
IDs, logits and scratch space. Allocation overhead and concurrent calls can increase RSS.
Cached state remains in process memory until replacement, explicit clearing
or model drop. Dropping vectors does not securely overwrite memory. Avoid
submitting sensitive fields. A cancellation error leaves the caller's
already streamed complete fragments available, while unconfirmed suffix
overlap and incomplete UTF-8 stay private to the cancelled call.

### Intermediate prompt tiles

When more tokens follow a tile, the final layer only needs to append
keys and values. It can skip attention, the output projection and the
feed-forward network. Qwen also skips its separate query projection.
The final tile still computes the distribution. Scoped edits can turn
an interrupted final tile into an intermediate tile by appending text.

With all three fixture paths set, check each layer's keys and values
and the next tile's entire vocabulary against a full forward pass.

```sh
TSUGU_TILE_PROBE=1 cargo +ohm test --release --locked -p tsugu-inference --all-features --lib intermediate_tile_matches_full_hidden -- --ignored --nocapture
```

On Linux, packed CPU, 384 MiB prepared CPU and a separate 2048 MiB
prepared CBLAS build each matched every K/V bit and all 163,936 next
logits. The CBLAS build used the Accelerate wrapper with Linux BLAS
substituted for the Apple framework. Its intermediate tile used 45
instead of 48 matrix calls on either zenz fixture and 163 instead of
168 on Qwen. This checks the work reduction, leaving Apple timing
and the 50 ms target open.

### Last layer of the final prompt tile

Resident CPU GPT-2 inference keeps all keys and values. Once the last
layer has applied attention, only the last position contributes to the
next distribution. If the attention output and dense feed-forward weights
in that layer are all expanded to f32, their CPU kernels use the same eight
accumulation lanes for single rows and batches. They process only the
last position. Otherwise, up to three positions are kept because a packed
single-row projection can change the accumulation order. Verification of
a whole sequence still requests every position.

The tile probe above also checks the final distribution and K/V bit for
bit against the full residuals. Run it with the default packed weights and
again with `TSUGU_PREPARE_MIB=384`. The small GPT-2 test exercises all six
cancellation boundaries including resuming with the shorter residuals.
Appending input can turn a pending final tile into a K/V-only tile. Its
last-layer feed-forward work is then unnecessary. The real-model probe
checks the reverse transition by shortening the prompt after interruption
and comparing the resumed distribution to the full computation. A request
for more residual positions than were saved restarts the tile.

On a shared Linux x86-64 VM with four Rayon workers, 60 alternating pairs
resumed from the same final attention output. Median times below cover
only the output projection through the end of the feed-forward network.

| Fixture | Positions | Packed ms, full → suffix | 384 MiB budget ms, full → suffix |
| --- | ---: | ---: | ---: |
| zenz-v1 | 10 | 10.52 → 6.05 | 8.27 → 3.91 |
| zenz-v1 | 17 | 11.47 → 5.31 | 7.84 → 1.57 |
| zenz-v2 | 7 | 5.60 → 3.56 | 5.88 → 3.67 |
| zenz-v2 | 14 | 7.14 → 2.55 | 12.16 → 4.33 |

A subsequent comparison with 384 MiB of prepared weights measured the
same part of the final layer for three rows versus one row. Across 60
alternating pairs per input, one row was faster in 277 of 360 pairs. The
median paired time ratio ranged from 0.575 to 0.729 on six inputs of 7
to 32 positions across both zenz models. Final residuals and K/V matched
bit for bit. These timings exclude the vocabulary head.

Full prefill measurements varied with host load. For example, one set
of 24 pairs on 32 v2 positions had a median of 289 → 314 ms. Two repeats
gave 299 → 281 and 217 → 204 ms. The isolated savings do not establish a
reduction in end-to-end p95.

### Interrupted prompt tiles

A scoped prefill can resume before the attention output projection,
after its residual addition, before the dense down projection, between
layers or before the vocabulary projection. A sparse mixture also tracks
the current token, partially accumulated output rows and remaining routes.
It applies the shared gate once per token and adds each expert exactly
once in descending probability order. Committed token count excludes
the pending tile. Token IDs, hidden rows, intermediate attention results,
activations, sparse output, route capacity and staged vocabulary scores
count toward the same 64 MiB retention limit. Only layers that computed attention keep
the corresponding extra keys and values.
An edit to the committed prefix discards the pending positions.
An unchanged tile may still be reused if only later tokens changed. Scope
changes and explicit clearing invalidate the entire checkpoint.

```sh
cargo +ohm test --release --locked -p tsugu-inference --features probes --lib interrupted_prompt_layers -- --ignored --nocapture
```

With each request limited to 11 successful cancellation checks, both
zenz fixtures completed the にほんご prompt on attempt five. For each
model all 6,000 logits exactly matched uninterrupted CPU inference.
A one-layer test allows one successful cancellation check per request.
After four requests it can finish with two more checks around the
vocabulary projection. It also changes tokens and scope between requests.
These tests measure progress under fixed work budgets. A wall-clock
deadline can still expire during a projection.

### Editing an interrupted reading

If the remaining prompt fits one tile, resident CPU GPT-2 inference can
reuse a matching prefix of an interrupted tile after an edit. Once all
layers have appended K/V, the decoder commits only those matching
positions. It discards any old vocabulary projection. At least two
positions must be shared and at least two must remain to compute, so
the suffix uses the batched kernel.

For the 12-layer, width-768 zenz models, the decoder can also finish
a partially computed prefix after nine complete layers when at least
six tokens match. It truncates the pending attention or activation rows
and each layer's K/V before continuing. Splitting earlier can cost more
than restarting. On the short packed v1 edit, after three layers the
median rose from 126 to 185 ms. A three-token match after nine layers
on prepared v2 also regressed from 76 to 104 ms.

```sh
TSUGU_CPU_PROBE=1 RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib interrupted_zenz_edits -- --ignored --nocapture
```

The probe changes きょうはいいてんきで to きょうはいいてんきです after an
interruption at 25 different checkpoints. It interrupts the retry too,
then checks every logit and K/V bit against a fresh prompt. Run again
with `TSUGU_PREPARE_MIB=384` to check prepared weights.

A separate four-worker CPU comparison also included にほん → にほんご.
It alternated restart and reuse for eight pairs per reading and checkpoint,
timing only prefill after the edit. Across the seven eligible combinations
of model, edit and checkpoint, reuse won 50/56 packed pairs and 49/56
prepared pairs. On the longer edit after nine layers, packed median times
fell from 149 to 100 ms for v1 and 105 to 76 ms for v2. The shared host
showed variable tail latency. These results do not meet the 40 ms target.

Before the earlier-layer reuse described below, a 40 ms diagnostic took
snapshots after one, two or three prefill attempts on the previous reading.
It compared restart and reuse
from each snapshot with the same 40 ms cooperative budget on every call.
Two edits × two models × two weight budgets × three repeats gave 24
snapshots per attempt count. The late checkpoint qualified in 0/24,
2/24 and 7/24 respectively. In the first group the interruption occurred
during layers one through six. No changed reading finished prefill on
the first call. For the nine qualifying snapshots, median calls to finish
prefill went from four to three, and calls to finish greedy conversion
from 13 to 11. All 144 conversions matched uninterrupted output across
both arms. Host load varied between calls. This measures repeated
same-scope retries, without ranking or a daemon round trip.

### Updating a long shared prefix before layer ten

After one to three complete zenz layers, an edit with at least ten
shared positions and two remaining tokens can keep the earlier residuals
in place. After four to eight complete layers, the minimum falls to six
positions, or two when all transformer blocks use prepared CPU weights.
For fully prepared blocks, two to five matching positions still use this
in-place join after nine to eleven layers. Longer matches at that point
use the separate prefix computation described above.
These counts exclude previously committed tokens such as the fixed marker.
Only the changed suffix runs through those layers. The full
tile resumes once the suffix reaches the same point. If attention has
already updated the prefix but the feed-forward stage is unfinished,
the suffix catches up at the feed-forward input. A second cancellation
retains the current token and layer boundaries. If another edit arrives
before the suffix catches up, the decoder can keep the intersection of
the matching positions and the original saved rows. It discards the
changed suffix and applies the same threshold to the saved layers.

The interrupted-edit probe above covers all four cancellation points after
one, two, three and six layers. It interrupts the edited prompt repeatedly, checks
that its matching prefix survives, and compares every K/V and logit bit
with fresh prefill for both zenz models.

On the longer edit above, twelve alternating pairs per model at four
checkpoints compared prefill after editing the same interrupted state.
Reusing the earlier layers won 72/96 packed pairs and 75/96 pairs with a
384 MiB preparation budget. The median ratio of reuse time to restart
time was 0.82 and 0.79 respectively. One of sixteen combinations had a
higher median and p95 varied on the shared Linux host.

In a separate run, one 40 ms prefill attempt before editing left a usable
early checkpoint in 15 of 48 trials. Retrying the edited prompt at 40 ms
per call took a median of five calls both ways in those 15 trials.
The four qualifying v1 trials went from five to six calls and the eleven
v2 trials from five to four. Both arms produced identical logits. No
edited prompt finished on its first call. These measurements cover only
prefill, with four Rayon workers and no candidate generation or scoring.

Two repeats of the same 48 trials provided 27 additional qualifying v1
edits and 41 v2 edits. The earlier v1 regression in call count did not
recur. Median calls stayed at four for both models. Median prefill time
fell from 151 to 128 ms for v1 and from 143 to 125 ms for v2. Across all
three runs, reuse finished sooner in 27/31 qualifying v1 pairs and 45/52
v2 pairs. Neither version completed prefill within a single 40 ms call.

A fixed-boundary v1 check used a 17-token tile. It changed one token
to leave 10, 13 or 15 matching positions. For each prefix length and
weight format, eight alternating pairs started before attention and eight
after its output at each of four layer boundaries. Each retry had
a cooperative 40 ms budget. Both arms checked every output logit bit.

| Complete layers | Reuse faster | Median time ratio, reuse / restart |
| ---: | ---: | ---: |
| 3 | 76/96 | 0.871 |
| 4 | 82/96 | 0.790 |
| 6 | 85/96 | 0.738 |
| 8 | 92/96 | 0.669 |

Grouping those same 384 pairs by matching length gave median ratios of
0.817, 0.754 and 0.727 for 10, 13 and 15 positions respectively. Each
saved position per complete layer avoids 12 × 768² scalar multiplications
in the dense projections. Reusing a partial layer through its attention
output saves another 4 × 768² per position. The 48 batched matrix calls
still read the same weights. This count excludes normalization, attention
scores, embeddings and the vocabulary head.

An additional comparison changed one token after one or two complete
layers, with interruptions before attention or after its output. It used
10, 13 or 15 matching positions on v1 and 10 on v2, both weight formats,
and eight alternating pairs per case. All 256 pairs had identical logits.
After one layer, 93/128 retries finished sooner with reuse, at a median
time ratio of 0.945. After two layers the corresponding figures were
108/128 and 0.905. Median calls stayed at three for each layer count
under the 40 ms cooperative budget.

A second-edit comparison used きょうはいいてんきで → きょうはいいてんきです →
きょうはいいてんきですか. It interrupted both earlier prompts before timing
the last prefill. Retaining the matching rows beat restarting in 52/64
packed and 53/64 prepared pairs. The median paired time ratios were
0.861 and 0.815. Two of sixteen combinations had higher medians. The
real-model probe also checks a longer and a shorter matching prefix after
the second edit against all logits and K/V from fresh prefill.

### Shorter prefixes during repeated edits

A four-worker Linux CPU comparison covered にほん → にほんご,
しゅうせい → しゅうせいの, にゅうりょく → にゅうりょくこうほ and
あしたはとうきょ → あしたはとうきょうです. Each pair resumed the
same snapshot after four, six or eight layers, alternating restart and
reuse with a 40 ms cooperative budget per call. Six pairs per snapshot
ran with packed weights and another six with a 384 MiB preparation budget.
The table includes only the newly eligible six to nine shared positions.
All final logits matched bit for bit.

| Fixture | Faster with reuse | Median prefill ms, restart → reuse | Prefills under 40 ms, restart → reuse |
| --- | ---: | ---: | ---: |
| v1 | 90/108 | 88 → 71 | 0 → 0 |
| v2 | 63/72 | 75 → 62 | 0 → 4 |

This measures the changed prompt only, excluding prior work, greedy
generation, candidate ranking and delivery. The interrupted-edit probe
also changes the suffix a second time, after the first six matching
positions, and checks every final logit and K/V bit.

For three to five matching positions, the four-worker diagnostic used
fully prepared blocks with a 384 MiB budget. The v1 pairs changed
にほん → きょう, かみ → かに and へんかん → へんしん. The v2 pairs
changed にほん → にほんご, へんかん → へんかんを and
しゅうせい → しゅうせいの. Each edit ran 16 pairs in mixed order at
each of the same three layer boundaries. The readings and host loads
differed across models. Packed v2 only won 19 of 36 earlier pairs with
three or five matching positions, so it keeps the six-position minimum.

| Fixture | Faster with reuse | Median prefill ms, restart → reuse | Prefills under 40 ms, restart → reuse |
| --- | ---: | ---: | ---: |
| v1 | 132/144 | 47 → 41 | 0 → 66 |
| v2 | 112/144 | 92 → 76 | 0 → 9 |

A separate v1 check changed かなく → かな and called
`confident_candidate` on 仮名 and かな. The untimed call promoted かな.
With the same interruption points and a 40 ms limit, it promoted かな
in 2/48 trials with reuse and 0/48 with a cleared cache. Both timely
promotions occurred in one of four runs. This measures the optional
first-token policy in process, excluding full ranking, transport and UI.

### Quick ranking after deleting a kana

On かなく → かな, both fixtures promote かな above 仮名 with the optional
first-token policy. The editable tile shares five positions on v1 and
two on v2, where the fixed marker is already committed. In a four-worker
Linux profile with 384 MiB prepared and the previous prompt complete,
the v1 quick call took a median 40.3 ms over eight trials. Median
feed-forward projection times were 12.15 and 10.69 ms. Vocabulary
projection took 1.1 ms and final selection about 0.1 ms. After a warm
prefill, ordinary greedy conversion took another 48.7 ms on v1 and
113.1 ms on v2 across the four starting conditions (fresh, interrupted
after eight layers, completed and interrupted at 40 ms). Ranking the
two options after that conversion took under 1 ms at the median.

Two subsequent comparisons interrupted the previous prompt after
nine, ten or eleven complete layers. V2 also tested four, six and eight
layers. Each boundary used 12 pairs per comparison in mixed order.
The counts require a successful promotion by `confident_candidate`
within 40 ms. Late calls resumed without a deadline to check the result.
Every final distribution matched all 6,000 logits of a fresh prompt.

| Fixture | Pairs | Timely promotions, previous → extended reuse |
| --- | ---: | ---: |
| v1 | 72 | 0 → 9 |
| v2 | 144 | 11 → 17 |

During the second comparison, neither arm met the limit on v2. Limiting
the previous prompt to 40 ms instead of a fixed amount of work gave
0/24 timely promotions on v1 and 3/24 on v2 in both arms. These in-process
results exclude transport and application delivery.

To measure the current build with both pinned fixtures, use

```sh
TSUGU_CPU_PROBE=1 TSUGU_PREPARE_MIB=384 RAYON_NUM_THREADS=4 cargo +ohm test --release --locked -p tsugu-inference --features probes --lib quick_rank_after_edit -- --ignored --nocapture --test-threads=1
```

The probe reports timely promotions out of 12 per case. The cold case
starts with no previous prompt. L4 through L11 indicate how many layers
finished on the previous prompt. The timed case lets the previous quick
ranking call run for up to 40 ms. A retry checks the final selection and
distribution without adding to the timely count.

A separate Linux stdio comparison used two release daemons based on
`3cb24f1`, differing only in the extended CPU prefix reuse. Both used
four Rayon workers, a 384 MiB preparation budget and an already loaded
model. Each trial used a fresh scope and sent かなく zero, one or two
times before かな. The table counts replies that promoted かな within
40 ms including the final round trip. Each run used 24 pairs per row.
The second run reversed model and build order.

| Quick policy | Previous requests | Run 1, before → after | Run 2, before → after |
| --- | ---: | ---: | ---: |
| v1 | 0 | 0 → 0 | 0 → 0 |
| v1 | 1 | 0 → 0 | 0 → 0 |
| v1 | 2 | 1 → 4 | 0 → 0 |
| v2 | 0 | 3 → 4 | 0 → 0 |
| v2 | 1 | 4 → 10 | 0 → 0 |
| v2 | 2 | 9 → 10 | 0 → 1 |

The zero-request control also varied. The initial single-edit improvement
did not repeat under higher load. Full conversion returned no timely
promotion in either run. No result here measures IMK delivery.

### Shared dictionary prefixes

Teacher-forced ranking tokenizes up to 32 alternatives at a time. It walks
shared token prefixes depth first and reuses the parent KV positions across
siblings. Each distinct nonempty prefix needs at most one decode step per group.
Scores include EOS even when another candidate extends the same spelling.
A stable sort restores dictionary priority on equal scores. The synthetic
byte-token test with 日本b, 日本x, 日本a, 日本 and 日本x has 34 candidate
tokens but only nine distinct nonempty prefixes. A separate attention test
checks 35 alternatives against fresh independent scoring after cancellation.

A scoped prompt can retain up to 32 completed candidate log likelihoods,
each keyed by at most 128 token IDs (up to 32 KiB of key payload on a
64-bit target, plus container overhead). Only finite scores through EOS
enter this cache. Cancellation preserves completed alternatives. On retry the
caller can reorder, add or drop candidates, and each new spelling still
passes the original validation and tokenization checks. Changing prompt
tokens, scope or language invalidates reuse. Unscoped requests do not
retain scores. Clearing the model also invalidates in-flight leases.

If completed and active paths fit the same 32-path budget and each active
path fits 128 tokens, a cancelled traversal also retains unfinished token
paths, accumulated scores and their next depths. It reuses the current KV
branch and interrupted layer within the existing 64 MiB limit. Resume
requires the same sorted multiset of unfinished paths. Changing that set
discards the traversal and leaves completed EOS scores available. Partial
scores are never returned. A new decode that writes KV also invalidates
the traversal.

Run the real-model comparison with both zenz variables set:

```sh
RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib compare_zenz_ranking -- --ignored --nocapture
TSUGU_CPU_PROBE=1 RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib interrupted_zenz_ranking -- --ignored --nocapture
```

The interrupted probe uses a warm prompt and three alternatives sharing
日本. It compares final order and scores against uninterrupted ranking,
first with 15 successful cancellation checks per call, then with a 40 ms
cooperative budget. It reports incomplete timed runs after 64 attempts.
A projection may run past the deadline before the next cancellation check.

An optimized Ohm build on a shared Linux x86-64 VM yielded the following
medians in microseconds over three alternating pairs per row. Independent
and shared scoring both start with a warm prompt and no candidate scores.
Retry uses the completed shared scores. Every ordering matched independent
teacher forcing, including all retries.

| Model | Reading | Independent | Shared | Retry |
|---|---|---:|---:|---:|
| v1 | にほんごにゅうりょく | 4,189,001 | 1,568,800 | 40 |
| v2 | にほんごにゅうりょく | 3,788,849 | 2,255,377 | 42 |
| v1 | へんかん | 1,212,228 | 1,107,460 | 26 |
| v2 | へんかん | 1,523,663 | 891,853 | 25 |

Results varied under concurrent load. An earlier v2 run on へんかん
took 1,227,475 µs independently and 1,488,998 µs with shared scoring.
These synthetic three-candidate fixtures exclude generation and transport.
They provide no evidence of interactive first-request latency or quality lift.

### Ranking time by stage

The Apple fixture job profiles two fixed candidate lists from the bundled
dictionary. To reproduce on Apple Silicon with both zenz paths set, use

```sh
TSUGU_RANK_PROFILE=1 TSUGU_BACKEND=accelerate TSUGU_PREPARE_MIB=384 RAYON_NUM_THREADS=4 cargo test --release --locked -p tsugu-inference --all-features --lib zenz_ranking_costs -- --ignored --nocapture --test-threads=1
```

Each of 20 calls starts with a loaded model and a cleared prompt cache.
The test records timestamps at existing cancellation polls and always lets
ranking finish. It checks the complete order against an untimed call. On
Apple Silicon with Accelerate enabled, every call must use 48 hardware
batch projections, one single projection for the initial distribution
and 49 single projections per distinct nonempty candidate token prefix.

The first candidate poll separates prefill from scoring. For each part,
the test reports intervals for QKV and attention, attention output,
feed-forward expansion and activation, contraction, and the vocabulary
head. Intervals include nearby normalization and residual updates.
Tokenization, sorting and other gaps count toward the overall time.
Percentiles are computed independently in microseconds. Counts under
40 ms cover the model call only, excluding dictionary lookup, worker
scheduling, transport and presentation. Daemon trials separately measure
actual cancellation and fallback.

For each reading, the profile also replays the same checkpoint after the
last attention calculation. Thirty trials rotate the execution order of
three alternatives that keep all, three or one residual rows. They report
the time to finish the final layer, excluding checkpoint copies and the
vocabulary head. One warmup per alternative compares the full output
distribution and greedy token. Accelerate must execute 231 batched and
96 single projections across setup, warmup and trials for each reading.
This check does not change the deployed Apple kernels.

The same test compares serial scoring with an experimental batch across
all distinct candidate prefixes. Each attention query sees only the prompt
and its own path. Four alternating pairs follow a warmup. These timings
include copying the prompt KV, evaluating the rows and computing scores
through EOS, excluding prompt evaluation, path construction and sorting.
Apple runs check that the batch uses exactly 49 Accelerate projections.
The test compares full vocabulary rows, scores and final order. Two
additional runs exercise the decoder’s existing checkpoints, first with
one projection per attempt and then with a cooperative 40 ms limit per
attempt. They reuse a private copy of the prompt cache only for the same
batch. Every vocabulary row must match the serial reference within the
backend parity tolerances. The total number of Accelerate projections
must stay at 49 across retries. Reported retry times start after copying
the prompt cache and end at the vocabulary projection. A single projection
can overrun the limit. These experiments run only in tests.

### Conversion followed by ranking

A ranking pass rewinds KV to the prompt before scoring candidates. Before
that rewind, keep at most 24 ungated greedy token IDs for the same prompt.
A subsequent generation can replay them only when they cover the entire
requested limit or include EOS. Longer requests rebuild the discarded
positions. Confidence-gated offers never read the ungated IDs. Streaming
checks cancellation, UTF-8 and suffix handling again during replay.

```sh
RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib zenz_conversion_rank_retry -- --ignored --nocapture
```

For にほんご with 二本語 and 日本語 on Linux x86-64, an optimized Ohm
build returned 日本語 as both the generated text and first-ranked item
in the initial request and all 21 retries. Fresh conversion plus ranking
took 807,176 µs for v1 and 888,665 µs for v2. Identical retries measured
6/13 µs and 5/6 µs p50/p95 respectively. The confidence check after
ranking accepted v1 and abstained for v2. These in-process timings exclude
model loading, transport, dictionary search and UI work. A first request
interrupted before finishing the necessary passes cannot use full replay.

### Scoring a known continuation in one CPU batch

Once only one spelling remains on a branch, the next tokens are known.
With fully prepared resident CPU weights on the two zenz fixtures,
scoped ranking after greedy EOS can evaluate up to eight consecutive
positions together. Attention still follows the original linear order.
The last remaining contender stays on the single-token path so a strict
last-place proof can stop it early. An interrupted batch reuses the same
prompt and residual checkpoint as prefill. The candidate's partial score
does not advance until projection succeeds. No additional vocabulary
rows survive a request. The temporary eight-row output holds at most
192,000 bytes of f32 scores, excluding scratch space and vector overhead.

Run the test with both pinned fixtures. It interrupts the alternate
spelling of 修正のお願い immediately before vocabulary projection,
reverses the candidate list and resumes without another transformer pass.
It checks the final order and the exact stored score bits against serial
teacher forcing.

```sh
TSUGU_CPU_PROBE=1 TSUGU_PREPARE_MIB=384 RAYON_NUM_THREADS=2 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib prepared_path_retry -- --ignored --nocapture --test-threads=1
```

A separate Linux comparison with two Rayon workers and a 384 MiB
preparation budget ran the 24 readings from `tests/kana_quality.tsv`
twice, reversing the order of the two arms. Each call used a loaded
model with a cleared prompt. An additional untimed pass
retried with short work budgets, reversing the candidate list
on each retry. All generated strings, complete orders and stored scores
matched serial decoding. Ranking processed the same positions but
needed 78 instead of 165 transformer calls per set on v1 and 83 instead
of 170 on v2.

| Fixture | Ranking faster on affected pairs | Median ranking ms, serial → batched | Median total ms, serial → batched |
| --- | ---: | ---: | ---: |
| v1 | 29/32 | 151 → 55 | 608 → 426 |
| v2 | 28/32 | 189 → 75 | 477 → 451 |

Medians include all 48 calls per arm and fixture. Total time covers
prefill, greedy conversion and ranking. Each prefill exceeded 40 ms on
its own. Host load varied and these measurements exclude transport and
presentation.

### Verifying dictionary candidates during conversion

Full conversion in tsugud passes dictionary spellings to the scoped
decoder. With fully prepared resident CPU weights on the zenz fixtures,
it compares the first greedy token with the first token of each of up
to eight proposed spellings. It skips single-token spellings and inputs
over 4096 bytes. The first match supplies up to eight input tokens for
one causal batch. Each next token still comes from the model's argmax.
At the first disagreement, keep the model's decision and rewind any
later KV positions. Normal output limits, cancellation, UTF-8 checks
and EOS handling apply during replay. Offers and quick ranking do not
use these proposals.

The following test compares matching, divergent and overlong proposals
at four output limits. It also interrupts verification and checks the
resumed text and stored score bits against serial decoding.

```sh
TSUGU_CPU_PROBE=1 TSUGU_PREPARE_MIB=384 RAYON_NUM_THREADS=2 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib verify_conversion_candidates -- --ignored --nocapture --test-threads=1
```

In a separate Linux run over the 24 readings in `tests/kana_quality.tsv`,
14 spellings per fixture matched through EOS. For example, the seven
tokens in 明日は東京です took one batch after prefill. This reduced
post-prefill transformer calls for greedy conversion from 108 to 57
on v1 and from 109 to 58 on v2. All generated strings, full rankings
and stored scores matched the serial path. No full request finished
within 40 ms. Prefill alone exceeded this budget for every reading.

A second run reversed the order of each pair. Both used two Rayon
workers, a 384 MiB preparation budget and a cleared prompt on a loaded
model. Each median covers 48 calls per arm, including prompts without
a usable proposal. Generation excludes prefill. The total includes
prefill, conversion and ranking, excluding transport and UI work.

| Fixture | Faster generation on matched pairs | Median generation ms, serial → verified | Median total ms, serial → verified |
| --- | ---: | ---: | ---: |
| v1 | 27/28 | 151 → 86 | 409 → 358 |
| v2 | 26/28 | 240 → 130 | 531 → 429 |

An additional pass interrupted conversion every 24 successful cancellation
checks. All 48 resumed outputs, rankings and stored score bits matched.

### Scoring the generated conversion

Scoped kana conversion accumulates the log probability of each selected
token, including EOS, using the logits already produced by greedy decoding.
Only a finite, nonempty, UTF-8 complete sequence ending in EOS can populate
the candidate score cache. Ranking reuses it only if the candidate encodes
to the exact same token IDs. Truncation, ordinary completion and confidence
checks publish no new score.

```sh
RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib compare_generated_score_reuse -- --ignored --nocapture
```

The probe compares generating the same prompt via plain completion and
scoped conversion. Both then rank 二本語 and 日本語. Each arm starts with
an empty prompt cache. Across five alternating pairs per fixture, both
models always generated 日本語 and ranked it first. Reusing its score
avoided three decoder steps, reducing cancellation checks from 512 to 362.
The median for generation plus ranking on a busy shared Linux x86-64 VM
fell from 2,222,493 to 1,226,667 µs for v1 and from 2,501,759 to 2,017,269
µs for v2. Compare only within each pair of arms. This remains over the
interactive budget and covers one reading.

### Foreground conversion after a background offer

Each accepted offer token, including EOS, is also the greedy choice for
that prompt. A scoped conversion can reuse the complete decisions and
their running likelihood when its prompt IDs, scope and language match.
An abstention or a partial offer does not qualify. The conversion still
checks cancellation, its own token limit and UTF-8 boundaries. Only
conversion through EOS publishes a score for ranking. Ordinary completion
does not inherit the gated decisions.

To measure this sequence with both verified zenz paths set, run

```sh
cargo build --release --locked -p tsugu-completion --bin tsugud
TSUGU_PREPARE_MIB=384 python3 -B tests/daemon_quality.py --after-offer
```

Each synthetic reading gets one 500 ms background request before full
conversion in the same scope. Foreground time includes stdio transport
and excludes the preceding offer. Two pairs of Linux x86-64 release
runs reversed the order of the two builds. The metric counts worker
responses within 40 ms, excluding dictionary fallback.

| zenz | Before, out of 24 | With reuse, out of 24 | Exact first choices, before → after |
| --- | --- | --- | --- |
| v1 | 1, 0 | 5, 5 | 11 → 16 |
| v2 | 0, 0 | 4, 4 | 11 → 15 |

In an earlier separate trial with the same budgets, the updated worker
returned one v1 and three v2 conversions within 40 ms. Availability of a
finished background offer varies under load. These measurements cover
a prepared input, excluding model loading and UI delivery. They do not
establish first-request latency or whether an editor issues both calls.

### Exact last-place shortcut

Scoped conversion reuses the prompt's log normalizer when ranking. After
greedy EOS, if only one spelling in a list of 2–32 is still unscored, its
partial log probability can sometimes prove it ranks last. Every later
log probability, including EOS, is nonpositive. The shortcut requires a
finite upper bound strictly below every completed score and a spelling
that fits the context window. A tie still needs scoring. The bound is
never cached as a score, so a changed list gets a fresh comparison.

A Linux x86-64 diagnostic used four Rayon threads, the 24 readings in
`tests/kana_quality.tsv`, bundled dictionary options and up to 24 greedy
tokens per reading. Each reading started with an empty prompt cache and
resident weights. Before the shortcut, median times in milliseconds were

| zenz | Prompt prefill | Greedy after prefill | Additional ranking |
| --- | ---: | ---: | ---: |
| v1 | 197 | 301 | 584 |
| v2 | 130 | 214 | 503 |

The shortest prefills were 66 and 63 ms respectively. Both exceeded 40 ms
before generation or ranking started. With deadlines disabled, the shortcut
reduced additional ranking steps from 275 to 228 for v1 and 275 to 223 for
v2. All 48 generated strings and full candidate orders matched the baseline,
with 19/24 and 21/24 correct first choices respectively. These step counts
isolate the work saved on a shared host with variable CPU load. They do not
establish a 40 ms response or an end-to-end latency gain.

For lists eligible for this shortcut, the traversal now visits branches
by descending first-token logit, with token order breaking ties. This
leaves the weakest first-token bound for last. The prompt logits do not
change when a retry drops already scored paths. The proof still requires
a strict comparison with every completed score. Final sorting preserves
dictionary order on ties.

Repeating the 24-reading diagnostic with a 384 MiB preparation budget
reduced additional ranking steps from 228 to 191 for v1 and from 223 to
196 for v2. Seven v1 lists and five v2 lists required less work. All 48
generated strings and complete candidate orders matched an independent
run with the shortcut disabled. These counts exclude prompt prefill and
greedy generation.

The same proof can apply after a shared prefix or a later token. A
successful proof beyond the first token leaves the final branch in the
existing resumable traversal, subject to the same path and cache limits.
An unchanged list can repeat the comparison without decoding. Changing
the other choices may invalidate the proof. Ranking then continues from
the stored prefix if the unfinished path still matches. The partial score
never enters the completed likelihood cache.

On the same fixtures, extending the check beyond the first token saved
another 13 steps on each model, leaving 178 for v1 and 183 for v2. The
three affected readings were the same for both models. Complete orders
matched the original diagnostic.

### Shared prefixes after greedy conversion

For an exact scoped prompt, conversion keeps up to 24 cumulative log
probabilities alongside its greedy decisions. Once EOS is reached, ranking
can reuse the existing KV positions while every candidate on its first
branch continues with the greedy token. The first disagreement, including
an earlier end of a spelling, needs a new projection. Subsequent branches
use the normal traversal. No extra vocabulary rows are retained.

Across the same 24 readings with a 384 MiB preparation budget, this reduced
additional ranking steps from 178 to 165 for v1 and from 183 to 170 for
v2. Both models saved three steps on しゅうせいのおねがい, where the
candidates included 修正のお願い and 修正のおねがい. All 48 generated
strings and complete candidate orders were unchanged. This measures work
after generation and excludes the cost of obtaining the first answer.

### Vocabulary cancellation experiment

An experimental resident CPU path split the output matrix every 8,388,608
weights. In 21 rotating trials on a shared Linux x86-64 VM with four Rayon
workers and 65,536 × 768 synthetic weights, Q8_0 median projection time
rose from 24.0 to 37.3 ms and Q6_K from 32.3 to 56.0 ms. The first
cancellation point took 3.7 and 5.8 ms respectively. These timings were
sensitive to concurrent builds. Keep the existing resident dispatch and
check cancellation at existing page boundaries for file-backed matrices.

### Interrupted code completion

A scoped Qwen request can replay its verified text and continue the unfinished
token. Each stream starts from the beginning, reapplying UTF-8 and suffix
checks. The caller must replace any earlier partial preview.

```sh
TSUGU_CPU_PROBE=1 RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib interrupted_qwen_completion -- --ignored --nocapture
```

The probe checks a four-token Rust hole against uninterrupted generation
with the Qwen GGUF fixture. It records attempts and emitted byte counts
under a fixed 32-check budget and then cooperative 100 ms deadlines.
In one packed CPU comparison on shared Linux the previous decoder
returned just the first byte even after 48 requests in both arms.
Resuming the unfinished token produced the complete `a + b` in 15 and 17
requests respectively. These are same-prompt retries, not first-call
latencies or editor timings.

### Interrupted kana offers

With both zenz fixtures, compare repeated short requests to uninterrupted
conversion and confidence-gated offers on にほんご.

```sh
TSUGU_CPU_PROBE=1 RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib interrupted_kana_decode -- --ignored --nocapture
```

Each arm starts with a cold prompt. The probe first allows 15 successful
cancellation checks per call, fewer than one complete zenz decoder step.
It then measures cooperative 40 ms deadlines and reports how many calls
finish the request, including a model abstention. A cancelled offer
cannot count as an abstention. Timing includes all retries and excludes
loading the model.

Run `RAYON_NUM_THREADS=4 CARGO_PROFILE_RELEASE_LTO=false cargo +ohm run -j1 --locked --release -p tsugu-inference --example offer_retry`
with the two zenz fixture variables above. The probe cancels at 75% of the
cold request's cancellation checks, retries from the retained state, then
repeats once. Both results must equal the uninterrupted answer, including
abstentions. This measures retry cost, not end-to-end client latency or
the probability of reaching that checkpoint within a 40 ms deadline.

Median microseconds across nine trials on a shared Linux AMD EPYC 9V74,
four Rayon threads, resident quantized weights, comparing prompt-only
caching with offer checkpoints. Each pair is before → after.

| Model | Reading | Offered | Retry µs | Exact replay µs |
|---|---|---|---:|---:|
| V1 | にほんご | yes | 54175 → 26975 | 59667 → 17 |
| V1 | へんかん | no | 68039 → 92972 | 41 → 12 |
| V1 | きょうはいいてんきです | yes | 183175 → 45236 | 201092 → 24 |
| V2 | にほんご | no | 70541 → 80497 | 43 → 13 |
| V2 | へんかん | no | 97592 → 114056 | 42 → 13 |
| V2 | きょうはいいてんきです | no | 62693 → 90018 | 60298 → 23 |

Only an already-decoded prefix can avoid repeated token passes. Those measurements predate
resuming interrupted prompt tiles. Several retry times
regressed in these separate runs, so these results support exact replay
and some interrupted decodes only. Apple Silicon needs separate measurements.

### Fixed kana start marker

Resident CPU zenz-v2 models precompute the three tokens of
the fixed U+EE00 marker when loaded. This snapshot contains only model
constants. A fresh scoped prompt with an exact marker and 5–32 tokens
copies its keys and values before evaluating the reading. The lower
bound keeps batched projections for the remaining tokens. The upper
bound preserves the tile boundaries for longer prompts. Clearing a scope
drops all request data and leaves the immutable marker in the model.
Paged, Apple-accelerated and unscoped inference skip this reuse.

The packed v2 fixture required 288 KiB of extra K/V capacity.
In one four-worker Linux measurement, preparing the marker added
64 ms to background model initialization.
To compare first-token conversion on the same loaded model, set both
zenz fixture paths and run the probe on CPU.

```sh
TSUGU_CPU_PROBE=1 RAYON_NUM_THREADS=4 cargo +ohm test --release --locked -p tsugu-inference --features probes --lib zenz_marker_probe -- --ignored --nocapture
```

The probe clears the prompt before each call, alternates marker reuse
for 20 pairs after warmup, and checks the output and all 6,000 logits
bit for bit. It reports the median, p95 and counts under 40 ms and within
50 ms for each arm. This measures one token after loading. Complete conversion and
end-to-end latency need separate measurement.

The Apple ranking profile also builds a test-only snapshot on Accelerate
and reports its setup cost. Before timing, cancellation at the first
projection must leave exactly three marker tokens in the seeded arm and
none in the control. Both arms must emit the same first token. The Apple
test checks all logits within the backend parity tolerances and counts
hardware calls, including the 45 batched projections used to create the
snapshot. The Apple model loader still skips this optimization.

On a shared Linux x86-64 host (Xeon Platinum 8573C, ohm-rust 1.100.0-18,
four Rayon workers), the packed comparison favored the marker in
65/80 pairs. The 384 MiB preparation budget favored it in 61/80 pairs.
The readings にほんご and きょうはいいてんきです used 10 and 17 prompt
tokens. All four packed medians decreased. Tail latency was mixed and
neither arm met 50 ms in these runs.

| Packed fixture | Prompt tokens | Median ms, full → marker | p95 ms, full → marker |
| --- | ---: | ---: | ---: |
| v1 | 10 | 87 → 75 | 119 → 120 |
| v1 | 17 | 118 → 109 | 181 → 221 |
| v2 | 10 | 94 → 82 | 115 → 98 |
| v2 | 17 | 111 → 97 | 167 → 152 |

In 100 additional packed v2 pairs with randomized arm order, 50 per
reading, the marker won 81 pairs. The combined median fell from 150 to
121 ms. Both arms occasionally exceeded 500 ms. The two per-reading
p95 values rose from 477 to 536 ms and from 617 to 648 ms. Only the
median improvement was repeatable on this shared host.

The probe also tries the marker on v1 for comparison. In a further
100 shuffled pairs on packed v1, 50 per reading, median latency fell
from 129 to 114 ms but aggregate p95 rose from 255 to 269 ms. The
normal loader therefore leaves v1 unchanged.

## CPU performance observations

A shared Linux x86-64 VM with AMD EPYC 9V74, ohm-rust 1.100.0-18, release
optimization and mold produced the following exploratory measurements.
The scalar zenz-v2 implementation took 836 ms for the first conversion of
the four-kana reading above. Tiling the prompt, decoding each quantized
row once per tile, exposing independent accumulators to LLVM and using
four Rayon workers yielded 250 ms for the first and 263 ms for a repeated
conversion without prompt reuse. Concurrent build load inflated another
run above one second. These individual observations are neither percentiles
nor Apple Silicon measurements. The 50 ms conversion target remains open.

With the Qwen fixture, four workers took 1.204 s to the first token and
2.629 s to the completed expression with suffix detection. Model loading
was excluded. An application with a shorter deadline should fall back to
local history or dictionary candidates.

Two runs of the prefix example used the same code prompt and appended one
letter before the suffix. The model was already loaded. The time below
covers tokenization through the first token, with four Rayon workers.

| Run | New prompt | Same prompt | Edited prompt | Same edit | Edit after clear |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 2.195 s | 280 µs | 1.226 s | 208 µs | 3.047 s |
| 2 | 6.443 s | 200 µs | 1.697 s | 204 µs | 2.947 s |

Identical prompts reuse logits and still pay for tokenization and argmax.
A changed prompt pays for the uncached tail, including the FIM suffix.
The edited token matched the result after clearing the cache in both runs.

### Fresh FIM memory and tail latency

For file-backed GGUFs above 32 MiB through 512 MiB with preparation enabled,
the loader reads validated, non-overlapping matrices separately in file
order. Each expansion can release its packed storage. A tied embedding
still shares its prepared output matrix. Small files, unprepared models,
in-memory callers and the paged path keep their existing load strategies.

On Qwen2.5-Coder 0.5B Instruct Q4_K_M the output and input tables are
separate. With a 2048 MiB preparation budget, the projected resident
weight payload falls from 2,467,244,928 to 2,069,437,440 bytes. That
is 1,975,844,864 prepared bytes plus the remaining 93,592,576-byte
embedding instead of the full 491,400,064-byte GGUF. This calculation
excludes the tokenizer, activations, allocator overhead and other process
memory. The Linux host killed a 1536 MiB baseline run before measurement.

The same shared AMD EPYC VM, four workers and a 128 MiB preparation
budget allowed direct comparison. All trials used the same synthetic
Rust prompt without KV reuse and verified the first token. One first call
was excluded from each latency distribution. The second pair reversed
execution order. Peak RSS fell by about 28 MiB in both pairs. Latency
varied in both directions, so the measurements establish a memory saving
only. These Linux timings cannot establish the hosted Apple p95.

| Trials | Loader | Peak RSS (KiB) | p50 (ms) | p95 (ms) |
|---:|---|---:|---:|---:|
| 7 | Shared file | 636376 | 1033 | 1720 |
| 7 | Separate tensors | 607696 | 736 | 922 |
| 20 | Separate tensors | 607632 | 849 | 1270 |
| 20 | Shared file | 636224 | 680 | 946 |

With `TSUGU_MODEL` pointing to the fixture, run the probe on Apple Silicon
with adequate free memory. The command measures process RSS including load.

```sh
cargo +ohm build --locked --release -p tsugu-inference --features accelerate --example fresh_fim
TSUGU_BACKEND=accelerate TSUGU_PREPARE_MIB=2048 /usr/bin/time -l target/release/examples/fresh_fim 20
```

### CPU worker and prompt tile sweep

```sh
TSUGU_CPU_PROBE=1 cargo +ohm test --release --locked -p tsugu-inference --features probes --lib cpu_worker_tiles -- --ignored --nocapture
cargo +ohm test --release --locked -p tsugu-inference --features probes --lib benchmark_k_unpack -- --ignored --nocapture
```

Set the v2 fixture variable and leave backend and preparation overrides
unset. The sweep uses きょうはいいてんきです (17 prompt tokens) with
fresh KV, one warmup per configuration and five interleaved samples. All
configurations returned the same first two token IDs. Median times in
milliseconds on a shared nine-logical-CPU Linux x86-64 VM before the
unpack change were:

| Workers | Prefill, tile 4 | Prefill, tile 8 | Prefill, tile 32 | Next token after tile 32 |
|---:|---:|---:|---:|---:|
| 1 | 1,575 | 905 | 693 | 106 |
| 2 | 1,067 | 643 | 421 | 111 |
| 4 | 1,541 | 986 | 551 | 180 |
| 8 | 1,276 | 888 | 522 | 172 |

Larger prompt tiles amortize repeated weight reads and dispatch. Keep 32
as the default and shrink only on interrupted prefill. Worker counts did
not transfer across workloads. In three separate fresh conversion plus
ranking runs per count on にほんご, v1 was fastest at four workers and
v2 at eight. Concurrent builds changed the available CPU time.

To measure the output head on the three backend parity fixtures, set
`TSUGU_ZENZ_V1`, `TSUGU_ZENZ_V2` and `TSUGU_MODEL` and run

```sh
TSUGU_CPU_PROBE=1 TSUGU_BACKEND=cpu RAYON_NUM_THREADS=4 cargo +ohm test --release --locked -p tsugu-inference --features probes --lib cpu_projection_share -- --ignored --nocapture
```

Each trial uses fresh KV for prefill (step 0), then decodes one token
(step 1). After one warmup the probe reports independent medians of seven
samples for hidden states, final normalization plus vocabulary projection
and logit checks, and the latter's share of their combined time in parts per
thousand. Model loading, tokenization and greedy selection are excluded.
Repeat with `TSUGU_PREPARE_MIB=384` to compare prepared weights.

For Q4_K, Q5_K and Q6_K, expand the packed bit planes once per superblock
and share the byte layout with single-token decoding. Compare against the
previous scalar extractor on 256 deterministic blocks of each type, with
bitwise equality for every decoded weight. Over 31 alternating pairs of
8,192 synthetic blocks, the median times were 1,034 → 718 µs for Q4_K,
2,102 → 784 µs for Q5_K and 2,128 → 1,668 µs for Q6_K. These timings
isolate unpacking and do not predict an equivalent end-to-end speedup.

### CPU prompt projection comparison

The CPU prefill path now reuses a decoded row per Rayon work unit and
writes fixed-size quantized blocks directly into it. This avoids growing
a vector for each row of Q8_0 weights. The Accelerate path fills its
existing weight tile directly. A separate four-token unroll was discarded
because it regressed Q5_K, Q6_K and Q5_0 in the first comparison.

Run this command from the workspace root with the CPU backend selected.

```sh
cargo +ohm test --locked --release -p tsugu-inference --lib --features probes projection_tests -- --include-ignored --nocapture --test-threads=1
```

Results below are for one synthetic matrix projection on an AMD EPYC
9V74 Linux VM with ohm-rust 1.100.0-18, mold and one Rayon worker. Each
cell reports the median of three runs. Each run alternated the original
and optimized kernels for 15 pairs and reported their median wall times.

| Weight format | Rows × columns | Tokens | Original (µs) | Reused scratch (µs) |
| --- | --- | ---: | ---: | ---: |
| Q8_0 | 2304 × 768 | 12 | 7628 | 3845 |
| Q5_K | 3072 × 768 | 12 | 5776 | 5377 |
| Q6_K | 2304 × 768 | 12 | 5346 | 4924 |
| Q5_0 | 4864 × 896 | 24 | 19240 | 19378 |
| BF16 | 4864 × 896 | 24 | 18460 | 17071 |

The Q8_0 median decreased by about 50%. Q5_0 stayed roughly flat and
BF16 had substantial run-to-run variance. These microbenchmarks exclude
tokenization, attention, file I/O and single-token generation. The normal
regression compares exact outputs across all eight supported formats and
eight batch lengths, including rows whose width is not divisible by eight.

## Optional Apple Silicon backends

The default path stays portable even with both features built. Specify
`TSUGU_BACKEND=accelerate` or `TSUGU_BACKEND=metal` at runtime and enable
the corresponding Cargo feature. These are experimental CPU/GPU comparisons.
Cross-target Clippy checks validate Rust compilation only. The `apple_tests`
filter also runs a portable check of packed and prepared projections against
a separately decoded, double-precision dot product. It covers F32, F16,
BF16 and all five quantized layouts, including multiple K blocks per row.
On Apple Silicon the Accelerate tests call SGEMV and SGEMM directly and
cover a 4 MiB tile followed by one final row. The Metal tests exercise all
five supported quantized layouts with 1, 5 and 32 tokens and reject 33.
If no GPU is visible the shader comparison prints a skip reason.

```sh
cargo +ohm test -p tsugu-inference --all-features apple_tests -- --nocapture
for backend in cpu accelerate metal; do
    TSUGU_BACKEND="$backend" cargo +ohm run --release -p tsugu-inference --all-features --example zenz -- "$TSUGU_ZENZ_V2"
    TSUGU_BACKEND="$backend" cargo +ohm run --release -p tsugu-inference --all-features --example prefix -- "$TSUGU_MODEL"
done
```

### Real checkpoint parity

With all three fixture variables set, run the numerical gate separately
from timing. Each model/backend pair runs in its own process. On Apple
Silicon, allow room for a 2048 MiB Accelerate preparation budget.

```sh
cargo +ohm test --release --locked -p tsugu-inference --all-features --lib real_backend_parity -- --ignored --nocapture --test-threads=1
```

The test compares the entire output vocabulary after prefill and three
greedy decode steps. It requires identical greedy IDs, the expected text,
maximum absolute logit error below 0.02 and RMS error below 0.002.
The Linux packed vs prepared CPU check covered 655,744 logits. Peak
absolute differences for zenz-v1, zenz-v2 and Qwen were 0.0000048, 0
and 0.0000086 respectively. The CPU preparation budgets were 256 MiB for
each kana fixture and 128 MiB for Qwen. The test also forces paged reads
on the same GGUF files with a 384 MiB preparation budget. It requires
zero prepared bytes and bit-identical CPU logits over all four steps.
All 655,744 logits matched on Linux.

For a fixed-budget check of the paged Qwen vocabulary, run

```sh
cargo +ohm test --release --locked -p tsugu-inference --features probes --lib interrupted_paged_qwen_logits -- --ignored --nocapture
```

The first request completes the 24 hidden layers and two output tiles.
Each subsequent request can read at most two more tiles. Restarting at
row zero failed to finish in ten attempts. Resuming at the first unread
row finished in five attempts on Linux and matched all 151,936 logits
bit for bit. This exercise forces file-backed weights on a fixture that
normally fits in RAM.

On a Mac, successful projections are counted inside the actual inference
paths. The initial zenz comparison requires 48 batched and 148 single
projections per fixture.
Qwen requires 168 and 508 for Accelerate, or 120 and 364 for Metal because
its narrow K/V matrices run on CPU. A device-present fallback fails the
gate. A device-less VM prints an explicit Metal skip. A passing test with
that message establishes no GPU parity.

For resident zenz the same test then exercises two experimental paths
without changing Apple inference. One keeps three rows after final-layer
attention, interrupts before the down projection and resumes. The other
interrupts a different prompt just after all K/V writes, keeps six matching
positions, and evaluates four changed positions. It interrupts once more
after computing the vocabulary scores to check that retry reuses them.

Both paths must preserve the first two greedy decisions. The probe compares
both 6,000-element distributions and all 202,752 K/V values after one decode
step against a full ten-position prefill on the same backend. CPU runs
require bitwise equality. Apple runs report bit differences and require
peak error below 0.02 and RMS below 0.002 for each comparison. The three
added passes and interrupted prompt require 189 more batched and 150 more
single hardware dispatches per zenz fixture. These checks need a new
Apple run. Historical results below predate this probe.

### Hosted Apple checkpoint results

On the virtual Apple M1 in GitHub Actions job 162759893561
the numerical step passed all 36 library and 10 integration tests. Both
hardware backends executed the expected projection counts, including
Metal. The later editor acceptance step failed its content check. These
numbers cover inference only.

| Fixture | Accelerate peak absolute error | Metal peak absolute error |
|---|---:|---:|
| zenz-v1 | 0.0000105 | 0.0000062 |
| zenz-v2 | 0.0000176 | 0.0000143 |
| Qwen | 0.0003185 | 0.0000572 |

With a 384 MiB preparation budget and Accelerate, fresh zenz-v2 first-token
p95 was 35.4 ms for へんかん and 45.2 ms for きょうはいいてんきです.
Full conversions in the 2048 MiB run took 52.2 and 168.2 ms p95. Fresh
Qwen FIM first-token p95 was 200.6 ms at 384 MiB. At 2048 MiB two
20-trial probes measured 279.1 and 1212.7 ms p95. Do not infer stable
tail latency from these short virtualized runs.

The serial packed Q8_0 dot benchmark on this runner measured 237 µs
for grouped loads vs 756 µs for the unrolled loop, median of 31 trials
on a 3072 × 768 matrix. AArch64 therefore selects grouped loads for
this kernel. The benchmark still compares both implementations with
exact output equality. The timings above precede that selection.

### Projection dispatch

For unprepared weights, Accelerate uses SGEMM on prompt batches of at
least four tokens for large matrices. Decoded tiles stay under 4 MiB. Metal packs quantized weights
into shared storage once per large matrix and performs register decoding
and SIMD-group reduction on the device. This can duplicate compressed
weights in memory. Each projection waits for its command buffer before
returning to the host. Small or unsupported operations use Rust. Both
backends need hardware timing, peak memory and power measurements before
selection as a default. Apple FFI is confined to `tsugu-apple`.

## Dense files and sparse experts

Safetensors loading validates shapes and data ranges against file length
before projection. The 16 MiB header, 1 MiB config and 32 MiB tokenizer
limits bound metadata input. The first implementation loaded the full BF16
checkpoint into memory and the test process was killed under VM memory
pressure. The replacement reads matrix tiles of at most 16 MiB through
an open file handle. This trades disk traffic for lower peak allocation.
Keep the model immutable during use. Truncated reads cause nonfinite
projections and a decoding error. The tokenizer applies fixed Qwen2
boundaries for Unicode letters, individual digits, contractions and
whitespace. It never runs regex or code from the tokenizer file.

Qwen2-MoE Safetensors can use individually named expert projections,
per-token softmax top-k routing, optional weight renormalization and a
sigmoid-gated shared expert. Synthetic tests compare nonzero BF16 weights
in RAM and across two paged shards, including unnormalized and normalized
top-1 routing and top-2 routing. With two successful cancellation checks
per request the resumed prompt and next-token logits must match continuous
inference. Packed expert tensors and sliding-window attention remain
unsupported.

The public [Palace-9 checkpoint](https://huggingface.co/lewismoten/palace-9/tree/7f6bef6b22b41448eeea57bd6a08d14d4fff648d)
(Apache-2.0, Lewis Moten) exercises a trained one-layer Qwen2-MoE with
nine routed experts, two active per token, and one shared expert. It
predicts a single move from a tic-tac-toe history. This is a numerical
test. Its task and 16-token context leave editor quality and large MoE
performance unevaluated.

Place `model.safetensors` (2,598,856 bytes), `config.json` and
`tokenizer.json` from the linked revision together. Set `TSUGU_MOE`
to the weight file. Python 3 and NumPy are required for this test only.
The oracle verifies all three SHA-256 digests before decoding. It uses
the checkpoint's explicit BOS prefix and computes the final row in
float64. The test skips when the fixture variable is absent.

```sh
cargo +ohm test --release --locked -p tsugu-inference --features probes --lib palace_moe_reference -- --ignored --nocapture
```

On Linux the paged decoder matched the oracle's top token on 18 histories.
Across 4,698 prompt logits the largest absolute error was 0.00001212.
Incremental KV decoding also matched within 0.001. Repeated interruption
after two successful cancellation checks per call reproduced the full
prompt scores. Both implementations predicted `e` for `a` and `!` for
`aa`. The out-of-alphabet input `j` produced `e` in both implementations,
so agreement alone cannot establish input validation by the model.

Point `TSUGU_MODEL` at `model.safetensors.index.json` for local sharded
weights. Keep the config, tokenizer, index and immutable weight files in
the same trusted directory. Each weight map entry names a regular sibling
file with a simple ASCII name ending in `.safetensors`. Paths, symlinks,
missing or misassigned tensors and inconsistent declared payload sizes
are rejected. Limits are 4 MiB for the index, 64 shards, 32,768 tensors
and 8 GiB of aggregate weight files. The loader opens each file once and
reads its header and requested tiles. Two-shard synthetic tests cover both
dense and expert decoding. Single-file asset management does not package
these directories.

Further work includes model-specific pretokenization parity outside the
fixtures, profiling on the target Mac and larger held-out quality sets.

## Parser fuzzing and speculative decoding

The separate `fuzz` workspace includes two libFuzzer targets. Both cap the
input at 64 KiB and exercise raw and framed bytes. The GGUF target also
prepends a valid magic and version. The Safetensors target also interprets
the input as JSON header bytes with a synthesized length. Neither loads a
model or accesses sidecars. The first plain Ohm builds lacked coverage
instrumentation. We repeated the campaign with libfuzzer-sys 0.4.13,
LLVM coverage counters and AddressSanitizer on Linux x86-64. Both binaries
registered 125,456 inline counters and matching PC tables.

| Target | Starting corpus | Runs | Final cov | Features | Peak RSS (MiB) |
| --- | --- | ---: | ---: | ---: | ---: |
| GGUF | One F32 tensor | 50,000 | 473 | 864 | 109 |
| Safetensors | One F32 tensor | 50,000 | 871 | 2,070 | 136 |
| GGUF | Original plus padded seed | 10,000 | 397 | 802 | 96 |
| Safetensors | Original plus padded seed | 10,000 | 694 | 1,488 | 102 |

All four runs exited successfully without a panic or ASan memory error.
The original runs only grew the mutation size limit to 207 and 96 bytes,
respectively. The padded seeds exercised the 65,528-byte limit immediately.
The coverage counts are libFuzzer observations across each binary.
LeakSanitizer failed at exit in a preliminary run because the sandbox
restricted ptrace. The measured runs disabled leak detection only.
They provide no evidence about leaks or full model loading.

To reproduce from this crate, use Ohm 1.100.0-18 (LLVM 23.1.5), mold and
the ASan runtime from Rust stable 1.101.0 (LLVM 23.1.8). Ohm did not bundle
the runtime. The subshell confines unstable flags to this experiment.

```sh
(
set -eu
cd fuzz
export CARGO_TARGET_DIR="$(mktemp -d)"
asan="$(rustc +stable --print target-libdir)/librustc-stable_rt.asan.a"
export RUSTC_BOOTSTRAP=1 ASAN_OPTIONS=detect_leaks=0
export RUSTFLAGS="-C link-arg=-fuse-ld=mold -Zsanitizer=address -Zexternal-clangrt \
-C link-arg=-Wl,--whole-archive,$asan,--no-whole-archive -Cpasses=sancov-module \
-Cllvm-args=-sanitizer-coverage-level=4 \
-Cllvm-args=-sanitizer-coverage-inline-8bit-counters \
-Cllvm-args=-sanitizer-coverage-pc-table \
-Cllvm-args=-sanitizer-coverage-trace-compares -Cforce-frame-pointers=yes"
cargo +ohm build --locked --release --bins --target x86_64-unknown-linux-gnu -j4
for runs in 50000 10000; do
  cd "$(mktemp -d)"
  mkdir gguf safetensors
  python3 - "$runs" <<'PY'
from pathlib import Path
from struct import pack
g = pack('<4sIQQ', b'GGUF', 3, 1, 1)
g += pack('<Q17sII', 17, b'general.alignment', 4, 32)
g += pack('<Q1sIQIQ', 1, b'w', 1, 1, 0, 0)
Path('gguf/f32').write_bytes(g.ljust(96, b'\0') + bytes(4))
h = b'{"model.norm.weight":{"dtype":"F32","shape":[1],"data_offsets":[0,4]}}'.ljust(72)
Path('safetensors/f32').write_bytes(pack('<Q',len(h)) + h + bytes(4))
import sys
if sys.argv[1] == '10000':
    for codec in ("gguf", "safetensors"):
        seed = Path(codec, "f32").read_bytes()
        Path(codec, "padded").write_bytes(seed.ljust(65528, b"\0"))
PY
  for t in gguf safetensors; do
    "$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/$t" "$t" \
      -seed=1 -max_len=65528 -runs="$runs" -print_final_stats=1
  done
done
)
```

### Prompt lookup experiment

```sh
cargo +ohm test prompt_lookup_matches_greedy -- --nocapture
```

The differential test uses a deterministic synthetic decoder emitting a
cycle of source tokens. Prompt lookup proposes up to three tokens from the
last matching n-gram. A causal batch verifies each proposal. On mismatch
the decoder drops every unverified cache position and resumes from the
target model's argmax. All 15 combinations of three prompts and five
lengths matched the greedy decoder exactly.

| Prompt | Verification passes for 24 tokens | Accepted speculative tokens | Rejected drafts including dependent tokens |
| --- | ---: | ---: | ---: |
| `a+b;a+b;a` | 6 | 18 | 0 |
| `a+b-b;a` | 7 | 17 | 2 |
| `a` | 8 | 15 | 0 |

The greedy path needs 23 post-prefill passes for the same output length.

For a real-model comparison, set all three model variables, leave weight
preparation disabled and run from the workspace root.

```sh
TSUGU_KANA_CASES="$PWD/tests/kana_quality.tsv" RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib real_prompt_lookup -- --ignored --nocapture
```

The probe rotates greedy generation and two minimum n-gram lengths.
Each run starts with a fresh cache. The kana prompts use the 24 fixture
readings and a 24-token limit. The four code prefixes use a 12-token
limit without FIM. Each cell counts verification passes, accepted tokens
and rejected tokens including dependent drafts.

| Model | Prompt count | Minimum 1 token | Minimum 2 tokens |
| --- | ---: | ---: | ---: |
| zenz-v1 | 24 | 104 / 4 / 2 | 106 / 2 / 4 |
| zenz-v2 | 24 | 105 / 4 / 2 | 107 / 2 / 4 |
| Qwen | 4 | 34 / 11 / 34 | 37 / 8 / 11 |

Both settings produced the same output strings as greedy generation for
all 52 prompts. Only s07 and s08 produced drafts on either kana model.
In one packed Linux x86-64 run, the one-token and two-token settings beat
greedy wall time on 13 and 12 v1 prompts, 11 and 11 v2 prompts, and 1 and
3 code prompts respectively. These are single observations per prompt
on a shared host. Raising the threshold eliminated all nine rejected
Rust tokens but also lost three accepted tokens across Python and Go.

The experiment stays test-only. Batch and scalar reductions can differ
near tied logits.

### Fill-in-the-middle prompt lookup

With the Qwen fixture, compare greedy completion to prompt lookup at the
same two thresholds. The verifier checks complete UTF-8 fragments and
suffix overlap after every confirmed token, including accepted proposals.
This prevents extra passes after a repeated suffix has closed the hole.

```sh
TSUGU_CPU_PROBE=1 RAYON_NUM_THREADS=4 cargo +ohm test --locked --release -p tsugu-inference --features probes --lib real_fim_lookup -- --ignored --nocapture
```

A 12-token limit and three rotations per prompt gave these verification
pass, acceptance and rejection counts per run on the packed CPU backend.

| Qwen hole | Minimum 1 token | Minimum 2 tokens |
| --- | ---: | ---: |
| Rust | 4 / 0 / 6 | 4 / 0 / 0 |
| Python | 9 / 2 / 17 | 9 / 2 / 9 |
| TypeScript | 9 / 2 / 4 | 10 / 1 / 2 |
| Go | 5 / 1 / 6 | 5 / 1 / 0 |

All 24 speculative runs matched the greedy text. Only Rust also checks
a fixed expected answer (`a + b`). The stricter threshold reduced total
rejections from 33 to 11 per rotation and reduced acceptances from five
to four. In one shared Linux run its median latency was lower than greedy
for Rust and TypeScript and higher for Python and Go. Three rotations under
variable host load provide no reliable latency bound.

A production rollout needs broader differential tests, low-contention
timings and peak-memory comparisons. Other open
performance work includes reducing projection allocations, overlapping
Metal commands, and measuring energy on Apple Silicon.

### Resident projection experiment

Leave `TSUGU_PREPARE_MIB` unset for packed weights. Setting a positive
integer (clamped to 2048 MiB **per loaded model**) expands whole resident
projection matrices to f32 at load. The output table is visited first.
Tied embeddings share its allocation. Untied input and position tables
in separate allocations stay packed and decode only the rows used.
Tables sharing a packed file remain eligible for expansion so they can
release that file. Paged weights and the Metal backend skip preparation.
This trades startup time and memory for fewer repeated
decodes. The cap covers decoded values only. Allow extra memory for the
packed checkpoint, cache, tokenizer, temporary buffers and other models.
An OS memory kill remains possible under pressure. Start small.

With a 384 MiB preparation budget, the two zenz fixtures each went
from 379,748,352 to 358,170,624 prepared bytes. Including the two
retained packed tables, the weight payload decreased by 15,108,864
bytes on v1 and 16,836,864 on v2. These are payload counts, excluding
allocator overhead. An isolated four-worker Linux comparison found
identical bits in all 6,000 token rows, 1,024 position rows and 6,000
next logits per model. For 17 tokens, median lookup and addition time
increased from 5.6 to 29.0 µs on v1 and 5.0 to 24.7 µs on v2. This
trades a small recurring lookup cost for less resident memory.

With the three public fixture variables set, build
`cargo +ohm build --locked --release -p tsugu-inference --all-features --example latency`
on Apple Silicon. Run `TSUGU_BACKEND=accelerate TSUGU_PREPARE_MIB=256 target/release/examples/latency 20`
and repeat with zero. Compare load cost, prepared payload bytes and p50/p95
in microseconds. Fresh requests clear the KV cache, repeated FIM preserves it.
The benchmark checks synthetic outputs and measures a single FIM token,
excluding transport and rendering.
