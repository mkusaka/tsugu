# Tsugu Tab

Build with `npm ci && npm test` in this directory. Launch an Extension Development
Host pointing at this directory or package with `vsce package --no-dependencies`
and install the VSIX in VS Code or Cursor. Start tsugud and turn on
`tsugu.enabled` in user settings. Use the editor's inline suggestion commands
to accept, accept the next word, or dismiss. Disable competing providers if needed.

Only trusted local file editors with one empty selection are eligible. Known secret
filenames are excluded, but this is not a secret scanner. The extension sends up to
4096 UTF-16 units before and 1024 after the caret to the local socket. Each open
document gets a random scope. Only requests for that same document can reuse
a completion. Reopening a file starts a new scope. Paths are omitted and
history is never written automatically. Optional `tsugu.symbols` invokes
installed document symbol providers; review those providers before enabling it.

Enable `tsugu.definitions` to query the editor's definition and type providers.
The adapter extracts identifier names only from already open documents in the
same workspace folder. Both provider options are off by default. On slower
machines set `TSUGU_COMPLETION_MS` for tsugud (10–10000 ms, default 800) and
set `tsugu.timeoutMs` slightly higher for the editor. Use short deadlines for
interactive typing.

Use **Tsugu: Show Session Statistics** to compare full acceptances against
returned items and inspect mean request time. The editor can suppress a
returned suggestion. Counts do not measure impressions or partial acceptance.
Only aggregate numbers and up to 128 outstanding IDs are held in memory.
**Tsugu: Clear Session Statistics** clears them.
