// A test host only. Do not insert text, simulate composition, invoke the
// inline provider or issue typing commands. Only native XCTest supplies keys.
const v = require('vscode')
const fs = require('node:fs')
const path = require('node:path')

async function until(predicate, deadline) {
  const end = Date.now() + deadline
  do {
    if (predicate()) return true
    await new Promise(resolve => setTimeout(resolve, 80))
  } while (Date.now() < end)
  return false
}

exports.run = async () => {
  const {TSUGU_IME_FIXTURE: base, TSUGU_IME_MARKER: marker, TSUGU_IME_TRIAL: mode} = process.env
  if (process.platform !== 'darwin' || process.env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
      process.env.GITHUB_ACTIONS !== 'true' || process.env.CI !== 'true' ||
      !path.isAbsolute(base) || !/^TsuguTrial[0-9a-f]{12}$/.test(marker) ||
      !['digit', 'conversion'].includes(mode)) throw Error('isolated hosted trial required')
  const report = value => fs.appendFileSync(path.join(base, 'progress'), value + '\n')
  const check = (ok, reason) => {
    if (!ok) {
      report('failed-' + reason)
      throw Error('fixture assertion failed')
    }
  }
  check(v.workspace.isTrusted && !v.workspace.workspaceFolders?.length, 'workspace')
  const isolated = () => !v.extensions.getExtension('mkusaka.tsugu-tab')
  check(isolated(), 'isolation')
  // Some hosts run a transient shell during startup. Never send a key
  // or open the test file while a terminal is present.
  check(await until(() => v.window.terminals.length === 0, 10000), 'startup-terminal')
  check(isolated(), 'isolation')
  let changed = false
  let escaped = false
  let openedTerminal = false
  const observers = [v.window.onDidOpenTerminal(() => { openedTerminal = escaped = true })]
  try {
    const file = path.join(base, marker + '.txt')
    fs.writeFileSync(file, '', {flag: 'wx', mode: 0o600})
    const doc = await v.workspace.openTextDocument(v.Uri.file(file))
    const editor = await v.window.showTextDocument(doc, {preview: false, preserveFocus: false})
    await v.commands.executeCommand('workbench.action.focusActiveEditorGroup')
    const target = () => !escaped && isolated() && v.window.terminals.length === 0 &&
      v.window.visibleTextEditors.length === 1 && v.window.visibleTextEditors[0] === editor &&
      editor.document === doc && !doc.isClosed && editor.selections.length === 1
    const active = () => target() && v.window.state.focused && v.window.activeTextEditor === editor
    const focus = path.join(base, 'needs-focus')
    let requested = false
    try {
      const ready = await until(() => {
        // The window can lose focus after showTextDocument returns but
        // before the host reports its active editor. Only request focus
        // while the sole visible editor is the isolated scratch document.
        const current = v.window.activeTextEditor
        const need = target() && !v.window.state.focused && (!current || current === editor)
        if (need !== requested) {
          if (need) fs.writeFileSync(focus, '')
          else fs.rmSync(focus, {force: true})
          requested = need
        }
        return escaped || active()
      }, 20000)
      check(!escaped && isolated(), 'isolation')
      check(ready && active(), 'focus')
    } finally {
      fs.rmSync(focus, {force: true})
    }
    check(!doc.isDirty && doc.getText() === '' && editor.selection.isEmpty, 'initial')
    const expected = mode === 'digit' ? '7' : '日本語'
    const atEnd = () => editor.selections.length === 1 && editor.selection.isEmpty &&
      doc.offsetAt(editor.selection.active) === expected.length
    let selectionEvent = false
    let reachedEnd = false
    observers.push(
      v.window.onDidChangeTextEditorSelection(event => {
        if (event.textEditor !== editor) return
        selectionEvent = true
        if (doc.getText() === expected && atEnd()) reachedEnd = true
      }),
      v.workspace.onDidChangeTextDocument(event => {
        if (event.document !== doc || !event.contentChanges.length) return
        changed = true
        if (doc.getText() === expected && atEnd()) reachedEnd = true
      }),
      v.window.onDidChangeActiveTextEditor(current => { if (current !== editor) escaped = true }),
    )
    check(!escaped && active() && isolated(), 'isolation')
    report('ready')
    check(await until(() => fs.existsSync(path.join(base, 'keys-finished')), 120000), 'timeout')
    check(await until(() => changed && doc.getText() === expected, 5000),
      doc.getText() === 'nihongo' || doc.getText() === 'nihongo \n' ? 'literal' : 'mismatch')
    check(isolated(), 'isolation')
    // The document change and selection can arrive in separate notifications.
    // Never recover from a switch to another editor or a terminal.
    const settled = await until(() => escaped || (doc.isDirty && atEnd()), 1500)
    check(!openedTerminal, 'terminal')
    check(!escaped && v.window.activeTextEditor === editor, 'switched')
    check(doc.isDirty, 'clean')
    check(editor.selections.length === 1, 'selection-count')
    check(editor.selection.isEmpty, 'selection-range')
    check(settled && atEnd(), reachedEnd ? 'selection-drift' : selectionEvent ? 'selection-offset' : 'selection')
    check(isolated() && doc.getText() === expected, 'isolation')
    report('converted')
    check(await doc.save(), 'save')
    check(!escaped && !doc.isDirty && doc.getText() === expected &&
      fs.readFileSync(file, 'utf8') === expected, 'disk')
    report('saved')
  } finally {
    for (const observer of observers) observer.dispose()
  }
}
