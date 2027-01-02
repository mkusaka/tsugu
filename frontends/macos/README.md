# Tsugu for macOS

The Rust process uses objc2, AppKit, Foundation and InputMethodKit. Each client has an independent controller, composer, selection and outstanding request. Each dictionary clone shares the compact base. Startup loads the private dictionary once. An in-process dictionary conversion stays available when the daemon or model is absent.

## Installation

Run from the workspace on macOS with Xcode command line tools. Keep a second input source enabled during trials. The commands below use the local Ohm toolchain. CI runs stock Cargo.

```sh
cargo +ohm xtask bundle
cargo +ohm xtask install
cargo +ohm xtask doctor
```

The bundle step compiles the IME and daemon separately so the IME can omit the daemon feature. It signs the nested executable and application, checks the property list and verifies the signature. The default is an ad hoc signature. Set `TSUGU_SIGN_IDENTITY` to use a local signing identity. Notarization is outside the local install workflow.

Installation copies the bundle to the current user's Input Methods directory, registers it with Text Input Sources and loads a per-user launch agent with crash recovery. Enable Tsugu under Keyboard → Text Input → Edit → Add Input Source. Log out and in if macOS has cached the source list. Switch away from Tsugu before upgrades or removal.

- `cargo +ohm xtask upgrade` stages and verifies the next bundle. Activation failure attempts to restore the previous bundle and launch agent.
- `cargo +ohm xtask rollback` swaps back to the last retained application. The model variables come from the environment at invocation.
- `cargo +ohm xtask uninstall` unloads the service and removes the installed bundles. Remove the keyboard source in System Settings. Personal data and backups remain.
- `cargo +ohm xtask doctor` validates bundle metadata and signing. It cannot certify host application behavior.

Set `TSUGU_BACKEND` to `metal` or `accelerate` when installing on Apple Silicon to compile the corresponding daemon feature and select it through launchd. The default backend is CPU. Set `TSUGU_LAZY_MODELS=1` to defer loading until a request arrives and `TSUGU_IDLE_SECONDS` to a positive integer to release idle models. The installer writes these values to the local launch agent when present. Set `TSUGU_MODEL` and `TSUGU_KANA_MODEL` to local model files during install or upgrade to pass them to launchd. Set `TSUGU_COMPLETION_MS` before bundling or installing to override both the native completion request and daemon budgets. Values clamp to 10–10000 milliseconds. Without an override the native adapter waits up to 300 ms in the background and the daemon allows up to 800 ms. Reranking retains a separate 50 ms limit. No weights are bundled. Paths are resolved on the installation host and stored in the local launch agent.

## Dictionaries and privacy

The default state directory is `.tsugu` in the user home directory. Use directory mode 0700 and file mode 0600. Only synthetic fixtures belong in this repository.

| Private file | Purpose |
|---|---|
| `dictionary.bin` | Compiled base dictionary, with a small fallback on load failure |
| `dictionary.skk` | Optional UTF-8 SKK entries |
| `dictionary.tsv` | Optional Mozc-style text records |
| `registered.tsv` | Explicit SKK registrations. After a successful save, other clients of the same IME process pick up the word on their next key outside a composition or reconversion. Restart the IME to reload external changes |
| `input-profiles.tsv` | Optional initial input engine and mode for exact app bundle identifiers |
| `completion.allow` | One exact app bundle identifier per line for text completion |
| `conversion.allow` | Exact bundle identifiers for asynchronous reading reranking |
| `conversion-context.allow` | Also permit up to 40 committed UTF-16 units before the marked range for local ranking. Requires conversion permission. |
| `generation.allow` | With conversion permission, request one additional unselected model candidate instead of likelihood reranking. |
| `precompute.allow` | With conversion and generation permission, warm local inference after 90 ms of idle hiragana composition. No speculative result is displayed. |
| `reconversion.allow` | Permit explicit Control Shift R on an existing selection of 1–128 UTF-16 units |
| `ghost.allow` | Also permit a transparent preview near the insertion point in apps listed in `completion.allow` |
| `learning.allow` | Store explicitly chosen standard conversion pairs for the current bundle in the kana namespace |

All eight allowlists start empty and are read at startup. Policy files must be regular files, no larger than 64 KiB and not writable by group or others. The state directory must be private. A line beginning with a hash is a comment. For example, `com.apple.TextEdit` opts in TextEdit only. Leave sensitive apps out. Bundle-level permission covers all documents in that app. The secure event input flag adds a safeguard, but cannot distinguish every sensitive field.

The following window limits apply to text completion. With permission, Tsugu reads at most 128 UTF-16 units before and 64 after a collapsed caret. A replacement character or a caret inside a visible grapheme cluster in the returned window suppresses the preview without a wider text request. It checks the bundle, caret, prefix and suffix again before displaying or accepting a suggestion. While either preview is visible, a 120 ms timer checks for host-side edits in that same bounded window. A changed bundle or caret stops the check before another text read. The acceptance path enforces the five-second deadline independently of timer delivery. The native candidate panel displays the proposed text by default. An optional nonactivating panel draws a single-line ghost without modifying the document. Existing text on the same line, multiline suggestions, invalid or off-screen geometry falls back to the native panel. Previews expire after five seconds and are dismissed on typing, focus loss or secure input. The workspace foreground bundle must agree with the IMK client. Tab accepts it and Shift Tab accepts one extended grapheme cluster. A new keystroke invalidates the outstanding job. Missing context or IPC failure leaves the host's Tab behavior intact when no composition is active. Ranking expires after 50 ms and only reorders existing candidates. The separate generation option can append one confident, complete suggestion to a live panel for up to 520 ms after the initial dictionary display. A new key cancels the request. It never selects or commits the appended value. With neither context nor completion permission the document is not read for prediction. Learning requires a separate explicit opt-in. Standard conversion confirmation with Return, Control Return or the candidate panel enqueues a reading and selected dictionary word. The daemon stores these under the bundle identifier and language `kana`. Enable reranking to use the learned order. The learning queue is bounded and skips writes when full. See the [input contract](../../docs/personal-input-spec.md) for bindings.

Reconversion opens a temporary candidate session without editing the host document. Space or arrows cycle candidates. Return or a click accepts only while the selection still has the same bundle, range and text. Escape drops the temporary session. Unsupported clients and multiline selections pass through.

## Per-app input profiles

An optional private `input-profiles.tsv` sets an initial engine and mode. Use UTF-8 with one literal tab between each of the three fields. These examples set TextEdit to SKK hiragana and Terminal to standard ASCII.

```tsv
com.apple.TextEdit	skk	hiragana
com.apple.Terminal	standard	ascii
```

Choose `standard` or `skk` and one of `hiragana`, `katakana` or `ascii`. Bundle IDs are exact and case-sensitive. Blank lines and lines beginning with `#` are ignored. A duplicate ID, wildcard, unknown value, extra field or malformed row disables the whole profile file. The same private directory, file size and permission checks as the allowlists apply. Restart Tsugu after changing the file.

The controller checks the IMK bundle against the foreground app on the first non-secure key of an activation. A matching profile opens a fresh composition session before handling that key, so a mode shortcut takes precedence immediately. Manual changes last through subsequent commits until deactivation. The outgoing composition finishes before the profile resets. An unlisted client keeps its ordinary input behavior. Profiles grant no context, suggestion or learning permissions and never store the previous session's text or last mode.

## Offline asset versions

The asset commands use a private, local store. Obtain model and dictionary permissions independently and supply a trusted SHA-256 digest. These commands do not download assets or establish provenance.

```sh
cargo +ohm xtask asset import dictionary v1 "$DICTIONARY_FILE" "$DICTIONARY_SHA256"
cargo +ohm xtask asset verify dictionary v1
cargo +ohm xtask asset activate dictionary v1
cargo +ohm xtask asset list dictionary
```

The kinds `dictionary`, `model` and `kana` select `dictionary.bin`, `model.gguf` and `kana.gguf` respectively. Versions are unique within a kind. An import writes a copy and a manifest containing only the version, format and digest. Verification runs the local `shasum` utility. Activation checks the staged bytes and opens the compiled dictionary or loads the model before renaming it into place. Ensure adequate memory for a full validation load and free space for the current, staged and retained copies. A matching digest indicates byte equality with the provided checksum. Anyone able to replace both local files and manifests can change the recorded checksum.

The previous live file is retained as `previous-<digest>` when it differs from the next file. To roll back, activate another listed version and restart the daemon and IME. A star marks versions whose digest matches the live file. Explicit model paths passed through launchd override the corresponding live defaults. The snapshot workflow covers the active dictionary. Keep the version store and original model files separately.

## Private snapshots

```sh
cargo +ohm xtask backup before_trial
cargo +ohm xtask restore before_trial
```

Snapshots live in the private `.tsugu-backups` directory in the user home directory. Names accept letters, digits, dashes and underscores. Snapshots contain known dictionary, permission and registration files plus a consistent SQLite image created with VACUUM INTO. No socket, daemon lock, model weights or unknown files are copied. Live defaults are used, so do not point the CLI at a different state directory during recovery.

Stop typing, switch input sources and close other state writers before restoration. Restore checks the snapshot version and history integrity, stops the managed service, takes the daemon lock, saves a recovery snapshot, replaces each managed file and restarts the service. Files missing from a snapshot are removed from the managed set. On copy failure the installer attempts recovery from the saved state. A process crash between file renames can still require manual recovery. Restart the IME to reload settings. Backups are private plaintext and survive a history reset.

## Test protocol

- Run `cargo +ohm test -p tsugu-ime -p xtask` to exercise virtual key replay, UTF-16 edits, SKK, stale requests, secure-context policy, Loom handoff races, registration permissions, snapshot integrity and simulated launch failures.
- Before installing, run `target/bundle/Tsugu.app/Contents/MacOS/tsugu-ime --self-test` in a graphical macOS login. It creates a server and a candidate panel without selecting the source. Avoid running two copies of the same server.
- For real keyboard injection, use a dedicated macOS test login with no other TextEdit documents, the bundled sample dictionary, a US keyboard layout and Tsugu selected. The terminal requires Accessibility and Automation permissions. Run `osascript frontends/macos/tests/textedit.applescript`. Keep TextEdit focused. The test types synthetic standard and SKK sequences and closes only its scratch document on success. Failure leaves that document available for inspection.
- Repeat the [manual trials](../../docs/personal-input-spec.md) in each target app. Do not export text, screenshots, local paths or diagnostic dumps to public CI.

Cross-compilation checks Rust types and Objective-C bindings. Actual TIS registration, host behavior, signature acceptance, launchd recovery and desktop latency require macOS validation.

### Interactive desktop matrix

Run `python3 frontends/macos/tests/gui.py --preflight` to check synthetic fixture creation and focus guards with mocked process calls. On macOS this also compiles the AppleScript without running it. Only the explicit interactive commands below send keys.

The extra GUI harness requires an interactive macOS login, a US keyboard layout, the sample dictionary, Python 3 and an already selected Tsugu source. Grant Accessibility and Automation only in a dedicated test account. Use one target at a time and do not interact with the computer until the prompt to close the scratch window. These programs send real keystrokes. Focus checks reduce risk, but cannot eliminate a race between checking the target and sending an event.

```sh
python3 frontends/macos/tests/gui.py safari --dedicated-login
python3 frontends/macos/tests/gui.py code --dedicated-login
python3 frontends/macos/tests/gui.py cursor --dedicated-login
```

Safari opens a fresh local file. Its title reports the result of typing into an empty textarea. The editor trials use a temporary profile, disabled extensions and a new empty file. They verify the auto-saved result. Before each event the harness requires the expected bundle and unique window marker. The editor must also expose an accessible text area. Onboarding dialogs, custom bundle identifiers, unsupported accessibility roles and unexpected focus changes should be recorded as blocked trials. Never weaken the target checks to get a passing result.

| Host | Trial | Expected result |
|---|---|---|
| TextEdit | Standard and SKK automation | One conversion per sequence, no stray newline |
| Safari and Chrome | Local textarea, move caret, switch tabs | Preview disappears or is rejected on Tab after edits |
| VS Code and Cursor | Isolated file, then manual extension trial | Normal conversion works, Tab acceptance inserts one edit |
| Terminal and Ghostty | In an offline text editor, never at a shell prompt | Control and Option shortcuts pass through |
| Mail | Offline unsent draft with no address | Mid-string editing leaves neighboring text unchanged |
| Slack and ChatGPT | Manual offline scratch composer with dummy content and no submission | Neither focus changes nor expired suggestions insert text |
| Secure fields | Disposable local test field, never use real secrets | No preview, context request or learned selection |

Record the OS, host version, keyboard layout, bundle ID, test name, result and event timing privately. Close all disposable drafts without sending. Confirm recovery by restarting the daemon during rapid edits and repeating the same input. A skipped desktop case cannot qualify as a pass.

## Portable timing baseline

Run `cargo +ohm run --locked --release -p tsugu-ime --example event_profile`. The following single run used a shared Linux x86-64 environment, Ohm 1.100.0-18, a compact sample dictionary, 1,000 warmup events and 20,000 timed operations per row. Times include measurement overhead and result disposal. No model was loaded.

| Operation | p50 ns | p95 ns | p99 ns |
|---|---:|---:|---:|
| Standard, seven letters then Space and Return | 621 | 4,136 | 4,577 |
| SKK, KaKu then Space and Return | 461 | 811 | 891 |
| Mixed, Rust letters, kana and emoji | 761 | 7,210 | 8,442 |
| Refuse work when the completion queue is full | 201 | 261 | 310 |

The first three rows replay key mapping and session handling. The last row holds a worker on a channel and fills its single queue slot. None measure Objective-C dispatch, document reads, network activity, rendering or power. Rerun on the target Mac with real dictionaries and separately measure the application-level path.

During development a Loom schedule failed the terminal cancellation assertion with a release store. An acquire-release swap now closes the handoff, so a racing publication cannot reopen a cancelled ticket in the model. The other Loom case verifies that two callbacks cannot consume one published response twice.

See [desktop qualification](TRIALS.md) for repeated cold and warm profiling, private JSON counters, macOS RSS and CPU sampling, energy comparisons and the host-by-host acceptance record.


## Native integration review

The [Apple server initialization contract](https://developer.apple.com/documentation/inputmethodkit/imkserver/init(name:bundleidentifier:)) ties the connection name, controller class, background process, repertoire and icon to the application property list. Tsugu exposes one Japanese input source and manages modes within each controller. The script repertoire covers hiragana, katakana, Han and Latin. Compare the [macSKK metadata](https://github.com/mtgto/macSKK/blob/main/macSKK/Info.plist) for a different choice with multiple visible modes. The GUI preflight checks property-list types and server names without registering anything.

The [IMKTextInput protocol reference](https://leopard-adc.pepas.com/documentation/Cocoa/Reference/IMKTextInput_Protocol/IMKTextInput_Protocol.pdf) defines document length as a signed integer, ranges by value, and the current insertion point using NSNotFound in both replacement fields. The native delivery test sends real Objective-C messages to a synthetic Foundation receiver. It checks cancellation, UTF-16 positioning around a supplementary character and explicit replacement of a prior selection. These checks do not establish that every host conforms to the protocol. No test on Linux exercises a live macOS client.

On macOS, `cargo test -p tsugu-ime --bin tsugu-ime` checks the registered IMK subclass and feeds windowless AppKit key events through the production decoder, session and client delivery functions. Tests cover shortcut passthrough, cancellation, single delivery on repeated Return, malformed client ranges and recovery after a truncated socket reply. No event is posted, no input source is installed and no application takes focus. Live server activation and host-specific rendering still require the desktop trials.
