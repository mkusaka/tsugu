# Tsugu Tab

Build with `npm ci && npm test` in this directory. Launch an Extension Development
Host pointing at this directory or package with `vsce package --no-dependencies`
and install the VSIX in VS Code or Cursor. Start tsugud and turn on
`tsugu.enabled` in user settings. Use the editor's inline suggestion commands
to accept, accept the next word, or dismiss. Disable competing providers if needed.

Only trusted local file editors with one empty selection are eligible. Known secret
filenames are excluded, but this is not a secret scanner. The extension sends up to
4096 UTF-16 units before and 1024 after the caret to the local socket. Workspace
identities are hashed. No automatic history writes. Optional `tsugu.symbols` invokes
installed document symbol providers; review those providers before enabling it.
