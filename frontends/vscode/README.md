# Tsugu Tab

Build with `npm ci && npm test` in this directory. Launch an Extension Development
Host pointing at this directory or package with `vsce package --no-dependencies`
and install the VSIX in VS Code or Cursor. Start tsugud and turn on
`tsugu.enabled` in user settings. Use the editor's inline suggestion commands
to accept, accept the next word, or dismiss. Disable competing providers if needed.

Only focused, trusted local file editors with one empty selection are eligible.
Changes to window focus, the active editor or its selection, workspace folders
or Tsugu settings cancel pending work. Editing or closing the active document
or a file that supplied a definition also cancels the request. Unrelated
background edits, saves without text changes and activity changes in a
focused window leave it running. A delayed selection notification is ignored
only when it and the live editor still match the original single empty caret
and document revision. The transport checks its deadline before sending context
and returning a suggestion, even when timer callbacks run late.
The editor can keep a returned item visible after a document edit. When
an edit strictly to the right changes the next 1024 UTF-16 units, Tsugu
asks the host to hide the inline suggestion. This requires the same
focused pane, an unchanged empty caret and a live Tsugu item from the
previous revision. A matching partial insertion advances this check to
the remaining suggestion, including when a formatter changes the suffix in
the same edit. A confirmed acceptance retires the matching item
even if the host still retains it. Only a local digest of the right context is
retained for the comparison. The stable editor API cannot identify or
dismiss a specific provider's displayed item. If another provider won
the same request its suggestion may also disappear. Dismissal is best
effort and never rewrites text or undoes an edit.

Tsugu normally suppresses an insertion that just repeats the start of
the text to the right. In code, a short ASCII identifier fragment or
closing delimiter can still be necessary. For example, inserting `s` at
`addre|s` completes `address`. The extension allows these cases when all
matching earlier lines agree on the insertion or a unique supplied symbol
confirms the name. The insertion leaves the right-hand text intact.

Filename exclusions include common credentials and the `.ssh`, `.aws`, `.gnupg`
and `.kube` directories. Source files may still contain sensitive data. The extension sends up to
4096 UTF-16 units before and 1024 after the caret to the local socket. When the
prefix is clipped, the extension drops up to 256 leading units through the
first newline so successive keystrokes can reuse the same prefix. If there
is no newline in that window, it tries a nearby space, tab or Japanese
punctuation mark from a fixed 128-unit document boundary. To avoid splitting graphemes at
a clipped edge, the extension can inspect up to 32 additional UTF-16 units
on the left and two on the right locally. It excludes incomplete clusters
it detects from the request. Exceptionally long sequences can exceed this
lookaround. A caret inside a detected cluster suppresses the request, and
only partial insertions ending on a cluster boundary bypass the burst delay.
Clipping uses the document's UTF-16 offsets. The extension sends CRLF
line endings as LF and restores the document line endings in suggestions
so accepting a line can reuse the previous model response.
Each open document gets a random scope. Only requests for that same document can reuse
a completion. Reopening a file starts a new scope. Paths are omitted and
history is never written automatically. Optional `tsugu.symbols` invokes
installed document symbol providers. Review provider behavior before enabling
either lookup. A provider can have its own network policy.

Enable `tsugu.definitions` to query the editor's definition and type providers.
The adapter extracts identifier names only from already open documents in the
same workspace folder. Late lookups are discarded before reading related text.
Both options accept only ASCII identifiers of up to 64 characters and are off
by default. Definition names have priority. Document symbols include members
of enclosing declarations at the caret, starting with the innermost scope.
For large source-ordered lists, the extension searches near the caret while
limiting the entire traversal to 128 symbol visits.
The combined prompt includes up to 32 whole identifiers in 512 ASCII bytes.
The extension sorts the selected names before sending them so a change in
provider ordering alone does not invalidate an otherwise reusable answer.
Explicit requests and the first request after a pause skip
debouncing. If the editor asks again automatically at the same caret while
an identical automatic request is in flight, the newest caller takes over
that request and the earlier caller gets no suggestion. This keeps the
original socket deadline and applies only when symbol and definition
lookups are off. The extension never caches a completed response.
Automatic requests less than 150 ms apart in one document normally
wait up to 55 ms and can be cancelled before reading the document. The first
request for a new revision counts time the host already spent waiting after
the latest text edit. Repeated automatic triggers at the same caret in
the same pane and revision keep the original wait deadline while queued.
If an edit at the caret inserts only the beginning of
the last suggestion in the same focused pane, the next request
can skip the wait. The shortcut expires on caret movement, selection,
a pane switch, or an undo or redo operation. The extension holds weak references to the pane
and suggestion. The daemon
still evaluates the new context. Enabled language providers
run concurrently with a shared 25 ms budget including provider startup. On slower machines set `TSUGU_COMPLETION_MS` for tsugud (10–10000 ms, default 800) and
set `tsugu.timeoutMs` slightly higher for the editor. Use short deadlines for
interactive typing.

Enable `tsugu.fastPreview` with a matching daemon to allow automatic
requests to return a shorter suggestion. The `preview` RPC uses the same
scope, history lookup and suffix checks as `complete`. After a history miss,
a preview can reuse a previous line in the buffer before loading the model
if the trimmed prefix has at least four characters and all matching lines
agree on the same insertion. It can also finish an identifier after four
ASCII characters when exactly one name matches in the bounded context.
Rust parses declarations and named imports from the current buffer prefix.
For an empty Rust function body or a single identifier or binary expression, the prompt
omits one-letter hints that duplicate plain parameters in that function.
The request and replay key still include the complete set of supplied names.
For a bare expression inside a complete Rust function, it can also match
simple parameters and earlier `let` bindings in the same function. Destructured
patterns and parameter types are skipped. The local lookup stops at closures,
match arms and chained `let` conditions. If a destructuring pattern might
bind the same prefix, it also skips the local lookup. It uses the suffix to
verify the block boundary and adds no local names to the model's symbol header.
It uses aliases as written and leaves wildcard imports unresolved. For an
explicit path such as `tasks::State::Runn`, a matching enum in the prefix
limits local suggestions to its variants. This check skips incomplete or
over-budget variant lists and does not resolve aliases, external modules
or associated functions on the enum. Optional symbol providers can supply
additional names for supported languages. For example,
given `render_state` and `render_scene`, typing `rend` before `_state` offers
only `er`. Without the suffix the match is ambiguous and the preview
continues to the model. Explicit requests still prefer model output.
While the model is absent or loading, full requests can also complete a
unique name after both history and the previous-line fallback miss.
After 150 ms in the model path it can stop once a nonblank UTF-8 fragment
is available. If the first fragment is a spaced arithmetic operator,
preview can wait for more output after a simple Rust operand or a line
returning a bare name in Python, JavaScript or TypeScript. This check
uses the visible context and can skip ambiguous lines. The ordinary timeout
still applies. A partial suggestion never replaces a finished answer in the
replay cache.
Explicit requests use `complete`, including for multiline suggestions. This
skips the 150 ms preview cutoff. At the ordinary daemon deadline, either
operation can return the complete UTF-8 fragments generated so far. A
nonempty reply can therefore be part of an expression. Leave fast preview
off with an older daemon.

When the daemon falls back to a previously typed line, code requires an
exact match for the rest of the current line after the caret. The extension
sends Plain Text documents (`plaintext`) as prose (`language: "text"`).
In prose the right context may extend into the next sentence.
The daemon removes the overlap so the existing sentence stays in place.

Use **Tsugu: Show Session Statistics** to compare full acceptances against
returned items and inspect mean, p50, p95 and p99 provider times for
returned suggestions. These include the debounce, optional provider queries
and daemon round trip. For a transferred request timing starts at the first
call and counts the one returned suggestion. Times are rounded up to
milliseconds and the last
bin includes all observations at or above 12 seconds. The editor can suppress a
returned suggestion. Counts do not measure impressions or partial acceptance.
Only aggregate numbers and up to 128 outstanding IDs are held in memory.
**Tsugu: Clear Session Statistics** clears them.

## Measuring automatic completion

After building this extension and the release daemon, set `TSUGU_MODEL`
to the pinned Qwen2.5-Coder 0.5B GGUF used in CI. Run the following from
this directory.

```sh
TSUGU_FIM_TEST=1 TSUGU_FIM_BENCH=1 node --test tests/fim.js
```

The FIM test requests Rust, TypeScript and Python expressions in distinct
document scopes. It also checks that a partial word can leave a single
closing parenthesis to insert before an existing one in TypeScript and
JavaScript. For TypeScript, JavaScript and Python it reports reference equality
and static validity separately and requires both. The development TypeScript
compiler checks syntax and types for self-contained functions
without external declarations. Python 3 compiles a function without
running it or checking runtime behavior. The test never executes the
generated code. These small fixtures do not measure general accuracy.

The benchmark simulates editor calls and socket events around the real
stdio daemon. It schedules automatic triggers 65 ms after an edit and
includes an immediate trigger (`burst`) to measure the full 55 ms debounce.
It requests the remainder immediately after taking one word. The separate
`parameter` sample measures automatic previews of Rust function parameters
in fresh documents, including the full burst delay.
It reports milliseconds from edit to trigger (`host`), trigger to frame
write (`dispatch`, including any remaining debounce), and edit to returned
item (`total`). The model is already loaded. Fresh documents, repeated
prefixes and partial acceptances are separate samples. These measurements
exclude drawing the suggestion and do not establish an editor's actual
scheduling delay.

## Packaging check

From the repository root, build and inspect a local extension without publishing
it. The check compares the JavaScript, README and package settings with the
local build, verifies the VSIX identity, engine, manifest path and project
license, and rejects extra files and common path or credential patterns.
`--self-test` also checks that altered copies are rejected. This check does
not certify arbitrary contents as safe.

```sh
mkdir -p target
(
  cd frontends/vscode
  npm ci --ignore-scripts
  npm test
  npm exec --yes --package=@vscode/vsce@4.1.1 -- vsce package --no-dependencies --out ../../target/tsugu-tab.vsix
)
python3 tests/verify_vsix.py --self-test
```
