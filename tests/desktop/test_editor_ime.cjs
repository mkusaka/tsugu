// Offline verification of the observer. No editor, host permissions or typing.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const os = require('node:os')
const vm = require('node:vm')
const test = require('node:test')
const fixture = fs.readFileSync(path.join(__dirname, 'editor_ime.cjs'), 'utf8')

async function simulate({mode = 'conversion', text = '日本語', provider, terminal, startup, transient, moved, silent, tamper, delay = 0}) {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'tsugu-observer-'))
  const marker = 'TsuguTrial0123456789ab'
  const file = path.join(base, marker + '.txt')
  let changed, active, opened, now = 0, dispatched = false, disposed = 0
  let value = ''
  const doc = {
    isDirty: false, isClosed: false, getText: () => value, offsetAt: () => delay ? 0 : value.length,
    save: async () => {
      fs.writeFileSync(file, tamper ? 'unexpected' : value)
      doc.isDirty = false
      return true
    }
  }
  const editor = {document: doc, selections: [{}], selection: {isEmpty: true}}
  const disposable = () => ({dispose: () => { disposed++ }})
  const vscode = {
    workspace: {
      isTrusted: true,
      openTextDocument: async target => { assert.equal(target, file); if(transient) opened({}); return doc },
      onDidChangeTextDocument(cb) { changed = cb; return disposable() }
    },
    window: {
      state: {focused: true}, terminals: startup ? [{}] : [], visibleTextEditors: [editor], activeTextEditor: editor,
      showTextDocument: async target => { assert.equal(target, doc); return editor },
      onDidChangeActiveTextEditor(cb) { active = cb; return disposable() },
      onDidOpenTerminal(cb) { opened = cb; return disposable() }
    },
    commands: {executeCommand: async command => assert.equal(command, 'workbench.action.focusActiveEditorGroup')},
    extensions: {getExtension: id => { assert.equal(id, 'mkusaka.tsugu-tab'); return provider }},
    Uri: {file: target => target}
  }
  const context = {
    exports: {}, require: name => name === 'vscode' ? vscode : require(name),
    process: {platform: 'darwin', env: {CI: 'true', RUNNER_ENVIRONMENT: 'github-hosted',
      GITHUB_ACTIONS: 'true', TSUGU_IME_MARKER: marker, TSUGU_IME_FIXTURE: base, TSUGU_IME_TRIAL: mode}},
    Date: {now: () => now},
    setTimeout(cb) {
      now += 500
      if (dispatched && delay) delay--
      if (startup === 'temporary') vscode.window.terminals = []
      if (!dispatched && changed) {
        dispatched = true
        if (moved) active(undefined)
        if (terminal) opened({})
        value = text
        doc.isDirty = true
        if (!silent) changed({document: doc, contentChanges: [{}]})
        fs.writeFileSync(path.join(base, 'keys-finished'), '')
      }
      cb()
    }
  }
  try {
    vm.runInNewContext(fixture, context)
    try {
      await context.exports.run()
    } catch (error) {
      assert.equal(error.message, 'fixture assertion failed')
    }
    assert.equal(disposed, provider || startup === true ? 0 : 3)
    return fs.readFileSync(path.join(base, 'progress'), 'utf8').trim().split('\n')
  } finally {
    fs.rmSync(base, {recursive: true, force: true})
  }
}

test('only real document change and matching saved bytes pass', async () => {
  for (const args of [{}, {delay: 2}, {startup: 'temporary'}, {mode: 'digit', text: '7'}]) {
    assert.deepEqual(await simulate(args), ['ready', 'converted', 'saved'])
  }
})

for (const [name, args, reason] of [
  ['literal keys', {text: 'nihongo'}, 'literal'],
  ['newline', {text: '日本語\n'}, 'mismatch'],
  ['kana only', {text: 'にほんご'}, 'mismatch'],
  ['conversion in probe', {text: '日本語', mode: 'digit'}, 'mismatch'],
  ['without document change', {silent: true}, 'mismatch'],
  ['provider present', {provider: {}}, 'isolation'],
  ['terminal during open', {transient: true}, 'isolation'],
  ['startup terminal', {startup: true}, 'startup-terminal'],
  ['terminal opened', {terminal: true}, 'terminal'],
  ['editor switched', {moved: true}, 'switched'],
  ['stale caret', {delay: 10}, 'selection'],
  ['disk corruption', {tamper: true}, 'disk']
]) {
  test('reject ' + name, async () => {
    assert.equal((await simulate(args)).at(-1), 'failed-' + reason)
  })
}
