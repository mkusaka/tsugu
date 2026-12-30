# Tsugu

*Your words, continued.*

An experimental personal input and completion engine for macOS, written in Rust.
The CLI also runs on Linux. No model, personal dictionary or history ships with
the source. The built-in lexicon is a small synthetic test fixture.

## Run locally

Install [Ohm](https://github.com/astral-sh/ohm), cargo-nextest, and mold on Linux.
The Darwin build uses the platform linker. CI uses upstream Cargo. Update workflow
pins with `pinact run -u`.

```sh
cargo +ohm build --workspace --release --locked
printf 'nihongo \n' | target/release/tsugu ime
printf 'Nihongo \n' | target/release/tsugu skk
cargo +ohm nextest run --workspace
python3 tests/e2e.py
```

Both examples should print 日本語. On a Mac, run `cargo +ohm xtask bundle` to
build the application before using `cargo +ohm xtask install`. Select Tsugu
in Keyboard settings. Keep another input source available during testing.
Upgrade, rollback and uninstall are separate xtask commands.

## Local data

Run `target/release/tsugud` to create the owner-only state directory.
By default this is `~/.tsugu`. Override with `TSUGU_HOME`. Stop the service
before replacing data. Compile a UTF-8 SKK or Mozc text dictionary with
`target/release/tsugu compile skk OUTPUT` or `target/release/tsugu compile mozc OUTPUT [CONNECTION_FILE]` on standard input.
Place the resulting file in the state directory as `dictionary.bin` and restart.
Use only data you have rights to use.

Set `TSUGU_KANA_MODEL` to a local zenz GGUF and `TSUGU_MODEL` to a compatible
completion GGUF, Qwen2 Safetensors file or [local shard index](crates/tsugu-inference/README.md#dense-files-and-sparse-experts) before launching the daemon. Both are optional. To try explicit
phrase memory with a running daemon, use a synthetic scope:

```sh
echo '{"op":"learn","scope":"demo","language":"text","prefix":"Thanks","value":" for the update."}' | target/release/tsugu rpc
echo '{"op":"complete","scope":"demo","language":"text","prefix":"Thanks"}' | target/release/tsugu rpc
echo '{"op":"reset","scope":"demo","language":"text"}' | target/release/tsugu rpc
```

JSON lines use UTF-8, one request per socket connection, at most 65536 bytes
including newline. Use `export` for scoped history, `correct` for a correction,
or `convert` with a kana `value` for ranked candidates. Treat history and
exports as private. Scope labels prevent accidental mixing, but processes running
as the same OS user can access the data. The SQLite file is unencrypted.

By default the daemon can also open `kana.gguf` and `model.gguf` in its private
directory. Set `TSUGU_LAZY_MODELS=1` for first-use loading, or configure
`TSUGU_IDLE_SECONDS` to evict inactive weights. `status`, `warm` and `unload`
are local RPC operations. All requests need nonempty `scope` and `language` fields. For explicit co-occurrence preferences pass the same
short `context` in `learn` and `correct` requests. `export_context` returns those
associations. Use `kana` for conversion preferences, `text` for prose, and a
language ID for code. Reset clears all learned associations in the selected
scope and language. Limit exports to the frame size or use a private snapshot.

## Development

- [Native installation, privacy and recovery](frontends/macos/README.md)
- [Mac trials](frontends/macos/TRIALS.md)
- [Reference comparisons](docs/references.md)
- [Inference and model fixtures](crates/tsugu-inference/README.md)
- [Verification](verification/README.md)
- [Performance ledger](docs/performance.md)

- [Design and milestones](docs/design.md)
- [Personal input contract](docs/personal-input-spec.md)
- [VS Code and Cursor](frontends/vscode/README.md)
- [Progress and measurements](docs/progress.md)
