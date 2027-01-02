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
  // Cursor can open a short-lived terminal well after activation. Require
  // a continuous quiet interval before creating the scratch document.
  // A terminal event between polls must restart that interval too.
  const cursor = process.env.TSUGU_IME_CURSOR === '1'
  let quietSince = Date.now()
  let phase = 'startup'
  let sawStartupTerminal = false
  let changed = false
  let escaped = false
  let terminal = ''
  const armed = path.join(base, marker + '.armed')
  const disarm = () => {
    escaped = true
    fs.rmSync(armed, {force: true})
  }
  // Account for closures between polls. A document can activate further
  // startup work before any key has been authorized.
  const settling = () => phase === 'startup' || phase === 'settling'
  const observers = [v.window.onDidCloseTerminal(() => {
    if (settling()) quietSince = Date.now()
  }), v.window.onDidOpenTerminal(() => {
    if (settling()) {
      sawStartupTerminal = true
      quietSince = Date.now()
      return
    }
    terminal ||= phase === 'open' ? 'terminal-open' : phase === 'save' ? 'terminal-save'
      : changed ? 'terminal-after-edit' : 'terminal-before-edit'
    disarm()
  })]
  try {
    const quiet = ms => {
      if (v.window.terminals.length) {
        sawStartupTerminal = true
        quietSince = Date.now()
        return false
      }
      return Date.now() - quietSince >= ms
    }
    check(await until(() => quiet(cursor ? 12000 : 0), cursor ? 30000 : 10000), 'startup-terminal')
    phase = 'open'
    check(isolated() && !v.window.terminals.length, 'isolation')
    const file = path.join(base, marker + '.txt')
    fs.writeFileSync(file, '', {flag: 'wx', mode: 0o600})
    const doc = await v.workspace.openTextDocument(v.Uri.file(file))
    const editor = await v.window.showTextDocument(doc, {preview: false, preserveFocus: false})
    await v.commands.executeCommand('workbench.action.focusActiveEditorGroup')
    const target = () => !escaped && isolated() && v.window.terminals.length === 0 &&
      v.window.visibleTextEditors.length === 1 && v.window.visibleTextEditors[0] === editor &&
      editor.document === doc && !doc.isClosed && editor.selections.length === 1
    const active = () => target() && v.window.state.focused && v.window.activeTextEditor === editor
    // Showing a text file can start more work. Before arming Cursor,
    // require the empty buffer to stay pristine and the terminal list to
    // stay quiet. After arming even a transient terminal is a hard failure.
    const initialVersion = doc.version
    if (cursor && !escaped) {
      phase = 'settling'
      quietSince = Date.now()
    }
    const focus = path.join(base, 'needs-focus')
    let requested = false
    try {
      const ready = await until(() => {
        // The window can lose focus after showTextDocument returns but
        // before the host reports its active editor. Only request focus
        // while the sole visible editor is the isolated scratch document.
        const current = v.window.activeTextEditor
        check(!current || current === editor, 'isolation')
        check(doc.version === initialVersion && !doc.isDirty && !doc.getText(), 'initial')
        const settled = !cursor || quiet(3000)
        const need = settled && target() && !v.window.state.focused
        if (need !== requested) {
          if (need) fs.writeFileSync(focus, '')
          else fs.rmSync(focus, {force: true})
          requested = need
        }
        return escaped || (settled && active())
      }, 20000)
      check(!escaped && isolated(), terminal || 'isolation')
      check(!cursor || quiet(3000), 'startup-terminal')
      check(ready && active(), 'focus')
      phase = 'open'
      if (sawStartupTerminal) fs.writeFileSync(path.join(base, 'startup-terminal-seen'), '', {flag: 'wx', mode: 0o600})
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
      v.window.onDidChangeActiveTextEditor(current => { if (current !== editor) disarm() }),
    )
    check(!escaped && active() && isolated(), terminal || 'isolation')
    phase = 'armed'
    fs.writeFileSync(armed, '', {flag: 'wx', mode: 0o600})
    report('ready')
    check(await until(() => escaped || fs.existsSync(path.join(base, 'keys-finished')), 120000), 'timeout')
    fs.rmSync(armed, {force: true})
    check(!escaped, terminal || 'switched')
    check(await until(() => escaped || (changed && doc.getText() === expected), 5000),
      doc.getText() === 'nihongo' || doc.getText() === 'nihongo \n' ? 'literal' : 'mismatch')
    check(isolated(), 'isolation')
    // The document change and selection can arrive in separate notifications.
    // Never recover from a switch to another editor or a terminal.
    const settled = await until(() => escaped || (doc.isDirty && atEnd()), 1500)
    check(!terminal, terminal)
    check(!v.window.terminals.length, 'terminal-after-edit')
    check(!escaped && v.window.activeTextEditor === editor, 'switched')
    check(doc.isDirty, 'clean')
    check(editor.selections.length === 1, 'selection-count')
    check(editor.selection.isEmpty, 'selection-range')
    check(settled && atEnd(), reachedEnd ? 'selection-drift' : selectionEvent ? 'selection-offset' : 'selection')
    check(isolated() && doc.getText() === expected, 'isolation')
    report('converted')
    phase = 'save'
    const saved = await doc.save()
    check(!terminal, terminal)
    check(saved, 'save')
    check(!escaped && !doc.isDirty && doc.getText() === expected &&
      fs.readFileSync(file, 'utf8') === expected, 'disk')
    report('saved')
  } finally {
    fs.rmSync(armed, {force: true})
    for (const observer of observers) observer.dispose()
  }
}
