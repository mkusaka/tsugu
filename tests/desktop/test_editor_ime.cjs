// Offline verification of the observer. No editor, host permissions or typing.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const os = require('node:os')
const vm = require('node:vm')
const test = require('node:test')
const fixture = fs.readFileSync(path.join(__dirname, 'editor_ime.cjs'), 'utf8')

async function simulate({mode = 'conversion', text = '日本語', provider, terminal, startup, cursor, transient, moved, silent, tamper, delay = 0, selection, focus}) {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'tsugu-observer-'))
  const marker = 'TsuguTrial0123456789ab'
  const file = path.join(base, marker + '.txt')
  const armed = path.join(base, marker + '.armed')
  let changed, active, opened, closed, selected, now = 0, dispatched = false, disposed = 0
  let value = ''
  const doc = {
    version: 1, isDirty: false, isClosed: false, getText: () => value, offsetAt: () => delay ? 0 : value.length,
    save: async () => {
      if (terminal === 'save') opened({})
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
      openTextDocument: async target => {
        assert.equal(target, file)
        assert.equal(vscode.window.terminals.length, 0)
        if (cursor && startup === 'temporary') assert.ok(now >= 12500, 'full quiet interval after close')
        else if (cursor) assert.ok(now >= (startup === 'late' ? 19500 : 12000), 'opened before quiet interval')
        if (transient) opened({})
        return doc
      },
      onDidChangeTextDocument(cb) { changed = cb; return disposable() }
    },
    window: {
      state: {focused: true}, terminals: startup === true || startup === 'temporary' ? [{}] : [], visibleTextEditors: [editor], activeTextEditor: editor,
      showTextDocument: async target => { assert.equal(target, doc); return editor },
      onDidChangeActiveTextEditor(cb) { active = cb; return disposable() },
      onDidChangeTextEditorSelection(cb) { selected = cb; return disposable() },
      onDidCloseTerminal(cb) { closed = cb; return disposable() },
      onDidOpenTerminal(cb) { opened = cb; return disposable() }
    },
    commands: {executeCommand: async command => assert.equal(command, 'workbench.action.focusActiveEditorGroup')},
    extensions: {getExtension: id => { assert.equal(id, 'mkusaka.tsugu-tab'); return provider }},
    Uri: {file: target => target}
  }
  const request = path.join(base, 'needs-focus')
  if (focus) {
    vscode.window.state.focused = focus === 'late'
    if (focus !== 'background') vscode.window.activeTextEditor = undefined
    if (focus === 'other') vscode.window.visibleTextEditors = []
  }
  let requests = 0
  const context = {
    exports: {}, require: name => name === 'vscode' ? vscode : require(name),
    process: {platform: 'darwin', env: {CI: 'true', RUNNER_ENVIRONMENT: 'github-hosted',
      GITHUB_ACTIONS: 'true', TSUGU_IME_MARKER: marker, TSUGU_IME_FIXTURE: base, TSUGU_IME_TRIAL: mode, TSUGU_IME_CURSOR: cursor ? '1' : '0'}},
    Date: {now: () => now},
    setTimeout(cb) {
      now += 500
      if (!changed && focus) {
        if (fs.existsSync(request)) {
          assert.equal(vscode.window.visibleTextEditors[0], editor)
          assert.equal(vscode.window.state.focused, false)
          vscode.window.activeTextEditor = editor
          requests++
          vscode.window.state.focused = true
        } else if (focus === 'late') {
          vscode.window.activeTextEditor = editor
          vscode.window.state.focused = false
        }
      }
      if (dispatched && delay) delay--
      if (startup === 'temporary' && now === 500) {
        vscode.window.terminals = []
        closed?.({})
      }
      if (now === 13000 && typeof startup === 'string' && startup.startsWith('display-')) {
        assert.ok(fs.existsSync(file))
        assert.ok(!fs.existsSync(armed))
        opened({})
        if (startup === 'display-changed') doc.version++
        if (startup === 'display-switch') vscode.window.activeTextEditor = {}
        if (startup === 'display-persistent') vscode.window.terminals = [{}]
      }
      if (startup === 'display-transient' && now === 14500) closed({})
      if (startup === 'late' && now === 7500) opened({})
      if (startup === 'repeated' && now % 5000 === 0) opened({})
      if (!dispatched && changed) {
        assert.equal(fs.existsSync(armed), true)
        if (startup === 'display-transient') assert.ok(now >= 18000)
        dispatched = true
        if (moved) active(undefined)
        if (terminal === true) opened({})
        if (moved || terminal === true) assert.equal(fs.existsSync(armed), false)
        value = text
        doc.isDirty = true
        if (selection === 'offset') delay = 10
        if (!silent) changed({document: doc, contentChanges: [{}]})
        if (terminal === 'after') { opened({}); assert.equal(fs.existsSync(armed), false) }
        if (selection === 'drift') delay = 10
        if (selection === 'range') editor.selection.isEmpty = false
        if (selection === 'count') editor.selections.push({})
        if (selection) selected({textEditor: editor})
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
    assert.equal(fs.existsSync(armed), false)
    assert.equal(disposed, provider ? 0 : changed ? 5 : 2)
    assert.equal(fs.existsSync(request), false)
    assert.equal(fs.existsSync(path.join(base, 'startup-terminal-seen')), ['late','temporary','display-transient'].includes(startup))
    assert.equal(requests, ['late','background','inactive'].includes(focus) ? 1 : 0)
    return fs.readFileSync(path.join(base, 'progress'), 'utf8').trim().split('\n')
  } finally {
    fs.rmSync(base, {recursive: true, force: true})
  }
}

test('only real document change and matching saved bytes pass', async () => {
  for (const args of [{}, {cursor:true}, {cursor:true,startup:'temporary'}, {cursor:true,startup:'late'}, {delay: 2}, {startup: 'temporary'}, {mode: 'digit', text: '7'},
    {focus: 'late'}, {focus: 'background'}, {focus: 'inactive'}]) {
    assert.deepEqual(await simulate(args), ['ready', 'converted', 'saved'])
  }
})

test('Cursor waits for a terminal opened after display to close and settle before authorizing keys', async () => {
  assert.deepEqual(await simulate({cursor:true,startup:'display-transient'}), ['ready','converted','saved'])
})

for (const [name, args, reason] of [
  ['literal keys', {text: 'nihongo'}, 'literal'],
  ['newline', {text: '日本語\n'}, 'mismatch'],
  ['kana only', {text: 'にほんご'}, 'mismatch'],
  ['conversion in probe', {text: '日本語', mode: 'digit'}, 'mismatch'],
  ['without document change', {silent: true}, 'mismatch'],
  ['provider present', {provider: {}}, 'isolation'],
  ['terminal during open', {transient: true}, 'terminal-open'],
  ['Cursor terminal during open', {cursor: true, transient: true}, 'terminal-open'],
  ['Cursor terminal after arming', {cursor: true, terminal: true}, 'terminal-before-edit'],
  ['Cursor terminal after the last edit', {cursor: true, terminal:'after'}, 'terminal-after-edit'],
  ['Cursor persistent terminal after display', {cursor:true,startup:'display-persistent'}, 'startup-terminal'],
  ['Cursor buffer touched during startup', {cursor:true,startup:'display-changed'}, 'initial'],
  ['Cursor target switched during startup', {cursor:true,startup:'display-switch'}, 'isolation'],
  ['startup terminal', {startup: true}, 'startup-terminal'],
  ['terminal opened before change', {terminal: true}, 'terminal-before-edit'],
  ['terminal opened after change', {terminal: 'after'}, 'terminal-after-edit'],
  ['terminal opened during save', {terminal: 'save'}, 'terminal-save'],
  ['repeated startup terminals', {cursor:true,startup:'repeated'}, 'startup-terminal'],
  ['editor switched', {moved: true}, 'switched'],
  ['stale caret', {delay: 10}, 'selection'],
  ['other window with no scratch editor', {focus: 'other'}, 'focus'],
  ...['count','range','drift','offset'].map(selection => [
    'digit with selection ' + selection, {mode: 'digit', text: '7', selection}, 'selection-' + selection
  ]),
  ['disk corruption', {tamper: true}, 'disk']
]) {
  test('reject ' + name, async () => {
    assert.equal((await simulate(args)).at(-1), 'failed-' + reason)
  })
}
