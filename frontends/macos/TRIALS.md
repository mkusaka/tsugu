# Desktop qualification record

Run in a separate test login with synthetic fixtures. Do not sign in to a personal or work account for automation. Never post test content, send a draft, execute shell input or upload raw traces. Record timings and pass counts privately. Keep a working alternate input source enabled throughout.

## Qualification entry point

From the repository root, run the default checks on Linux or macOS.

```sh
python3 frontends/macos/tests/qualify.py
```

This checks the bundle metadata, simulated app failures, timing parser, authorization gates, host allowlist and evidence validator. On macOS it also compiles the AppleScripts in a temporary directory. It never starts a live trial or creates a qualification record. A zero exit status here means only that the self-tests passed.

For an attended trial, use a **separate, non-root, offline macOS login** with no accounts, contacts, restored documents or other work open. Install Tsugu, enable the sample dictionary, select Tsugu and start its daemon. Grant the test terminal Accessibility and Automation permissions only in that login. Prepare the release example and enter the interactive runner.

```sh
cargo +ohm build --release --locked -p tsugu-ime --example event_profile
python3 frontends/macos/tests/qualify.py --live --dedicated-login
```

The flags and typed confirmation attest to a dedicated login. The program cannot verify account isolation. It requires an interactive terminal and asks separately before driving TextEdit, Safari, VS Code or Cursor. Choose `run` only for a prepared application. The Safari fixture is a local page. The editors use temporary profiles with extensions disabled. Close temporary windows when prompted. No other app gets an automation command. Skip a missing fixture or mark it blocked. Never simulate a pass by substituting another app.

The TextEdit trial first commits `日本語`. It then types `nigo`, moves one kana left, inserts `hon`, moves right and requests conversion. Two Escape events must leave only the previous commit. Repeating the edit and pressing Return without conversion must append `にほんご` exactly once. The final SKK check requires `日本語にほんご書く` with no extra newline. The preflight checks the scripted sequences and expected document snapshots. The portable Rust replay exercises their intermediate composition states. The hosted XCTest and the attended trial both inspect TextEdit itself.

Choose `run` at the profile prompt only once both Tsugu processes are active, no composition is pending and the system has settled. Leave the keyboard alone until the terminal asks for the first manual result. This row requires 61 idle samples per process and five complete replays. Passing that row records **measurement completeness**. If the sampled IME peak exceeds 200,000,000 bytes the runner keeps the profile, marks idle as failed and stops. A lower reading still requires review of CPU recovery and active residency. Evaluate latency and energy separately using the native traces below.

Enter manual observations from the host table for both dictionary series. The last prompts cover native keyboard and dictionary timing, neural conversion or fallback, idle CPU and residency, power recovery, English and Japanese Tab, code completion, offline isolation and daily use. For the idle row require the RSS gate as well as idle CPU recovery. For offline isolation verify no unintended network transfer or cross-client learning. For daily use review the private session counts and any forced fallback. Leave unavailable observations as `not run` or `blocked`. A failure stops the run. Never type content, names or diagnostics at these prompts.

Each confirmed session creates a fresh mode-0600 `.tsugu-trials-*.json` file in the test login's home directory. It holds fixed status labels, counts and numeric profile measurements. Retain it privately, separately from version notes. No prior result is imported. In live mode exit 0 requires all 35 rows to pass in that record, including manual attestations. Exit 1 indicates an incomplete or failed run and exit 2 indicates rejected arguments or declined confirmation. A complete record covers these trials alone. CI, formal verification and unresolved defects still require independent review.

## Repeated timing

```sh
cargo +ohm build --release --locked -p tsugu-ime --example event_profile
python3 frontends/macos/tests/profile_input.py --self-test
python3 frontends/macos/tests/profile_input.py --runs 5
```

The report is JSON on standard output. A fresh process reports dictionary initialization, creation of a session, seven letters, conversion and commit. The wall measurement also includes Python subprocess launch and teardown. Filesystem caches remain intact. Warm runs repeat each scenario inside a separate process after 1,000 warmup events. Compare the median of the five p99 results within each scenario. Preserve individual runs to reveal variability. These numbers exclude the OS event bridge, candidate UI, daemon model loading and real dictionaries.

To sample a running macOS IME, select Tsugu in an empty TextEdit document, finish composition, close all suggestions and leave the keyboard untouched. Start the following command from a second local terminal with Tsugu running. Idle sampling finishes before the replay begins.

```sh
python3 frontends/macos/tests/profile_input.py --idle-seconds 60 --runs 5
```

The optional sampler selects only the current user's exact Tsugu process names, rejects ambiguous instances and never collects command lines. Darwin's libproc task info supplies resident bytes and user plus system CPU counters. Before sampling, the driver compares 250 ms of its own CPU time with the counter delta to distinguish Mach ticks from nanoseconds. Unknown units, a decreasing counter or missing RSS invalidate the run. CPU percent is the counter delta divided by its calibrated frequency and elapsed monotonic seconds, multiplied by 100. One fully busy core is 100 percent. The peak is sampled once per second, so subsecond spikes may be missed. RSS can include shared pages. Report the daemon separately. A missing process, permission failure or invalid counter makes the trial incomplete. No PID, username, input, full file path, machine ID or subprocess output is copied to JSON.

## Native timing and energy

1. Record the Mac chip family, RAM class, OS version, power source, thermal state, app version, input length, model size and quantization, dictionary count, backend and build profile. Keep file names, local paths and actual text private.
2. Use the same release, ambient conditions and power mode across CPU, Accelerate and Metal trials. Run each backend five times. Alternate the order between rounds. Begin with a two-minute idle baseline before sampling.
3. For a cold trial, restart only the dedicated Tsugu processes in the disposable login and record startup separately. For a warm trial, replay the same synthetic fixture ten times before timing. Mark unavailable backends explicitly. A selected feature alone does not prove a GPU kernel ran.
4. For the UI path, capture a local Instruments Time Profiler trace for Tsugu while typing the sample sequence in TextEdit. Check key handler time, main-thread stalls and scheduling. Measure visible composition and first candidate separately with a local high-frame-rate capture of synthetic content. Record the capture's resolution in time. Frame timing cannot certify a sub-millisecond key handler.
5. Use Instruments' available energy or power profiling template on the target system. Compare 60 seconds idle, 60 seconds repeating the same synthetic input and 60 seconds recovery. Record wakeups and CPU/GPU activity alongside any energy measurement and its units. If only Activity Monitor Energy Impact is available, report that relative metric separately. Do not convert it to joules.
6. Confirm the IME returns to baseline after the preview expires. Repeat with daemon unavailable and under memory pressure. Never send raw Instruments recordings or screen captures to public CI.

| Gate | Evidence |
|---|---|
| Key processing | p99 below 1 ms in the measured handler |
| Dictionary conversion | p95 below 5 ms, including realistic text lengths |
| Neural reranking | p95 below 50 ms or clean dictionary fallback |
| Completion | First useful response, acceptance, stale rejection, cancellation and timeout counts |
| Residency | IME alone at or below 200 MB, daemon reported separately |
| Idle | CPU near zero with no periodic preview callbacks after expiration |

## Host trials

For every row, record the app version, run number, test mode, result, fault category and recovery action. Use `pass`, `fail`, `blocked` or `not run`. No row is considered complete based on the portable tests. If a service cannot provide an isolated offline field, leave that trial blocked. Only the dedicated TextEdit, Safari and isolated editor harnesses support optional automation.

Use the bundled sample dictionary for the first pass. Repeat with the private dictionary as a separate series. Switch to standard mode with Control Shift J, choose hiragana, type `nihongo`, press Space and Return, and require exactly `日本語`. Switch to SKK with Control Shift S and type `KaKu` followed by Return. Confirm `書く` once. Change between two scratch documents mid-composition and verify no text crosses clients. Restore defaults after each row.

| Host | Manual steps after the common sequence | Acceptance |
|---|---|---|
| TextEdit | Run the [standard and SKK smoke test](README.md). Edit before an emoji, resize the active segment and partially commit. Select `京`, reconvert, cancel, then repeat and accept | Correct UTF-16 caret, no extra newline, selection unchanged on cancel |
| Safari | Use the local textarea fixture. Toggle between two copies during preview. Move the insertion point before Tab | No stale acceptance or cross-tab content |
| Chrome | Open a blank local HTML textarea, then a contenteditable area. Test arrow keys and nested focus changes | No duplicate commit, Tab passes through without an active suggestion |
| Slack | In a disposable offline scratch composer, test inline code formatting and Escape. Never press a send shortcut | Escaping the suggestion leaves text intact |
| ChatGPT | In a disposable offline draft, test multiline editing and Shift Tab. Discard the draft without submission | A partial acceptance inserts one extended grapheme cluster, subsequent typing invalidates the old suggestion |
| VS Code | Use a new isolated file. Test native input first. In a separate trial enable only the local extension and edit the suffix during inference | No double Tab handling and no stale insertion |
| Cursor | Repeat the editor trial with other completion providers disabled. Re-enable one provider for a conflict check | Only one edit per acceptance |
| Terminal | Open an empty file in a local text editor first. Keep the shell prompt out of focus. Try Control, Option and Escape, with completion permissions disabled | Host shortcuts are preserved and no context is requested |
| Ghostty | Repeat in a scratch editor. Switch windows during SKK selection | No transfer into the other window |
| Mail | Use an unaddressed, offline, unsent scratch draft. Mix Latin text and Japanese around a line break. Discard the draft | Correct punctuation, no duplicate insertion or send |

Stop the trial on any missing, duplicated or unintended text. Restore the alternate input source, retain a minimal private synthetic reproduction and add a regression test before retrying. Track daily hours using Tsugu, forced switches, corrections, offered suggestions and accepted suggestions without keeping the text itself. Report adoption only for sessions with a nonzero offer count.

## Synthetic Linux observation

The shared Linux x86-64 runner encountered a compiler termination by SIGKILL in a development-only dependency. A single-job retry of the Ohm workspace release build succeeded with thin LTO and one codegen unit. No real dictionary or model was loaded. The five local samples below are nanoseconds. Each warm value represents a single run's 99th percentile.

| Operation | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Median |
|---|---:|---:|---:|---:|---:|---:|
| First standard sequence | 176415 | 132069 | 147612 | 287492 | 111628 | 147612 |
| Fresh process wall | 4353852 | 2692682 | 2412300 | 6005022 | 2297518 | 2692682 |
| Warm standard | 4687 | 4677 | 4857 | 5308 | 5488 | 4857 |
| Warm SKK | 911 | 1042 | 942 | 921 | 941 | 941 |
| Warm mixed | 8623 | 20500 | 9224 | 8894 | 9014 | 9014 |
| Full queue refusal | 370 | 270 | 260 | 291 | 301 | 291 |

The wide spread in fresh-process timing is a reason to report startup separately from warm keys. Desktop acceptance remains open pending a Mac run.

## Hosted desktop checks

The [Desktop acceptance workflow](../../.github/workflows/desktop.yml)
uses an ephemeral macOS login. It can also be run manually on a selected
revision. No private corpus or signing certificate is needed.

- The AppKit probe constructs real key events and an editable NSTextView
  on the main thread. An Objective-C adapter bridges the IMK selectors.
  This checks marked ranges and replacement without posting system events.
- A separate stage builds the signed bundle, verifies relocation and
  rejection of corrupted copies and registers the keyboard. The TIS helper
  enumerates the exact source, enables and selects it, runs the UI test
  and restores the original keyboard and enabled state.
- XCTest issues individual keys and checks the value in a uniquely named
  TextEdit document. A zero exit requires one passing test and zero skips.
  The test project uses Swift only in the test target. The IME stays in Rust.
- The VS Code development host uses a temporary profile, a dedicated
  daemon and three synthetic files. It checks acceptance, exclusion of a
  credential filename, then acceptance in a second source file.

Inspect each step separately. A missing GUI session, denied automation,
failed selection or skipped UI case leaves that gate open. No permission
database is modified. The VM discards Xcode logs, screenshots, result bundles,
the temporary app and local state. Hosted checks cannot measure long-term
personal adaptation or physical battery drain.

The Safari case opens a local HTML fixture. Its content security policy
prevents loading external resources. The test checks a uniquely marked
web field and waits for both the accessibility value and the page's
composition state after each commit. It runs independently of the
TextEdit result and never types into a browser address field.

Manual Desktop acceptance adds a macOS 26 VM to compare the IMK key-data callback
with the normal event route. It installs a dedicated build and runs the
same independent input host. The route marker records which handler was
registered. The callback marker records whether the handler ran. Both
markers and correct text in the input host are required. A passing
diagnostic cannot qualify the ordinary bundle.

The [clean-host controls](../../.github/workflows/host.yml) run separately
on changes to the host fixtures, native frontend, packaging or the lockfile.
The editor probes use an observer with inline completion disabled. Provider
code and its peer extension run in Desktop acceptance instead.
A manual Desktop acceptance run includes both suites. Core-only pushes
exercise the input source without repeating the clean-login controls.
Use the separate clean-host job to distinguish XCTest keyboard access from
input source selection. Its digit and deletion checks never count as Japanese
input. The same job installs the signed bundle built from baseline commit
`c9db0ae` into an empty disposable login,
asks launchd to terminate the isolated daemon, verifies replacement through a
fresh socket, restores a history snapshot, upgrades, rolls back, and checks
removal of both the app and its agent while keeping the database.
For each transition it compares the installed and backup IME and daemon
binaries with both builds. The older daemon must also read a new history
entry written by the upgrade. These are source revisions built in one job.
A migration between independently distributed releases remains open.

The AppKit trial also stalls an IPC frame, changes host selection and edits
text on both sides of the cursor. The synthetic candidate check exercises
append, rejection and explicit selection without a model. The model workflow
uses a separate VS Code process, a verified Qwen checkpoint and two Rust
documents with a hole before a closing brace. It allows a longer test timeout
for correctness. Only exact matches to the fixed arithmetic fixture go to
the compiler, and no generated program executes. The desktop workflow tests
both VS Code and Cursor with the model-free provider. Their results are
independent of the Qwen trial.
