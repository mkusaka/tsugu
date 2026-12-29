// Run only in an isolated VS Code Extension Development Host.
// The real provider, command service, document model and daemon are involved.
const v = require('vscode')
const fs = require('node:fs')
const path = require('node:path')
const pause = ms => new Promise(resolve => setTimeout(resolve, ms))

exports.run = async () => {
  if (process.env.RUNNER_ENVIRONMENT !== 'github-hosted') throw Error('expected disposable CI')
  const base = process.env.TSUGU_HOME
  const milestone = label => fs.appendFileSync(path.join(base, 'stages'), label + '\n')
  const extension = v.extensions.getExtension('mkusaka.tsugu-tab')
  if (!extension) throw Error('missing development extension')
  await extension.activate()
  milestone('activated')
  const initial = 'let counter = 42;\nlet coun'
  const expected = 'let counter = 42;\nlet counter = 42;'
  const scenario = async (filename, positive) => {
    const file = path.join(base, filename)
    fs.writeFileSync(file, initial)
    const doc = await v.workspace.openTextDocument(v.Uri.file(file))
    const editor = await v.window.showTextDocument(doc)
    const end = doc.positionAt(initial.length)
    editor.selection = new v.Selection(end, end)
    await v.commands.executeCommand('workbench.action.focusActiveEditorGroup')
    await pause(500)
    if (!v.workspace.isTrusted || !v.window.state.focused ||
        !v.workspace.getConfiguration('tsugu').get('enabled')) throw Error('host not ready')
    await v.commands.executeCommand('editor.action.inlineSuggest.trigger')
    await pause(1000)
    await v.commands.executeCommand('editor.action.inlineSuggest.commit')
    await pause(300)
    if (doc.getText() !== (positive ? expected : initial)) throw Error('unexpected document')
    if (positive) await doc.save()
    await v.commands.executeCommand('workbench.action.closeActiveEditor')
  }
  await scenario('example.rs', true)
  milestone('committed')
  await scenario('.env', false)
  milestone('excluded')
  await scenario('second.rs', true)
  milestone('reactivated')
}
