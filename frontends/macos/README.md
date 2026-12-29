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

Set `TSUGU_MODEL` and `TSUGU_KANA_MODEL` to local model files during install or upgrade to pass them to launchd. No weights are bundled. Paths are resolved on the installation host and stored in the local launch agent.

## Dictionaries and privacy

The default state directory is `.tsugu` in the user home directory. Use directory mode 0700 and file mode 0600. Only synthetic fixtures belong in this repository.

| Private file | Purpose |
|---|---|
| `dictionary.bin` | Compiled base dictionary, with a small fallback on load failure |
| `dictionary.skk` | Optional UTF-8 SKK entries |
| `dictionary.tsv` | Optional Mozc-style text records |
| `registered.tsv` | Explicit SKK registrations. Other clients reload them at IME restart |
| `completion.allow` | One exact app bundle identifier per line for text completion |
| `conversion.allow` | Exact bundle identifiers for asynchronous reading reranking |
| `ghost.allow` | Also permit a transparent preview near the insertion point in apps listed in `completion.allow` |
| `learning.allow` | Store explicitly chosen standard conversion pairs for the current bundle in the kana namespace |

All four allowlists start empty and are read at startup. A line beginning with a hash is a comment. For example, `com.apple.TextEdit` opts in TextEdit only. Leave sensitive apps out. Bundle-level permission covers all documents in that app. The secure event input flag adds a safeguard, but cannot distinguish every sensitive field.

Without completion permission no document prefix is requested. With permission, Tsugu reads at most 128 UTF-16 units before a collapsed caret. It checks the bundle, caret and prefix again before displaying or accepting a suggestion. The native candidate panel displays the proposed text by default. An optional nonactivating panel draws a single-line ghost without modifying the document. Multiline, invalid or off-screen geometry falls back to the native panel. Previews expire after five seconds and are dismissed on typing, focus loss or secure input. The workspace foreground bundle must agree with the IMK client. Tab accepts it and Shift Tab accepts one Unicode scalar. A new keystroke invalidates the outstanding job. Missing context or IPC failure leaves the host's Tab behavior intact when no composition is active. Reranking sends the conversion reading, never inserts an unseen candidate and expires after 50 ms. Learning requires a separate explicit opt-in. Standard conversion confirmation with Return, Control Return or the candidate panel enqueues a reading and selected dictionary word. The daemon stores these under the bundle identifier and language `kana`. Enable reranking to use the learned order. The learning queue is bounded and skips writes when full. See the [input contract](../../docs/personal-input-spec.md) for bindings.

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
