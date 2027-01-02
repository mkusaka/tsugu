# Implementation and acceptance log

Status: experimental. This project has not been certified for daily use. The
[design](design.md) defines the gates. A passing replay is evidence about the
tested path, not a claim about an interactive Mac session.

| Stage | Implemented and exercised | Remaining evidence |
| --- | --- | --- |
| M0 | Rust workspace, locked dependencies, SHA-pinned workflow, comparisons and synthetic corpora | Repeat [hosted CI](https://github.com/mkusaka/tsugu/actions/runs/52555708859) on each release revision |
| M1 | objc2 IMK server, input sessions, candidates, bundle tooling and Darwin target type checking | Load and switch the input source across real applications |
| M2 | Editable composition, modes, Roman rules, Unicode and UTF-16 mapping | Personal key preferences and real-app grapheme behavior |
| M3 | SKK/Mozc imports, binary compiler, dense matrix, mapped snapshot, mutable overlay | Cold filesystem-cache and physical Mac profile measurements |
| M4 | Weighted N-best conversion, unknown tokens, technical terms and incremental lattice | Broader held-out segmentation and quality targets |
| M5 | Segment navigation, resizing, partial commit, prediction and guarded reconversion | Daily writing and application-specific behavior |
| M6 | Scoped SQLite preferences, co-occurrence, correction signatures, reset and export | Longitudinal personalization and private corpus |
| M7 | Independent SKK state, numeric input, okuri and registration, CSKK and macSKK behavioral replays | Desktop comparison with macSKK |
| M8 | GGUF and Qwen2 Safetensors, CPU generation, KV reuse, Palace-9 MoE checkpoint, optional Apple kernels | Physical Apple device replication and task-specific quality |
| M9 | zenz reference comparisons, generation, ranking, learned choices, deadline fallback | Held-out lift and 50 ms p95 in an interactive session |
| M10 | App allowlists, panel fallback, ghost preview, partial acceptance and expiry | Host geometry and acceptance rate |
| M11 | FIM, Tree-sitter Rust, opt-in provider context, inline extension and VSIX packaging | Concurrent third-party providers and sustained usage |
| M12 | Golden tests, external comparisons, model fixture compilation, aggregate editor counters | Personal corpus and real acceptance rates |
| M13 | Event stress, fault tests, Loom, Verus model, targeted mutation testing and fuzz harnesses | Extended sanitizer runs and native failure injection |
| M14 | [Benchmarks](performance.md), dictionary and KV optimizations, idle eviction, CPU alternatives | Apple latency, energy, GPU speed and pressure behavior |
| M15 | Versioned assets, checksums, recovery snapshots, install, upgrade, rollback, daemon setup | Migration across distinct installed releases on the intended Mac |
| M16 | [Daily-use protocol](../frontends/macos/TRIALS.md) | System-selected input in real clients, sustained use, adoption, power and release sign-off |

## Decisions from the first iteration

- Preserve the original input when a model is missing or late. A learned choice
  in the current candidate set takes precedence over an expensive rerank.
- A sorted dictionary reduced the first write to a cloned session. An anonymous
  read-only mapping avoids exposing Rust slices to an external file truncation.
  See [the measured tradeoffs](../crates/tsugu-input/README.md).
- The dense connection matrix substantially changed agreement on the published
  Mozc sample. Keep its cost data with the compiled dictionary. Evaluate with
  identical data before attributing a difference to code.
- Numerical checks compare small, fixed model outputs with an independent
  full-sequence oracle. [Inference experiments](../crates/tsugu-inference/README.md)
  record model precision, cold and warm prompts, and the failed full-file
  allocation that motivated tiled BF16 loading.
- The build host denied Unix socket creation. Use
  `TSUGU_STDIO=1 python3 tests/e2e.py` there for handler, CLI and persistence
  coverage. The default suite also tests actual Unix transport, malformed frames
  and concurrent clients. Stdio timings do not establish socket performance.
- Building several large dependencies alongside the solver caused a memory
  failure. Criterion is opt-in. Use `CARGO_BUILD_JOBS=1` on constrained hosts.
  [Verification notes](../verification/README.md) explain the proof boundaries
  and mutation regressions.
- No private text, user histories, third-party dictionaries, model files,
  environment paths or raw device reports belong in Git. Keep ordinary
  completion and conversion permissions off until the host is explicitly chosen.

## Verification snapshot

- [Reference protocol](references.md) compares the same readings with multiple
  engines. A 256-case replay matched live Mozc's first result on 180 cases.
  Against separately recorded outputs Tsugu matched 193 with the dense
  connection matrix and 6 without it. Agreement does not establish a preferred
  surface for a new context.
- Kani verified 64 bounded offset harnesses. Verus checked the ticket model.
  A targeted mutation rerun caught 16 of 16 changes. See [verification](../verification/README.md).
- [Linux run 9](https://github.com/mkusaka/tsugu/actions/runs/52557192560/job/162614660169)
  passed 65 Rust tests, 17 process tests over Unix sockets, 15 in stdio
  mode and seven editor tests including live transport. Three model tests
  require separate weights. The extension also packaged into a VSIX.
- [macOS run 7](https://github.com/mkusaka/tsugu/actions/runs/52555708859/job/162609469391)
  built the bundle and passed preflight and Accelerate checks. Conditional
  Metal coverage does not establish hardware throughput.
- A first combined model run ended before the daemon returned a status. The
  isolated test now disables incidental model loading, explicitly warms the
  selected checkpoint, compiles two allowlisted completions, then checks
  eviction. Both completions passed on the Qwen GGUF fixture.
- Check GitHub Actions for the specific commit under review. Installation,
  secure fields, real-app focus changes, acceptance, signing and recovery on
  a Mac remain separate release gates.

## Cancellation and dictionary regressions

Previously a timeout during prompt processing dropped the cache before the
lease was created. The lease now covers prompt processing. A cancelled request
can retain completed batches within the same scope and language. It clears
stale logits, rolls back partial layers and honors concurrent invalidation.
The synthetic regression compares work counts with a cold request. It is not
a measurement of first-token latency on a Mac.

The mapped dictionary regression uses nonzero connection costs that reverse
the top result. It also checks that a truncated matrix is rejected on reopen
while the previous snapshot still returns the original ranking.

A history-dependent synthetic model checks all logits after interrupting each
prefill checkpoint and retrying. Cancellation before the first complete batch
retries with a smaller batch. The process suite also verifies ranking through
two separate CLI invocations for compilation and input.

## Input, inference and desktop follow-up

- Romanization preserves editable pending keys. Rendering, segment resizing,
  deletion and conversion cache invalidation respect extended grapheme clusters.
  [Benchmarks](../crates/tsugu-input/README.md) cover emoji edits and switching
  between standard input and SKK.
- If cancellation leaves no new prompt tokens, the next scoped attempt halves
  the batch size down to one token. Productive retries retain their size.
  Success resets the next prompt to 32. Clearing the cache or switching scope
  removes the previous request's adaptation.
- The daemon can replay one completed response for up to ten seconds. It
  checks scope, language, symbols, context, enriched prefix and suffix. Typed
  text must match a prefix of the proposed answer exactly. Invalidation on
  reset, unload and eviction prevents late workers from restoring the result.
  A timeout can still return partial text, which never enters this replay cache.
- The editor now assigns a random scope per open document. Prior workspace-wide
  keys are no longer consulted. Tests invalidate pending work on loss of trust,
  document replacement, closure and selection changes.
- The IMK adapter rechecks the selection and rejects inconsistent document
  lengths. Test coverage includes native event decoding, synthetic clients,
  truncated replies and connection loss. The GUI preflight simulates focus
  and permission failures. Only an interactive trial exercises real app focus.
- Local validation used Ohm, mold and the three checksum-matched model
  fixtures. All 84 default nextest cases passed. All 31 inference tests
  including the three model-dependent cases passed in a separate release run.
  Clippy, formatting, GUI preflight and 20 stdio process cases passed.
  The host denied Unix socket creation. CI runs the transport cases.
- The first runner comparison used macOS 15, which ran the previous revision
  while the floating runner label remained queued. The workflow uses stock
  Cargo. Running `pinact run -u` left the pinned action revisions unchanged.

## Reliability checks

- [Native CI](https://github.com/mkusaka/tsugu/actions/runs/52571508776/job/162664541325)
  passed the IMK selector, AppKit event, UTF-16 client, cancellation and
  disconnect tests. That run predates the later daemon and input changes.
- A cold-vs-incremental test found missing candidates when a Unicode Prepend
  sequence exceeded four bytes. The invalidation check now uses the actual
  cluster length. Additional tests exercise 63 edit combinations.
- Unix sockets close on structurally invalid input while stdio responds with
  null. Both transports must discard that request without changing history.
  The editor applies a single deadline across connect and every response byte.
- The four optional checkpoint tests cover both zenz references, Qwen FIM
  edits and rejection of stale or incomplete daemon replay. Run the following
  after providing the [documented fixtures](../crates/tsugu-inference/README.md).
  No downloads occur during testing.

```sh
cargo +ohm test --locked --release -p tsugu-inference -- --include-ignored --test-threads=1
cargo +ohm test --locked --release -p tsugu-completion --bin tsugud -- --include-ignored --test-threads=1
cargo +ohm build --locked --release --workspace
python3 tests/kana_e2e.py
python3 tests/model_e2e.py
```

## Instrumented fuzzing and packaging

- The [input targets](../crates/tsugu-input/README.md) completed 30,000
  executions and the [model targets](../crates/tsugu-inference/README.md)
  completed 120,000. AddressSanitizer reported no address violations.
  LeakSanitizer was disabled because process inspection was unavailable.
- The [VSIX check](../frontends/vscode/README.md) passed on the seven-file
  package and rejected modified JavaScript, a missing license text, an
  unexpected file and a simulated private key marker in separate packages.
- [Linux CI](https://github.com/mkusaka/tsugu/actions/runs/52573693425/job/162672134970)
  passed the daemon deadline and grapheme regressions, including all 22
  socket process tests. The release daemon passed all six tests with
  the Qwen model, including the test skipped without local weights.

## Apple Silicon validation

The [macOS 26 ARM64 experiment](https://github.com/mkusaka/tsugu/actions/runs/52575062193)
passed 89 default Rust tests, 22 Unix transport cases, 13 editor tests and
the release inference suite with all three checksum-verified public models.
The optional model downloads stayed in the validation workflow. See
[performance](performance.md) for the virtual M1 data and limitations.

The macOS 15 queue remained unscheduled while the macOS 26 experiment
completed. Use the tested macOS 26 label for normal CI and run synthetic
event replay there. Group jobs by Git ref so newer revisions supersede stale
checks on the same branch. Keep interactive acceptance separate.

## Contextual conversion and interactive fallback

[CI on 171e9ec](https://github.com/mkusaka/tsugu/actions/runs/52590613101)
passed 87 Linux and 92 macOS Rust tests. Both runners executed 22 process
tests per transport. GCC LeakSanitizer passed a clean control, detected an
intentional leak, then replayed 60 fixed parser and event cases ten times.
Four optional tests were skipped by nextest.

The [24 synthetic readings](../tests/kana_quality.tsv) were fixed before
generation. They exposed an incorrect prompt layout. V1 now excludes prior
text. V2 places prior text after the reading and before the output marker.
The same formatter drives generation and teacher-forced likelihood scores.
Use [kana_quality.py](../tests/kana_quality.py) with the two checksum-verified
checkpoints to reproduce direct generation.

| Method | Composition | Vocabulary gaps | Context pairs | Total |
| --- | ---: | ---: | ---: | ---: |
| Bundled dictionary | 8 | 0 | 3 | 11/24 |
| V1 before | 8 | 7 | 0 | 15/24 |
| V1 corrected | 8 | 7 | 4 | 19/24 |
| V2 before | 8 | 6 | 3 | 17/24 |
| V2 corrected | 8 | 6 | 7 | 21/24 |

Omitting context on the eight paired rows scored 4/8 for V1 and 3/8 for V2.
V1 copied the complete context eight times before the fix and zero times
after. One exact spelling per row penalizes valid alternatives. These rows
are now regression fixtures. Independent evaluation remains open.

[Daemon measurements](../tests/daemon_quality.py) keep the 40 ms worker
deadline. On shared Linux both normal ranking and the optional
`TSUGU_QUICK_RANK=1` single-prefill policy left all 24 lists unchanged
for both checkpoints. Each model/policy pair exceeded 50 ms twice. An
unchanged list may reflect agreement, abstention or timeout. This run
does not establish an interactive quality gain. The optional fast policy
requires one dictionary entry to uniquely match a first token with at least
95% probability over the full vocabulary. It never adds a new surface.

An independent `offer` operation returns the dictionary order and an optional
extra string. The user must enable generation for a specific app. The model
must reach EOS with every token at or above 95% confidence. The adapter
only appends to the current fresh conversion. A personal dictionary choice
bypasses model work. See the [desktop protocol](../frontends/macos/TRIALS.md)
for the remaining live checks.

## Profile consistency

The IME, CLI and daemon use one dictionary loader. It imports optional
regular files named `dictionary.skk`, `dictionary.tsv` and `registered.tsv`
over either a compiled base or the built-in sample. Restart long-running
processes after changing files. The IME keeps the sample and valid overlays
available when a compiled base fails validation. The CLI and daemon return
a load error on that corruption. An end-to-end case runs all three overlays
through both input modes and a restarted daemon with both base types.

[Per-application profiles](../frontends/macos/README.md) can set the initial
engine and mode. These preferences grant no access to document text. The
desktop snapshot includes the profile file and the two optional conversion
permissions. See [performance](performance.md) for the history index costs.

## SKK interchange and verification

A disposable sample of the public SKK-JISYO.L blob
`87f846bd57174ed0968475c7015c520abf32558f` retained 725 readings, 2310
candidates, 410 annotation separators and six slash-containing surfaces
through text import, compaction, export and a second import and export.
Supported quoted literals are decoded without evaluating Lisp. Numeric
templates include types 0–5, 8 and 9. The compiled dictionary preserves
surfaces but does not store annotation or conditional okuri metadata.
Keep the source text for editing. The [private golden runner](private-golden.md)
accepts personal cases outside the repository. Its CI self-test uses
synthetic data only.

## Hosted desktop and model trials

[The first desktop job](https://github.com/mkusaka/tsugu/actions/runs/52593540507)
passed the AppKit probe, relocated signature tests, corruption controls and
registration. The source was listed, but its original handle did not report
enabled after the enable call. The helper now reacquires the exact ID and
bundle and waits for the state to change before selecting. The editor fixture
previously assumed a fixed Electron filename. It now resolves the executable
from the installed app's plist. Neither failed step counts as an app pass.

[The model job](https://github.com/mkusaka/tsugu/actions/runs/52592572388)
verified all three checkpoints. With 384 MiB prepared per model, all six
interactive variants returned within 50 ms on the 24 cases, with p95 from
41.416 to 42.643 ms. The candidate lists stayed unchanged. Direct generation
scored 19/24 and 21/24. The 2048 MiB comparison measured 185.752 ms p50
and 239.879 ms p95 to the first FIM token, still missing the tail target.
See also the [full dictionary study](dictionary-evaluation.md).

## Desktop isolation and asynchronous candidates

[Hosted desktop trial](https://github.com/mkusaka/tsugu/actions/runs/52595514476)
passed all nine VS Code checkpoints, including committing a real inline
suggestion, excluding a synthetic dotenv file and accepting again in a new
document. The NSTextView trial passed both language paths through the daemon.
Over 61 samples in about 63 seconds, the signed IME peaked at 33,259,520
bytes RSS and used 0.10424% of one core on average. The idle daemon used
3,670,016 bytes and 0.0%. Median p99 across five synthetic warm replays was
12.083 µs for standard input, 2.083 µs for SKK and 20.291 µs for mixed
input. These figures exclude real application dispatch and model residency.

Both external application trials stopped before XCTest. The single registered
method was selectable, but the installed-list enabled flag stayed false.
Compare the separate enabled-only list, run clean-login keyboard controls
without Tsugu, and test installation and launchd recovery independently.

[Apple validation](https://github.com/mkusaka/tsugu/actions/runs/52595514359)
passed all three checkpoints. At 384 MiB the six interactive variants again
returned the dictionary order on every case. The 2048 MiB FIM p50/p95 was
141.477/363.697 ms fresh and 0.309/0.458 ms repeated. A repeated prompt
cannot establish the fresh-request target.

For applications explicitly allowing generation, test one append-only
candidate separately from the 50 ms interactive deadline. In the Linux
release stdio trial, the top answer stayed at 11/24. Coverage anywhere in
the list rose from 14/24 to 19/24 with V1 and 18/24 with V2. Async p95
was 346.260 and 247.548 ms respectively, with one V1 round trip above
500 ms. The adapter discards stale responses, updates only the panel and
allows 20 ms for transport and polling beyond the worker budget. This is
a small diagnostic set, not a production acceptance-rate measurement.

## Regression gates and recovery

A partial commit used to reconstruct raw keystrokes from the remaining kana.
That split a single contracted kana edit and could transliterate a literal
identifier suffix. Preserve raw editing units and test every grapheme cut.
SKK also filters numeric okuri groups, collapses duplicate surfaces without
losing POS analyses, and promotes the latest equal-cost registration after
restart.

The model and dictionary workflows now check frozen quality floors in
addition to printing timings. With no deadline, require at least 11, 19
and 21 first-choice matches on 24 cases for the small lexicon, V1 and V2.
Reject wrong offers and require at least 19 and 18 reachable answers with
V1 and V2 respectively. Timed coverage is reported separately. A second
Linux run under build load reached 19 and 17 with background p95 of 500.6
and 415.8 ms. The strict public Mozc fixture checks both commit and daemon
first choice at 35/36 or better, all 36 in the top eight and all 12 mixed
identifiers preserved.

See the [large-profile measurements](dictionary-evaluation.md) and the
[GGUF experiments](../crates/tsugu-inference/README.md) for memory changes.
The pressure recovery unit test exercises revocation and deferred loading.
It cannot establish when a physical machine will deliver pressure events.

## Draining fragmented responses on Darwin

The [first saturated-listener build](https://github.com/mkusaka/tsugu/actions/runs/52599054704)
passed the Linux suite, including 25 socket tests and 600 sanitizer replays.
On macOS a complete 65,536-byte UTF-8 response returned EINVAL during
exchange. That test uses a connected socket pair, so no connection setup
is involved. Remove per-chunk timeout changes. Attempt nonblocking I/O,
wait for readiness only after WouldBlock, and recheck the absolute deadline
and cancellation after every wakeup. A hangup does not imply an empty
receive buffer. Also test peers that have already exited before the first
read, with both a complete and a truncated frame.

## Apple runner results and follow-up controls

[The readiness fix](https://github.com/mkusaka/tsugu/actions/runs/52600501853)
passed both CI platforms. The Mac ran 136 nextest cases plus the socket
suite, with warm history p95 of 129.1 µs. The local Linux IPC stress run
passed 50 rounds of seven cases. The [earlier M1 model run](https://github.com/mkusaka/tsugu/actions/runs/52597144055)
reported V1 and V2 async p95 of 230.4 and 183.9 ms respectively, with no
candidate order changes and coverage of 19/24 and 18/24.

[The expanded model job](https://github.com/mkusaka/tsugu/actions/runs/52599054676)
passed actual Accelerate and Metal comparisons and the full Mozc gate.
Three profile loads took 157–249 ms, warm RSS was 120,128–120,160 KiB
and conversion p95 was 0.925–1.050 ms. All 36 references appeared within
eight candidates. On the editor trial, preflight succeeded but the first
document missed the expected content. Check an independent FIM request
over the socket before launching the host. Use the tested 384 MiB budget
and distinguish typed prefixes from an empty hole. Report only fixed
failure categories.

[The desktop job](https://github.com/mkusaka/tsugu/actions/runs/52599054848)
passed the crash, snapshot, upgrade, rollback and uninstall cycle in a
clean login. AppKit rejected stale suggestions and recovered from an
interrupted frame. VS Code passed the model-free trial. The moving Cursor
cask did not install the expected app. Pin the signed arm64 2.6.22 archive
using the digest from [Homebrew's recipe](https://github.com/Homebrew/homebrew-cask/blob/56abde8db62d8791f7547e5315be1c029471b061/Casks/c/cursor.rb).

TextEdit accepted the independent digit and deletion check. Safari's digit
check failed. The installed input method was selectable and enable-capable
but remained absent from the enabled list. The next trial checks the normal
Keyboard settings UI on that disposable login and stops on any consent
prompt. Neither a settings check nor a control key counts as a conversion.

## Tracing FIM acceptance

[The next Apple run](https://github.com/mkusaka/tsugu/actions/runs/52603872022)
passed CPU, Accelerate and Metal checks as well as a complete FIM request
from the socket preflight scope. VS Code reported an unchanged document
after three explicit attempts. A fresh profile and the correct model
response alone do not guarantee an inline suggestion appears.

The compiled extension and the real daemon passed the same cases through a
stdio transport double on Linux. Keep that test separate from the live host.
In the latter, type the last prompt character in the editor and allow an
automatic suggestion before explicit retries. A local observer forwards bytes
and cancellation and prints aggregate counts only. Require both a typed prefix
and an empty hole, two correct responses, saved document equality and successful
Rust compilation. Do not treat a mock or a direct service reply as a host pass.

## Isolating the source enablement path

[The pinned editor run](https://github.com/mkusaka/tsugu/actions/runs/52603871924)
passed all nine model-free steps in both VS Code and Cursor 2.6.22. The
AppKit probes also passed. TIS returned success but the foreground changed
and the source was still missing from the enabled list. No alert text was
read or acknowledged. This leaves the reason for the change unconfirmed.
The keyboard XCTest did not start. Neither external client ran through
the IME in this trial.

For the next clean login, begin in the normal Keyboard settings pane
without first invoking the programmatic enable action. Check the two
identifiers through the enabled-only list for up to 30 seconds after the
UI attempt. The visible workflow stops on an unexpected sheet, warning
or confirmation. Selection and restoration remain separate checks.

## End-to-end code completion on an Apple runner

[The real Qwen editor trial](https://github.com/mkusaka/tsugu/actions/runs/52608935904)
passed. Both saved Rust documents compiled. One completion followed a typed
prefix, the other filled the entire expression before an existing closing
brace. The synthetic dotenv document stayed unchanged. The host recorded
two acceptances and all nine stages passed. The observer saw three Rust
requests, one disconnect and two exact replies. Its slowest complete
round trip took 1,239 ms. The experiment exercises a generous correctness
timeout and provides no estimate of a user's acceptance rate.

The same run verified real Accelerate and Metal projections for zenz V1,
V2 and Qwen. Warm dictionary IPC p95 was 0.932 ms on 180 requests. With
384 MiB prepared, the async kana trial reached 19/24 and 18/24 coverage
at p95 of 234.2 and 217.0 ms. Exact replay and fresh FIM still differ
substantially. With 2048 MiB prepared the isolated fresh-token p95 was
271.5 ms and the separate mixed workload reported 1,161.4 ms for fresh
tokens. Keep the first-suggestion latency target open.

## Real UI probes

[The settings-first run](https://github.com/mkusaka/tsugu/actions/runs/52611266313)
reached Keyboard settings but could not uniquely identify the Edit control.
Use the [macOS 26 Input Sources link](https://github.com/ssbozy/macos-settings-urls)
and verify the resulting sheet before interacting with it. If the link opens
only the Keyboard pane, identify Edit by its alignment with Input Sources.
The independent Safari control lost its focus guard after the digit. Use the
fixture's accessible label rather than a changing title for the editor locator.
Keep the exact DOM and AX assertions. Never retype a key to repair a mismatch.

## Focus and settings evidence

[The direct-pane run](https://github.com/mkusaka/tsugu/actions/runs/52621766696)
passed both workspace jobs and the deployment cycle. It stopped before
confirming the Input Sources sheet. Check system labels on accessibility
containers as well as static text and identify a nested picker by its
own search, Add and Cancel controls.

The Safari control located the uniquely named web field. After typing a
digit its pointer hit test failed. Require pointer access for clicks and
positive DOM focus for keyboard events, plus independent AX and DOM content
checks. Retain exact window and field counts. A hidden field must never be
clicked to force a pass.

## Input source enabled in a clean login

[The nested-picker trial](https://github.com/mkusaka/tsugu/actions/runs/52625625134)
passed both independent key controls and deployment. After clicking Add,
the native enabled-only list changed from zero to one exact Tsugu source
with the expected bundle, enabled flag and selection capability. A redundant
six-second UI check for a single static text label failed first. The two
application conversions were therefore skipped. Check the picker has closed
and no unexpected dialog is present, then require the same exact TIS match
before attempting either application trial.

## System-selected trials

[The first selected-source trial](https://github.com/mkusaka/tsugu/actions/runs/52630358129)
confirmed TIS enablement, selection and restoration for both apps.
Their independent key controls passed. TextEdit lost the focus guard
at the first standard check and Safari stopped during key delivery.
Check focus against the unique document, keep click hit testing separate,
allow a short settling interval before each key and start in the fresh
session's default hiragana mode. Record whether the exact TIS source
is still selected after each driver, even on a failed assertion.

## Scoped decoder retries

Repeated editor requests previously reused prompt logits but decoded every
subsequent token again. Keep greedy decisions under the same single-slot
revision, document, language, prompt and KV memory limits. Clear decisions on
confidence-policy changes and reapply UTF-8, suffix and cancellation checks
on every replay. Compare the full result with uncached Qwen generation,
including after a prefix change and reversal. Report exact retries separately
from fresh first-token latency. Run the Apple model suite on inference changes.

## Isolate composition, selection and commitment

[The focus trial](https://github.com/mkusaka/tsugu/actions/runs/52635377892)
kept Tsugu selected through both drivers and restored the original input
source. TextEdit returned a newline and Safari left the foreground during
reading. Verify the intermediate kana, use the physical Space special key,
and verify the highlighted surface before Return in TextEdit. Require a
real DOM composition in Safari. Classify unexpected foreground changes
with a fixed vocabulary. Report only process presence and a crash marker.

## Real client crash investigation

[The intermediate reading check](https://github.com/mkusaka/tsugu/actions/runs/52638601301)
found a crash report and no live input method after the TextEdit mismatch.
Safari then lost foreground status to Settings. Limit stack diagnosis to a
fixed list of function categories. Simulate process probes in the portable
test, isolating its home directory and checking redaction.

[The Apple retry run](https://github.com/mkusaka/tsugu/actions/runs/52637221672)
passed the numerical suite and compiled both editor-accepted completions.
Qwen exact replay p95 was 3 microseconds for 20 trials. Fresh first-token
p95 was 169 and 309 ms across two harnesses. The latency goal remains open.

## IMK activation lifecycle

[The diagnostic run](https://github.com/mkusaka/tsugu/actions/runs/52641337647)
caught SIGSEGV in objc_msgSend during repeated InputMethodKit activation
and deactivation. Both drivers observed Settings in front. Test a server-owned
candidate window retained across controller replacement, keeping all candidate
data per client. Finish only the verified Input Sources sheet on a disposable
runner and quit Settings before changing the keyboard source. Preserve the
native selection checks, exact intermediate content and final assertions.

## Separate keyboard synthesis from composition

[The server-window trial](https://github.com/mkusaka/tsugu/actions/runs/52644631375)
kept the IME alive with no crash report for either driver. TextEdit still
failed at the reading and Settings returned in Safari. Compare hardware key
codes with XCTest key synthesis. Use CGEvent only with existing posting access
on the disposable runner, after checking the exact foreground host as well as
the scratch editor. Never ask for access or replay a failed key. Continue to
require the same marked text, conversion and SKK results.

## Independent input-context client

[The keyboard driver trial](https://github.com/mkusaka/tsugu/actions/runs/52650577572)
had no pre-existing CGEvent posting permission in TextEdit. The XCTest
path delivered a literal tail. Both original controls passed. Exercise
an independent signed AppKit process as well, with a key window, its own
NSTextView and the system-selected input source. Check the actual marked
range state at each boundary. The client cannot access the Rust controller
or write expected text into the view. Keep the original GUI trials.

## Native event negotiation

[The signed client run](https://github.com/mkusaka/tsugu/actions/runs/52658150277)
confirmed the selected source inside NSTextInputContext but the first kana
was not marked. Request key-down events explicitly. In a disposable build
only, record whether each IMK callback was reached at least once using
empty markers in an isolated directory. No input values, counts or client
identifiers are collected. Classify Settings foreground changes without
interacting with any permission controls.

## Identify the system sheet without accepting it

[The callback trial](https://github.com/mkusaka/tsugu/actions/runs/52662493935)
reached server creation, controller creation and recognizedEvents. Neither
the key handler nor marked-text delivery was reached. Both GUI clients
observed a System Settings sheet. Inspect a fixed vocabulary of system
control labels on that sheet. Never log raw strings or approve a prompt.

## macOS 26 first-use prompt and editor coverage

[The sheet diagnostic](https://github.com/mkusaka/tsugu/actions/runs/52667937436)
matched Tsugu, input, enable, source, Allow and Don’t Allow. Registration,
selection and activation callbacks alone do not establish permission for
the first key. No confirmation was clicked in this run.

Run the same real Qwen fixture in pinned Cursor and VS Code, each using
a new profile, isolated daemon and synthetic document. Validate typed-prefix
and whole-hole acceptance by compiling the saved Rust. Run both clients
even if the first fails and propagate either failure.

## Prepared projection comparison

[Both editor hosts](https://github.com/mkusaka/tsugu/actions/runs/52674335291)
passed nine steps with real Qwen and compiled four accepted bodies in total.
Fresh FIM p95 exceeded 300 ms. Evaluate splitting large prepared projections
across at most four workers by output rows. Keep BLAS as the default and
compare with an unsplit control on the same VM. Check a non-aligned tail
against a single BLAS call using exactly representable dot products.

## Reject nested projection parallelism

[The same-run comparison](https://github.com/mkusaka/tsugu/actions/runs/52678363375)
measured 20 Qwen trials per sample with 1,975,844,864 prepared bytes.
Fresh FIM first-token p95 was 144 ms before splitting, 324 ms with output
row splitting and 169 ms after disabling it. Short zenz-v2 first-token p95
was 64 ms split versus 34 ms in the following control. Remove the slower
variant. The experiment remains reproducible at commit 0addb34. Independent
latency samples on hosted VMs still vary beyond the target.

The [desktop trial](https://github.com/mkusaka/tsugu/actions/runs/52674335303)
observed the same first-use prompt in both clients. The subsequent model-free
VS Code test stopped at the commit stage. Both isolated real-model editors
passed. Run the model-free editor tests before TIS registration to keep
the system sheet out of their focus path. Keep every assertion enabled.

## Composition, panel ownership and request lifetime

Two SKK regressions reproduced before correction. Cancelling an okuri
lookup could flatten a multi-kana input unit into separate edits, and
passing through a control character could commit the current candidate.
Preserve the raw key sequence only when it reproduces the same reading.
Check the stem boundary separately so a trailing n cannot absorb a vowel.

Issue a fresh presentation token whenever a controller publishes candidates.
A delayed clear cannot hide another controller's panel. Recheck the token
after calls that can reenter AppKit. Portable tests exercise nested updates
and delayed cleanup. First-use diagnostics now distinguish a single verified
Settings sheet from unrelated interruptions and crashes. They never select
a response. Preserve a failing result until actual input is verified.

The daemon now measures the complete frame budget from accept, including
queue time. A partially delivered request must not extend the two-second
limit or modify history. Exercise stalled reads, an expired queued frame,
the wire-size boundary and recovery with a split UTF-8 scalar.

For Qwen, compute a rotary factor table once per tile and reuse it across
query and key heads in all layers. Compare the output to the previous
per-head implementation at multiple absolute offsets. Report the isolated
kernel separately from end-to-end editor latency. The table uses 8 KiB for
32 positions at head width 64 and has no cross-request lifetime.

Ran pinact run -u and updated the installer action to v2.91.13.

## Check shared panel ownership continuously

Verus checked six candidate-panel properties and five completion-ticket
properties with zero errors. The proof assumptions and replay commands are
in [Verification boundaries](../verification/README.md). The new Linux
workflow verifies the downloaded tool archive before executing it.
The [Linux regression run](https://github.com/mkusaka/tsugu/actions/runs/52692038099)
passed 136 nextest cases and all 26 socket E2Es. The four transport-only
cases were skipped in the additional stdio run.

## Hosted first-use authorization

The main desktop workflow may confirm Tsugu input-source activation only
on a disposable GitHub-hosted Mac. Check the installed signature, executable
and plist against this build and select the exact registered source. Trigger
first use in a separate synthetic client. A dedicated XCTest requires the
known Settings sheet, standalone Tsugu name, two expected buttons and no
unrelated prompt. Only this test may click Allow. Other permissions and
personal machines are outside its scope. A successful confirmation never
counts as a conversion. Rerun the independent host and both GUI clients.

The preceding [state proofs](https://github.com/mkusaka/tsugu/actions/runs/52692454321)
passed all eleven obligations in CI. Local Ohm release RoPE medians at
24 tokens changed from 1.695 ms to 0.098 ms in the isolated microbenchmark.

## Conversion and editor response

Use attested compound spellings to disambiguate object and verb phrases.
The [dictionary evaluation](dictionary-evaluation.md) records the comparison
and the stricter pinned gate. Preserve multi-word editing and candidate
alternatives.

The inline provider now coalesces rapid automatic requests while explicit
invocations start immediately. Optional symbol and definition lookups share
a 25 ms deadline. Measure provider p50, p95 and p99 in bounded numeric bins,
without retaining file names or source. A local full Qwen provider trial
missed an insertion while other heavy inference benchmarks were active.
The isolated retry passed with the same 4500 ms correctness deadline. This
does not establish latency under contention.

Expand the hosted trial with an isolated Chrome profile and a signed
AppKit Tab client. Seed only synthetic local history in a separate daemon
and restrict requests to the expected host and fixture pairs. Check each
preview before accepting it or changing the text at an unchanged caret.

## Hosted round trips, editor conversion and speculative work

[State proofs](https://github.com/mkusaka/tsugu/actions/runs/52696352863)
passed after the hosted timing probe was introduced. Desktop control and
selected-source jobs queue independently. Verify real IME conversion in
isolated VS Code and Cursor instances with their inline provider disabled.
The observer must see a real document change and matching saved bytes.
Run digit-only controls separately on the login without Tsugu.

An opt-in timer precomputes kana offers for complete hiragana at the end
of composition. Typing or deactivation invalidates the work. An abstaining
generator can no longer reorder existing dictionary candidates. See the
[performance notes](performance.md) for inference and the
[allocation benchmark](dictionary-evaluation.md) for N-best memory traffic.

The Terminal fixture uses a one-use foreground reader on a disposable
login. It requires an acknowledgement before each key. The PTY preflight
accepts only exact bytes and the expected count. The real test never types
a command or presses Return. The model workflow checks shared Qwen
decoding, cancellation in either order, reset during generation and
independent scopes over actual Unix sockets. A socketpair preflight covers
framing on hosts without listener access.

## macSKK comparison and formal conversion checks

[The preceding hosted build](https://github.com/mkusaka/tsugu/actions/runs/52696352884)
passed both operating systems. [macSKK behavioral fixtures](macskk.md)
exposed three differences. Resolve pending n before Space, preserve the
stem on interrupted okuri and consume Enter in empty registration to
avoid submitting a host form. Keep the completed suffix on cancellation.

Verus checked four [bucket invariants](../verification/README.md) alongside
the existing eleven panel and ticket obligations. Indexed Safetensors
loading checks file and tensor membership across shards before decoding.
The synthetic dense and expert models exercise successful decoding and
reject swapped, missing and extra entries or wrong payload totals.

Four more SKK cases cover late Shift and pending double n. The synthetic
AppKit receiver also finishes composition during insertText. A changed
revision prevents the outer callback from restoring an obsolete mark.
The Terminal trial waits through one additional read interval to catch
extra bytes at shutdown. The passive conversion probe independently omits
each of the three grants and checks a valid warmup response cannot reach
the client. The post-Space offer must come from a new anchored request.

## Revocation and first-use testing

Reset now advances the server generation while removing local history.
It revokes queued and running completions, including repeat fallback.
The Qwen regression synchronizes a second Unix-stream request with an
active decoder, then exercises reset and disconnection on each side.
The test passed locally in an optimized Ohm build. The hosted model
workflow now also reacts to daemon and fixture changes.

Keep the disposable AppKit priming client alive until the first-use
XCTest returns. Bypass the sheet interaction only after verifying actual
marked reading, conversion and committed text while the exact source
and synthetic client are active. Missing UI alone never indicates success.
The follow-up host tests still run independently.

Both OS jobs on [the preceding revision](https://github.com/mkusaka/tsugu/actions/runs/52697403088)
passed. The latest local suite passed 165 tests with six environment-specific
tests skipped. The public dictionary gate retained all 36 first choices
and commits and 12 identifiers. The indexed loader now rejects duplicate
tensor names before JSON conversion could replace an earlier definition.

## First-use timing on the disposable login

[The earlier signed desktop job](https://github.com/mkusaka/tsugu/actions/runs/52696352961/job/163084984567)
registered and enabled Tsugu. The dedicated first-use test could not find
the sheet in the foreground. The client missed its first mark, TextEdit
reported an interruption and Safari subsequently identified the expected
activation sheet. Only server, controller and event recognition markers
were present. No successful activation or IMK conversion was observed.

Retain the input context during XCTest and match its randomized window
title to the test. Look for an existing Settings sheet before requiring
foreground ownership. If the input client is still foreground with no
modal and no sheet, use one element-targeted key in its unique text view
to elicit first use. Never click a background control. Require the exact
activation fingerprint and product name again immediately before Allow.
Failures emit fixed categories and the other applications are tested
independently.

## Desktop runner coverage

Exercise the same isolated host and selected-source jobs on macOS 15
and 26. Keep each OS and job in its own concurrency group so a waiting
control cannot serialize input routing on another image. Preserve the
existing macOS 26 group for in-flight trials. Both use the same exact
product and sheet checks. An unfamiliar prompt is a failed trial.
Timing and feature results belong to the individual image.

The latest Ohm suite passed 167 tests, with six environment-specific
tests skipped. Linux CI and [row, panel and ticket proofs](https://github.com/mkusaka/tsugu/actions/runs/52706960878)
passed on the row-local implementation. Continue tracking macOS separately.

## Separate the first real document from the consent check

In [the retained-client run](https://github.com/mkusaka/tsugu/actions/runs/52699674445)
the dedicated client stayed open, but the sheet was missing. TextEdit
then reported an interruption and Safari detected the exact activation
prompt. Reproduce that sequence with a single key in an empty random
TextEdit document before checking Settings. The trigger target contains
no consent code. An interruption can lead only to a fresh inspection by
the separate restricted XCTest. Require the same product, button pair,
foreground application and absence of other prompts as before.

Reuse the unique empty document on the real input trial. Reject changed
files, symlinks and ambiguous windows. The trial still requires reading,
conversion, cancellation, middle edits and SKK. Thirteen runner tests
and five Chrome harness tests pass locally. The hosted run determines
whether this reproduces the prompt.

## Two desktop images and native candidate reuse

The [first macOS 15 run](https://github.com/mkusaka/tsugu/actions/runs/52709425578)
failed the synthetic view lookup. TextEdit then reported an interruption.
Safari classified the activation sheet with one additional keyword,
"keyboard". Recognize that exact variant only on 15, with the same
product check and modal and button constraints. No other control is
eligible for an automated click.

Cursor failed the control's initial isolation check on 15. Give transient
startup terminals ten seconds to disappear before creating a file, keep
the provider and terminal checks, and distinguish persistent terminals
from a loaded provider in the fixed diagnostics. Eleven observer tests
passed, including both transient and persistent terminals. The Terminal
control timed out restoring the pseudo-terminal. Consume its synthetic
banner just as the real terminal would before testing raw input.

Candidate snapshots last for one presentation. Releasing the panel,
transferring ownership or entering secure input discards the retained
array. Two presentations with 4,096 callbacks each built two arrays in
the regression test. The hosted AppKit probe measures both construction
and repeat reads for 4 and 256 entries, after 32 warmups. It reports the
build mode so debug measurements are distinguishable from release timings.

## Candidate key routing, popular phrases and hosted timings

Route IMK keys to the active controller first. Return must dismiss a
preview and reach the host. Escape must dismiss it and leave the next
Tab to the host. The native client counts ordinary host commands and
checks the caret and exact text after each step. Require five independent
preview markers and four English requests plus one Japanese request.

The first 32 lexical rows can omit a frequent phrase even with a short
prefix. Combine them with up to 32 repeated text rows in frequency order
from the same scope, using a partial index maintained by SQLite. This
remains approximate when many unrelated frequent phrases fill that list.
Test an index upgrade, a phrase beyond the lexical window, another scope,
and reset. The 100,000-entry replay also checks the broad prefix.

Compare 20 automatic previews with 20 explicit completions on the Apple
model job. Alternate order and use fresh scopes under a resident model.
Time the socket round trip and count shortened results. Independently
repeat the mixed public dictionary trace in three processes with 100
initial and 300 edited conversions per process after warmup. The Linux
reporting loop produced all six expected rows. The local executor went
offline before the latest native changes and history migration could
be compiled. Check the corresponding CI results before release.

## Check delivery inside the activation transaction

[macOS 26](https://github.com/mkusaka/tsugu/actions/runs/52717539315)
closed the verified Tsugu activation sheet. After the source was restored
and selected again, the fresh AppKit client received no marked kana and
Safari saw the same sheet. Probe a fresh client before restoration.
A second pending client can lead to at most one independent inspection
using the same restricted XCTest. Require a fresh proof of marked kana,
candidate and commit. A failed inspection never triggers another click.

The same run measured a debug candidate bridge p95 of 24,792 ns for
four new candidates and 125 ns for a repeated callback. At 256 candidates
it measured 2,947,458 ns versus 916 ns. These include no display time.
All seven pseudo-terminal simulations passed. The live control could
not verify its reader. Check its title, reader marker, unique view,
process ownership and challenge separately with fixed failure labels.
Use an inert default shell in the isolated Cursor fixture only and start
monitoring terminal creation before opening the document.

Compare 384 and 2048 MiB of prepared matrices with separate disposable
Apple model daemons. Keep the installed memory policy unchanged.

## Verify a fresh document and distinguish the trigger from typed input

The [macOS 15 trial](https://github.com/mkusaka/tsugu/actions/runs/52726837442)
closed the first sheet. The next in-process client still had no marked
kana and no second sheet appeared until a real client typed again.
Revisit the same synthetic TextEdit view before the second inspection.
The activation check still requires an independently verified sheet and
a fresh client. Use a separate, empty document for normal acceptance.
Check both random window titles if both exist. Never edit the previous
document during the acceptance test.

The Terminal control reached a unique, read-only transcript. Use its
visibility, title, nonce, exact process and foreground reader challenge
to identify the target. Preserve the ban on commands, Return and
application-wide keystrokes. Cursor now reports fixed attachment stages
without window titles, accessibility values or source text.

The [Apple model comparison](https://github.com/mkusaka/tsugu/actions/runs/52726837444)
passed both socket budgets. On this runner increasing preparation from
384 to 2048 MiB moved automatic preview p50 from 214 to 151 ms and p95
from 539 to 281 ms. All 40 previews were shortened. Initial dictionary
conversion p95 stayed within 2.26 ms across three processes. The 100,000
row macOS 15 desktop fixture returned the frequent phrase beyond the
lexical cutoff with broad-prefix p95 of 0.090 ms via stdio. Retain the
lower default memory budget until device testing confirms the tradeoff.

## Fresh input contexts on both OS images

[The control runs](https://github.com/mkusaka/tsugu/actions/runs/52751948273)
identified Cursor's process on both images but stopped while attaching
XCTest. Resolve the verified running application in Launch Services before
attaching. Register only the pinned Cursor bundle when that mapping is
missing. Distinguish terminal challenge creation, replay, missing response
and lost foreground ownership before sending any character.

On macOS 26, the trigger document changed during activation. Leave that
document untouched. A second trial uses a separate blank document and a
distinct random title, with each previous window identified separately.
Normal acceptance continues in a third document and checks its own input.

[Both ordinary CI targets passed](https://github.com/mkusaka/tsugu/actions/runs/52751948310).
On macOS the core p99 was 11.667 µs for standard input, 2.208 µs for SKK
and 17.791 µs for mixed input. Native routing remains an independent gate.

## Keep Terminal requests with the fixture owner

[The macOS 15 control](https://github.com/mkusaka/tsugu/actions/runs/52768188811)
identified the dedicated Terminal transcript but failed when XCTest tried
to create a challenge. The fixture owner now receives a fixed stdout
message containing the random fixture name and next counter. Only the
parent creates numbered requests. Duplicates, mismatched trials, excess
keys and stopped readers fail closed. The reader still checks foreground
ownership and exact bytes. The observer must see the acknowledgement
and revalidate the target before each key. Exercise the relay with a
synthetic subprocess before opening any application.

The same control failed to register Cursor from a temporary directory.
Stage the pinned signed bundle inside a unique per-trial subdirectory of
the disposable login's Applications folder. Verify the staged copy and
register it before XCTest attaches. Clean up only that trial directory.

## Portable follow-up after a08439a

- Replays now cover SKK registration and reading edits, unchanged segment
  boundaries, custom overlapping romanization rules, adjacent-key mistakes
  and mixed-script reconversion. See the [additional dictionary cohort](dictionary-evaluation.md#separate-sentence-and-identifier-cohort).
- History tests cover completing inside learned text after a restart and
  skipping existing right context. The 100,000-row stdio probe added a
  continuation hit and miss. In one shared Linux release run their p95
  times were 0.964 and 2.322 ms over 100 samples each.
- The editor retains timely identifiers when the other definition provider
  stalls. The daemon can interrupt Rust parsing and join identical active
  requests before parsing. Test results from the extension host mock do
  not measure adoption in an editor.
- The two pinned zenz models passed the NumPy comparisons. On the synthetic
  24-row kana set, unrestricted exact counts were 11 for the sample
  dictionary, 19 for v1 and 21 for v2. The confidence filter offered 11
  and 10 correct spellings respectively, with five and four new exact
  references. Under concurrent build load neither model added a candidate
  within the asynchronous budget in a separate stdio run. Reproduce with
  `python3 tests/daemon_quality.py --async-offers --stdio-only` on a host
  without Unix sockets. Default runs still require disconnect recovery.
- The pinned Qwen arithmetic completion compiled twice. A loaded CPU model
  needed 4.061 s for the first complete reply and 0.001 s for the identical
  retry under load. Neither number measures first visible editor latency.
  Public fixtures and private profiles remain outside the repository.
- Real application routing, sustained personal use, actual acceptance,
  energy, installed upgrades and final release qualification remain open.

### Deadline and verification checks

On a shared Linux CPU with four Rayon threads, the 40 ms foreground
budget produced zero worker replies in 24 requests per model for either
ranking policy. All replies used dictionary fallback. The 500 ms
background run below measured the first request and an immediate identical
retry separately. The dictionary covered 14 of the 24 references.

| Model | First worker replies | First new exact candidates | Additional exact candidates on retry only | First round trip p95 |
| --- | ---: | ---: | ---: | ---: |
| zenz v1 | 17 | 3 | 2 | 504.253 ms |
| zenz v2 | 16 | 1 | 2 | 504.003 ms |

These counts vary with contention. The retry column measures a second
request with the same scope and input. Neither model met the interactive
neural conversion target here. Under load the editor fixture also returned
a partial arithmetic expression at its 4.5 s deadline. A repeat completed
both provider scenarios with the same budget.

The six opt-in Rust model tests passed in release mode. Kani checked 64
offset harnesses. Verus verified 30 obligations across four abstract models.
See [verification boundaries](../verification/README.md). The Linux host
denied Unix socket binding and LeakSanitizer failed its clean control.
Socket recovery and leak checks remain open on a compatible runner.

## Hosted controls and local regressions after c9db0ae

The [desktop tests at d434df4](https://github.com/mkusaka/tsugu/actions/runs/53194891091)
separate typing in a clean login from actual IMK routing. On both macOS
15 and 26 the clean TextEdit, Safari, Chrome and VS Code controls passed.
The Cursor control stopped at selection on 15 and focus on 26. The
Terminal digit control passed on 15 and reported an interruption on 26.
Both deployment rehearsals passed using the same revision for the upgrade.
The selected source on 15 failed first-use confirmation and independent
AppKit delivery. Successful registration alone cannot qualify a release.

A Linux stdio rehearsal switched from `c9db0ae` to `01a8bab` and back
with a single disposable history database. The new daemon completed a
value from the baseline and the older daemon read a Japanese value added
after the upgrade. To repeat with two release builds, pass the old and
new daemon paths to `python3 tests/desktop/lifecycle.py --history`.
This checks SQLite compatibility independently of the signed application,
launch agent and installer.

On the same Linux revision the pinned Qwen extension fixture produced the
exact insertion for a typed prefix in 1,452 ms and for the entire hole
in 1,800 ms. The 20 repeated-line stdio previews had a p95 of 0.799 ms.
The two paths have different workloads. A separate loaded run returned
three of five expected characters at the 4,500 ms deadline and five on
retry. The test keeps that first result as a failure. These are synthetic
measurements on a shared CPU, without display time.

The four abstract Verus models now verify 36 checks, including three
ranking traversal lemmas. The zenz retry test at `a3d1cd8` matched the
uninterrupted order and scores for 日本語, 日本 and 日本語入力. With a
warm prompt and a cooperative 40 ms budget per request, v1 needed 18 calls
and v2 needed six. Longest calls took 51.8 and 42.6 ms respectively.
The foreground latency gate remains open.

## Hosted routing and separate model measurements

On both macOS 15 and 26 the [desktop run at d434df4](https://github.com/mkusaka/tsugu/actions/runs/53194891091)
reached the server, controller and recognized-event probes. The first
marked kana did not appear in the independent input client. Neither
system reached the event handler probe. TIS selection and two confirmed
activation sheets were insufficient evidence of delivery. The later
hosted build records completion of superclass activation and deactivation
separately. These markers record presence only, without client text.

At `46d231e`, [workspace CI](https://github.com/mkusaka/tsugu/actions/runs/53197101837)
and [Apple model validation](https://github.com/mkusaka/tsugu/actions/runs/53197101913)
passed. The latter ran fresh-scope Qwen previews 20 times per setting.
The p95 was 232.40 ms with 384 MiB prepared and 199.15 ms with 2048 MiB.
These are RPC measurements without display time. Both zenz versions fell
back on all 24 full-ranking requests at both preparation settings.
With a separate 500 ms background budget the first responses added five
exact candidates on v1 and four on v2 at p95 182.834 and 176.408 ms.
An added candidate measures availability, not acceptance.

At `2e95abb`, the 48 fixed synthetic sentences with the public dictionary
had 45 exact first choices and 48 matches within eight candidates.
Resizing reproduced 90 of 91 requested committed prefixes. Selecting the
known reference candidate before editing reproduced 91. The latter
assumes knowledge of the answer. Neither result is held-out validation.

At `8a65cbe`, local Verus checked 44 obligations across four abstract
models. The new offset lemmas and their assumptions are described in
[verification boundaries](../verification/README.md).

## Sparse model and hosted resource checks

On Linux, the [Palace-9 checkpoint](https://huggingface.co/lewismoten/palace-9/tree/7f6bef6b22b41448eeea57bd6a08d14d4fff648d)
exercised the Safetensors loader and shared and routed experts with
trained weights. Across 18 synthetic move histories, all 4,698 output
scores agreed with the independent NumPy float64 implementation to
within 0.000013. The top choices also matched under incremental decoding.
Interrupting and resuming each request reproduced the uninterrupted
batch exactly. This small game model does not measure code completion
or Japanese conversion quality.

On [macOS 26 at d434df4](https://github.com/mkusaka/tsugu/actions/runs/53194891091/job/164728510343)
the signed IME and idle daemon had median RSS of 27,000,832 and 3,801,088
bytes over 61 samples in 62.62 seconds. Both CPU deltas were zero.
The median of five portable p99s was 4.708 µs for standard input,
1.750 µs for SKK and 7.541 µs for mixed input. This excludes key
delivery through the selected system source, which failed in the same job.

## System input, inline providers and idle measurements

On [macOS 15 at d58cd9d](https://github.com/mkusaka/tsugu/actions/runs/53197534103/job/164736897922)
and [macOS 26 at aaf58ab](https://github.com/mkusaka/tsugu/actions/runs/53199180821/job/164742099637)
the signed source was enabled and selected. All three fresh client probes
received literal input, including the probes after each of two confirmed
activation sheets. The server, controller and event-mask markers appeared.
Neither job reached the event handler. Both builds predate the separate
superclass activation markers. Both independent NSTextView tests missed
the first marked kana. System-selected input remains blocked.

The independent inline provider completed two acceptances in each of
VS Code and Cursor on each image. These runs predate the expanded
partial-acceptance, simultaneous-provider and suffix-edit trials.

| Image | IME sampled peak RSS, bytes | Daemon sampled peak RSS, bytes | Idle duration, s |
| --- | ---: | ---: | ---: |
| 15 | 13,942,784 | 3,719,168 | 62.65 |
| 26 | 27,033,600 | 3,817,472 | 62.15 |

Each process had 61 samples with no measured CPU counter increase.
These idle observations cannot establish energy use during typing.

## Portable regression results

[Ubuntu at c6febd0](https://github.com/mkusaka/tsugu/actions/runs/53205318728/job/164761557989)
passed the 38 socket tests, LeakSanitizer controls, and history and
registration replay from c9db0ae through the new daemon and back.
The test uses standard I/O for the cross-build replay. The installed
launch agent and application bundle require the separate Mac controls.

At `697969a`, the pinned public dictionary reproduced 36/36 baseline
commits and 22/24 longer commits, rising to 23/24 with the literal
identifier setting. The [additional Mozc comparison](references.md)
matched 98/155 first choices and 144/155 within eight. The 100,000-row
history replay and return to the baseline daemon also passed locally.

## Registration compatibility and Mac controls

[Ubuntu at 9293441](https://github.com/mkusaka/tsugu/actions/runs/53209326363/job/164774275495)
passed 325 nextest cases with 30 skipped. Both socket and stdio suites
ran 38 cases. LeakSanitizer passed its positive and negative controls
and replayed all five targets, including the edit comparison. The old
daemon read the ordinary stem and the following registration after the
new format's conditional okuri header. The current IME test recovered
separate preferences for 描く and 書き after a legacy append.

With the pinned dictionary at `516b083`, using the spelling of an
attested compound across の raised the public regression result from
98 to 99 first choices out of 155. Top eight stayed at 144. The 36
baseline and 24 longer cases retained their previous commit counts.
This is a development comparison.

[Clean macOS 15 at aaf58ab](https://github.com/mkusaka/tsugu/actions/runs/53199181204/job/164742101322)
passed ordinary keyboard input in TextEdit, Safari, a Chrome textarea
and VS Code. The deployment trial passed installation, crash recovery,
history restore, upgrade, rollback and removal. The Chrome editable
element missed its ready state, Cursor lost foreground status and
Terminal reported an unidentified interruption after one acknowledged
request. All three failures occurred in controls without Tsugu input.
These controls do not establish delivery of IMK events.

### Local replay and hosted application checks

At `c35c7f5`, the Linux workspace passed 337 Rust tests with 31 ignored.
The standard I/O suite passed 36 cases. Four socket cases were skipped
because the local environment denied socket creation. The Apple Silicon
target passed Clippy with all features. Running AppKit still requires macOS.

The [macOS 15](https://github.com/mkusaka/tsugu/actions/runs/53209326400/job/164774275590)
and [macOS 26](https://github.com/mkusaka/tsugu/actions/runs/53209326400/job/164774275324)
desktop runs at `9293441` reached controller activation but recorded no
key handling. The isolated input host received literal text. Both editor
trials also reported a stale suggestion after editing the suffix. Later
changes exercise the ownership of delayed previews, track suffix edits and
report independent editor scenarios after a mismatch. These failures remain
open until the hosted trials demonstrate the expected visible and saved text.

An earlier Linux AddressSanitizer run at `e1f0cb7` completed 25,000 inputs
each for dictionary, edits and events with a 512-byte limit. Local leak
detection was disabled because the sandbox denied tracing. See the hosted
Ubuntu results above for separate LeakSanitizer controls.

### Session replay, conversion and system delivery

The Linux CPU replay at `fcc4952` used 384 MiB of prepared weights and
24 development cases per model. With quick ranking disabled, neither
zenz version returned within 40 ms. Both fell back 24 times. Enter
matched 11 references and the session offered 14 correct choices.

A separate `--after-offer --replay-ime` run requested an asynchronous
offer before conversion. The daemon ranked 17 references first for V1
and 15 for V2. Enter still matched 11 for each. Reordering the existing
16 choices cannot add a missing surface. This sequence exercises the API
and does not establish that installed clients issue both requests.
With `--async-offers --stdio-only --replay-ime`, explicit extra choices
raised selectable coverage to 19 for V1 and 16 for V2. Two V2 requests
fell back. Neither model changed the default Enter result.

At `fa784c5`, the matrix replay matched 99/155 public Mozc cases first
and 144/155 in the first eight. The standard set matched 36/36 and the
extended set matched 22/24 by default and 23/24 with configuration.
The four standalone Verus files passed 53 checks including both new
bucket comparisons. See the [proof assumptions](../verification/README.md).

At `48e02b0`, basic keyboard controls on [macOS 15](https://github.com/mkusaka/tsugu/actions/runs/53260707193/job/164938841917)
and [macOS 26](https://github.com/mkusaka/tsugu/actions/runs/53260707193/job/164938842200)
still failed in Chrome contenteditable and the Cursor terminal check.
The [selected-source run on 26](https://github.com/mkusaka/tsugu/actions/runs/53260707203/job/164938842380)
received literal input and both editors reported a stale suffix after
12 of 19 stages. A separate [key-data experiment](https://github.com/mkusaka/tsugu/actions/runs/53263074471/job/164946284670)
at `c88c58b` observed controller activation and retained source selection
but no key-data callback. Window and context probes both missed the first
marked kana. These results predate later changes and leave delivery open.

### Context selection and keyboard coverage

At `4276370`, the Linux workspace passed 372 tests with 32 ignored.
The stdio suite passed 36 with four socket skips. History and registered
words survived the baseline, upgrade and rollback sequence.

In the 100,000-entry replay, one longer key in another context filled
the global continuation window. The earlier daemon lost the preferred
shorter phrase. Probing matching key lengths in the active context
restored it while retaining the longer match without context. Over 100
stdio samples the overlapping cases took 3.697 ms p95 with context and
2.630 ms without. The dense continuation case took 3.992 ms p95.

The two-thread CPU replay used 384 MiB of prepared weights. After Space,
11/24 references committed directly and 14/24 were reachable with at
most one arrow key followed by Enter. With asynchronous offers enabled,
this rose to 18/24 for V1 and 17/24 for V2. The default stayed at 11.
Seven V1 and six V2 background requests fell back. Full foreground
ranking missed 40 ms in every case on both models. These counts vary
with host load. The [ranking measurements](../crates/tsugu-inference/README.md)
record a later CPU change at `b224127` separately.

The [macOS 15 desktop run](https://github.com/mkusaka/tsugu/actions/runs/53260707203/job/164938842749)
at `48e02b0` also showed activation without a key callback. The input
host missed the first marked kana. Both editors failed at the suffix
change after 12/19 stages. That revision predates the batched partial
edit fix at `580a9b3`. Installed editor behavior still needs confirmation.
