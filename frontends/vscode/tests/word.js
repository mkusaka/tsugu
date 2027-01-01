// Exercise the hosted fixture's assertions offline. No editor or live profile.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const test = require('node:test')
const vm = require('node:vm')
const source = fs.readFileSync(path.join(__dirname, '../../../tests/desktop/extension.cjs'), 'utf8')

async function trial(fault, fim = false) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'tg-word-'))
  if (fim) fs.writeFileSync(path.join(home, 'fim'), '')
  const stats = {returned: 0, confirmed: 0, provider_ms: 0}
  const api = {providerStats: () => ({...stats})}
  let now = 0, counts, value, file, doc, symbols
  const on = () => ({dispose() {}})
  const positionAt = offset => ({offset, isEqual: other => offset === other.offset})
  class Selection {
    constructor(active) { Object.assign(this, {active, isEmpty: true}) }
  }
  const editor = {selections: [{}]}
  const insert = text => {
    const offset = editor.selection.active.offset
    value = value.slice(0, offset) + text + value.slice(offset)
    doc.version++
    editor.selection = new Selection(positionAt(offset + text.length))
  }
  const vscode = {
    extensions: {getExtension: () => ({isActive: true, activate: async () => api})},
    Uri: {file: name => name}, Selection, Range: class {}, SymbolKind: {Method: 5},
    DocumentSymbol: class { constructor(name) { this.name = name } },
    languages: {
      registerDocumentSymbolProvider(_, provider) { symbols = provider; return on() }
    },
    window: {
      activeTextEditor: editor, state: {focused: true},
      onDidChangeTextEditorSelection: on, onDidChangeWindowState: on, onDidChangeActiveTextEditor: on,
      showTextDocument: async () => editor
    },
    workspace: {
      isTrusted: true, onDidChangeTextDocument: on, onDidChangeConfiguration: on,
      getConfiguration: () => ({get: () => true, inspect: () => ({globalValue: true})}),
      openTextDocument: async name => {
        file = path.basename(name)
        value = fs.readFileSync(name, 'utf8')
        doc = {version: 1, positionAt, getText: () => value,
          save: async () => { fs.writeFileSync(name, value); return true }}
        editor.document = doc
        return doc
      }
    },
    commands: {
      getCommands: async () => ['trigger', 'commit', 'hide', 'acceptNextWord'].map(a => 'editor.action.inlineSuggest.' + a),
      async executeCommand(name, args) {
        if (file === '.env') return
        if (name === 'type') {
          insert(args.text)
          stats.returned++
        } else if (name.endsWith('.trigger')) {
          if (file === 'example.rs') counts.peers++
          if (file === 'symbols.rs' && fault !== 'absent') {
            const names = Array.from(symbols.provideDocumentSymbols(doc), item => item.name)
            assert.deepEqual(names, ['render_scene', 'render_state'])
            assert.equal(symbols.provideDocumentSymbols({...doc}).length, 0)
          }
          const afterWord = fim ? value.endsWith('a\n}\n') : value.endsWith('counter')
          if (!(['cached','automatic'].includes(fault) && afterWord)) stats.returned++
        } else if (name.endsWith('.acceptNextWord')) {
          if (fault === 'missing') return
          if (fim) {
            insert(fault === 'whole' ? 'a + b' : 'a')
            if (fault === 'suffix') value = value.trimEnd()
          } else insert(fault === 'whole' ? 'ter = 42;' : 'ter')
          if (fault === 'automatic') stats.returned++
          if (fault === 'premature') stats.confirmed++
          if (fault === 'caret') editor.selection = new Selection(positionAt(0))
        } else if (name.endsWith('.commit')) {
          if (file === 'symbols.rs') insert(fault === 'overlap' ? 'er_state' : 'er')
          else if (fim) insert(value.endsWith('a\n}\n') ? ' + b' : 'a + b')
          else insert(value.endsWith('counter') ? ' = 42;' : 'ter = 42;')
          stats.confirmed++
        }
      }
    }
  }
  const peers = {exercisePeers: async (...args) => { counts = args[4] }}
  const context = {
    exports: {}, performance: {now: () => now}, setTimeout(fn, ms) { now += ms; fn() },
    require: id => id === 'vscode' ? vscode : id === './peers.cjs' ? peers : require(id),
    process: {platform: 'darwin', env: {RUNNER_ENVIRONMENT: 'github-hosted', GITHUB_ACTIONS: 'true',
      CI: 'true', TSUGU_HOME: home}}
  }
  try {
    vm.runInNewContext(source, context)
    try { await context.exports.run() }
    catch (error) {
      const stages = fs.readFileSync(path.join(home, 'stages'), 'utf8').trim().split('\n')
      if (stages.at(-1)?.startsWith('failed-')) throw Error(stages.at(-1))
      throw error
    }
    counts = JSON.parse(fs.readFileSync(path.join(home, 'provider-events'), 'utf8'))
    assert.equal(counts.words, 1)
    assert.equal(counts.accepted, 3)
    assert.equal(stats.confirmed, 3)
    assert.equal(stats.returned, 4)
  } finally {
    fs.rmSync(home, {recursive: true, force: true})
  }
}

test('host fixture requires partial acceptance followed by a fresh offer', () => trial())
test('host fixture also counts a fresh automatic offer after the word', () => trial('automatic'))
for (const [fault, reason] of [['missing','word'], ['whole','word'], ['premature','word-count'],
  ['caret','selection'], ['cached','word-refresh']]) {
  test('host fixture detects ' + fault + ' word response', async () => {
    await assert.rejects(trial(fault), {message: 'failed-' + reason})
  })
}

test('FIM host accepts and saves a third hole word by word', () => trial(undefined, true))
for (const [fault, reason] of [['suffix','word'], ['whole','word'], ['premature','word-count'],
  ['caret','selection'], ['cached','word-refresh']]) {
  test('FIM host detects ' + fault + ' word response', async () => {
    await assert.rejects(trial(fault, true), {message: 'failed-' + reason})
  })
}

test('the symbol fixture requires a provider call in its own file', async () => {
  await assert.rejects(trial('absent'), {message: 'failed-symbol-start'})
})
test('the symbol fixture rejects duplication of the existing suffix', async () => {
  await assert.rejects(trial('overlap'), {message: 'failed-unexpected'})
})
