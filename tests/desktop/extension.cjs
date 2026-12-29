// Only the disposable hosted Extension Development Host may run this fixture.
const v = require('vscode')
const fs = require('node:fs')
const path = require('node:path')
const pause = ms => new Promise(resolve => setTimeout(resolve, ms))

async function waitFor(ready, ms) {
  const until = performance.now() + ms
  do {
    if (ready()) return true
    await pause(80)
  } while (performance.now() < until)
  return false
}

exports.run = async () => {
  if (process.platform !== 'darwin' || process.env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
      process.env.GITHUB_ACTIONS !== 'true' || process.env.CI !== 'true') throw Error('isolated CI required')
  const base = process.env.TSUGU_HOME
  const marker = path.join(base, 'stages')
  const milestone = label => fs.appendFileSync(marker, label + '\n')
  const check = (ok, reason) => {
    if (!ok) {
      milestone('failed-' + reason)
      throw Error('fixture assertion failed')
    }
  }
  milestone('started')
  // This host must have its own profile. Never change global user settings
  // to compensate for a missing or overridden machine-scoped preference.
  check(v.workspace.isTrusted, 'trust')
  const enabled = () => v.workspace.getConfiguration('tsugu').get('enabled') === true
  const extension = v.extensions.getExtension('mkusaka.tsugu-tab')
  check(extension, 'extension')
  await extension.activate()
  check(extension.isActive, 'activation')
  milestone('activated')
  check(await waitFor(enabled, 5000), 'setting')
  check(v.workspace.getConfiguration('tsugu').inspect('enabled')?.globalValue === true, 'profile')
  check(v.workspace.getConfiguration('editor').get('inlineSuggest.enabled') === true, 'inline')
  milestone('configured')

  const fim = fs.existsSync(path.join(base, 'fim'))
  const prefix = fim ? 'fn add(a: i32, b: i32) -> i32 {\n    ' : 'let counter = 42;\nlet coun'
  const suffix = fim ? '\n}\n' : ''
  const initial = prefix + suffix
  const expected = prefix + (fim ? 'a + b' : 'ter = 42;') + suffix
  const scenario = async (filename, positive, label) => {
    const file = path.join(base, filename)
    fs.writeFileSync(file, initial, {flag: 'wx', mode: 0o600})
    const doc = await v.workspace.openTextDocument(v.Uri.file(file))
    const editor = await v.window.showTextDocument(doc, {preview: false, preserveFocus: false})
    const end = doc.positionAt(prefix.length)
    editor.selection = new v.Selection(end, end)
    await v.commands.executeCommand('workbench.action.focusActiveEditorGroup')
    const active = () => v.workspace.isTrusted && enabled() && v.window.state.focused &&
      v.window.activeTextEditor === editor && editor.document === doc && !doc.isClosed
    const ready = () => active() && editor.selections.length === 1 &&
      editor.selection.isEmpty && editor.selection.active.isEqual(end)
    const requestFocus = path.join(base, 'needs-focus')
    if (!v.window.state.focused) fs.writeFileSync(requestFocus, '')
    try {
      check(await waitFor(ready, 10000), v.window.state.focused ? 'selection' : 'focus')
    } finally {
      fs.rmSync(requestFocus, {force: true})
    }
    check(doc.getText() === initial, 'initial')
    const commands = await v.commands.getCommands()
    check(['trigger','commit'].every(action => commands.includes('editor.action.inlineSuggest.' + action)), 'commands')
    milestone(label + '-ready')
    const original = doc.version
    // Startup events can cancel a provider request. Retry only while the
    // original document, selection and text are completely untouched.
    for (let attempt = 0; attempt < (positive ? 3 : 2); attempt++) {
      check(ready() && doc.version === original && doc.getText() === initial, 'changed')
      await v.commands.executeCommand('editor.action.inlineSuggest.trigger')
      await pause(fim ? 5300 : 1300)
      check(ready() && doc.version === original, 'changed')
      await v.commands.executeCommand('editor.action.inlineSuggest.commit')
      if (await waitFor(() => doc.version !== original, 600)) break
    }
    check(active(), 'focus')
    check(doc.getText() === (positive ? expected : initial), positive ? 'content' : 'exclusion')
    if (positive) {
      check(doc.version !== original && await doc.save(), 'save')
    } else {
      check(doc.version === original && !doc.isDirty, 'exclusion')
    }
    check(fs.readFileSync(file, 'utf8') === (positive ? expected : initial), 'disk')
    check(active(), 'focus')
    await v.commands.executeCommand('workbench.action.closeActiveEditor')
    milestone(label)
  }
  await scenario('example.rs', true, 'committed')
  await scenario('.env', false, 'excluded')
  await scenario('second.rs', true, 'reactivated')
}
