// Exercise the hosted fixture's assertions offline. No editor or live profile.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const test = require('node:test')
const vm = require('node:vm')
const {context: clip} = require('../out/client')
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
  let peer, peerCommand, peerItem, rounds = 0
  const saved = [], closed = []
  let justEdited = false
  let hidden = false, undo, redo
  const current = () => ({value, selection: editor.selection})
  const editor = {
    selections: [{}],
    async edit(change) {
      change({replace(range, text) {
        const start = range.start.offset
        const end = range.end.offset
        assert.ok(start > editor.selection.active.offset)
        assert.equal(value.slice(start, end), 'before')
        if (fault === 'ignored-edit') return
        value = value.slice(0, start) + text + value.slice(end)
        doc.version++
        if (fault === 'moved') editor.selection = new Selection(positionAt(start))
        if (fault === 'immediate') stats.returned++
        justEdited = true
      }})
      return true
    }
  }
  const insert = text => {
    if (file === 'history.rs') {
      undo = current()
      redo = undefined
    }
    const offset = editor.selection.active.offset
    value = value.slice(0, offset) + text + value.slice(offset)
    doc.version++
    editor.selection = new Selection(positionAt(offset + text.length))
  }
  const vscode = {
    extensions: {getExtension: () => ({isActive: true, activate: async () => api})},
    Uri: {file: name => name}, Selection, SymbolKind: {Method: 5},
    Range: class { constructor(start, end) { Object.assign(this, {start, end}) } },
    InlineCompletionTriggerKind: {Invoke: 0, Automatic: 1},
    InlineCompletionItem: class {
      constructor(insertText, range, command) { Object.assign(this, {insertText, range, command}) }
    },
    DocumentSymbol: class { constructor(name) { this.name = name } },
    languages: {
      registerInlineCompletionItemProvider(_, provider) { peer = provider; return on() },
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
        if (!fim && file === 'second.rs') {
          assert.ok(value.endsWith('\r\nlet counter = 42;\r\nlet coun'))
          const cut = value.length - 4096
          assert.ok(cut > 0)
          assert.equal(value.slice(cut - 1, cut + 8), '🧑🏽‍💻か\u3099')
          for (const accepted of ['', 'ter']) {
            const text = value + accepted
            const {prefix} = clip(text.slice(-4096), '', text.length)
            assert.ok(prefix === value.slice(value.indexOf('\n') + 1) + accepted)
          }
          if (fault === 'newline') value = value.replaceAll('\r\n', '\n')
        }
        doc = {version: 1, positionAt, getText: () => value,
          save: async () => { saved.push(file); fs.writeFileSync(name, value); return true }}
        editor.document = doc
        return doc
      }
    },
    commands: {
      registerCommand(name, handler) { peerCommand = {name, handler}; return on() },
      getCommands: async () => ['undo', 'redo',
        ...['trigger', 'commit', 'hide', 'acceptNextWord'].map(a => 'editor.action.inlineSuggest.' + a)],
      async executeCommand(name, args) {
        if (name.endsWith('.closeActiveEditor')) closed.push(file)
        if (file === '.env') return
        if (file === 'history.rs') {
          if (name.endsWith('.hide')) {
            hidden = true
            if (fault === 'hide-count') stats.confirmed++
            return
          }
          if (name.endsWith('.trigger')) {
            if (fault === 'no-display' || (fault === 'no-refresh' && hidden)) return
            hidden = false
          }
          if (name.endsWith('.commit')) {
            if (hidden && fault !== 'hidden-commit') return
            insert('ter = 42')
            stats.confirmed++
            return
          }
          if (name === 'undo' || name === 'redo') {
            const step = name === 'undo' ? undo : redo
            assert.ok(step)
            if (fault === name || (fault === 'full-undo' && value.endsWith('counter = 42;'))) return
            if (name === 'undo') redo = current()
            else undo = current()
            value = step.value
            editor.selection = step.selection
            doc.version++
            if (fault === 'undo-suffix') value = value.slice(0, -1)
            if (fault === 'undo-caret') editor.selection = new Selection(positionAt(0))
            if (fault === name + '-count') stats.confirmed++
            return
          }
        }
        if (justEdited) {
          assert.ok(name.endsWith('.commit'), 'fixture must try commit before hiding or refreshing')
          justEdited = false
          const stale = file === 'right.rs' ? 'stale-whole' : 'stale-word'
          if (fault === 'unexpected') throw Error('host')
          if (fault === 'blur') vscode.window.state.focused = false
          if (fault === stale || fault === 'stale-both' || fault === 'blur') {
            insert(file === 'right.rs' ? 'ter = 42;' : ' = 42;')
            stats.confirmed++
            return
          }
          if (fault !== 'immediate') return
        }
        if (name === 'type') {
          insert(args.text)
          stats.returned++
        } else if (name.endsWith('.trigger')) {
          if (file === 'example.rs') counts.peers++
          if (file === 'race.rs') {
            rounds++
            const pos = editor.selection.active
            const offer = (target, point, triggerKind, isCancellationRequested = false) =>
              peer.provideInlineCompletionItems(target, point, {triggerKind}, {isCancellationRequested})
            assert.equal(offer({...doc}, pos, 0).length, 0)
            assert.equal(offer(doc, positionAt(0), 0).length, 0)
            assert.equal(offer(doc, pos, 1).length, 0)
            assert.equal(offer(doc, pos, 0, true).length, 0)
            if (fault !== 'peer-absent' && !(fault === 'different-rounds' && rounds % 2 === 0)) {
              peerItem = offer(doc, pos, 0)[0]
              assert.ok(peerItem.range.start.isEqual(pos) && peerItem.range.end.isEqual(pos))
              assert.equal(peerItem.command.command, peerCommand.name)
              assert.equal(peerItem.insertText, 'ter = 73;')
            }
            if (fault === 'peer-early') peerCommand.handler()
            if (fault === 'tsugu-absent' || (fault === 'different-rounds' && rounds % 2 === 1)) return
          }
          if (file === 'symbols.rs' && fault !== 'absent') {
            const names = Array.from(symbols.provideDocumentSymbols(doc), item => item.name)
            assert.deepEqual(names, ['render_scene', 'render_state'])
            assert.equal(symbols.provideDocumentSymbols({...doc}).length, 0)
          }
          const afterWord = fim ? value.endsWith('a\n}\n') : value.endsWith('counter')
          if (fault === 'no-old' && file === 'right.rs') return
          if (fault === 'no-new' && value.endsWith(' // after')) return
          if (!(['cached','automatic'].includes(fault) && afterWord)) stats.returned++
        } else if (name.endsWith('.acceptNextWord')) {
          if (fault === 'missing') return
          if (fim) {
            insert(fault === 'whole' ? 'a + b' : 'a')
            if (fault === 'suffix') value = value.trimEnd()
          } else insert(fault === 'whole' ? 'ter = 42;' : 'ter')
          if (fault === 'automatic' && file === 'second.rs') stats.returned++
          if (fault === 'premature') stats.confirmed++
          if (fault === 'caret') editor.selection = new Selection(positionAt(0))
        } else if (name.endsWith('.commit')) {
          if (file === 'race.rs') {
            if (fault === 'peer-wins' || fault === 'peer-wrong') {
              insert(peerItem.insertText)
              if (fault === 'peer-wins') peerCommand.handler()
              else stats.confirmed++
              return
            }
            if (fault === 'both') peerCommand.handler()
            insert(fault === 'other-text' ? 'ter = 12;' : 'ter = 42;')
            if (fault === 'neither') return
          } else if (file === 'right.rs') insert('ter = 73;')
          else if (file === 'word-right.rs') insert(' = 73;')
          else if (file === 'symbols.rs') insert(fault === 'overlap' ? 'er_state' : 'er')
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
      if (fault === 'stale-both') {
        assert.equal(error.message, 'independent fixture assertions failed')
        assert.deepEqual(stages.slice(-8), ['revised-ready', 'failed-suffix-stale',
          'word-revised-ready', 'failed-suffix-stale', 'race-ready', 'race', 'history-ready', 'history'])
        for (const name of ['right.rs', 'word-right.rs']) {
          assert.ok(!saved.includes(name) && !closed.includes(name))
        }
      }
      if (fault === 'blur') assert.equal(stages.at(-1), 'failed-focus')
      if (fault === 'unexpected') assert.equal(stages.at(-1), 'revised-ready')
      const failed = stages.find(stage => stage.startsWith('failed-'))
      if (failed) throw Error(failed)
      throw error
    }
    counts = JSON.parse(fs.readFileSync(path.join(home, 'provider-events'), 'utf8'))
    assert.equal(counts.words, fim ? 1 : 3)
    assert.equal(counts.dismissed, fim ? 0 : 1)
    assert.equal(counts.undos, fim ? 0 : 2)
    assert.equal(counts.redos, fim ? 0 : 1)
    assert.equal(counts.suffixEdits, fim ? 0 : 2)
    const peerWon = fault === 'peer-wins'
    assert.equal(counts.peerOffers, fim ? 0 : 1)
    assert.equal(counts.peerWins, Number(peerWon))
    assert.equal(counts.accepted, fim ? 3 : peerWon ? 6 : 7)
    assert.equal(stats.confirmed, counts.accepted)
    assert.equal(stats.returned, fim ? 4 : 12)
  } finally {
    fs.rmSync(home, {recursive: true, force: true})
  }
}

test('host fixture requires partial acceptance followed by a fresh offer', () => trial())
test('host fixture also counts a fresh automatic offer after the word', () => trial('automatic'))
for (const [fault, reason] of [['missing','word'], ['whole','word'], ['premature','word-count'],
  ['caret','selection'], ['cached','word-refresh'], ['newline','initial']]) {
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

test('both stale commits fail without saving or closing buffers, then race and history still run', async () => {
  await assert.rejects(trial('stale-both'), {message: 'failed-suffix-stale'})
})
for (const [fault, reason] of [['blur', 'failed-focus'], ['unexpected', 'host']]) {
  test('the host stops immediately on ' + fault, async () => {
    await assert.rejects(trial(fault), {message: reason})
  })
}

test('a fresh automatic offer may win the suffix edit race', () => trial('immediate'))
for (const [fault, reason] of [['stale-whole','suffix-stale'], ['stale-word','suffix-stale'],
  ['no-old','suffix-offer'], ['no-new','suffix-refresh'], ['moved','selection'], ['ignored-edit','suffix-edit']]) {
  test('the suffix edit fixture detects ' + fault, async () => {
    await assert.rejects(trial(fault), {message: 'failed-' + reason})
  })
}

test('the host may choose the live peer without crediting Tsugu', () => trial('peer-wins'))
for (const [fault, reason] of [['peer-absent','peer-offer'], ['tsugu-absent','peer-offer'],
  ['different-rounds','peer-offer'], ['peer-early','peer-count'], ['peer-wrong','peer-count'], ['both','peer-count'],
  ['neither','peer-count'], ['other-text','unexpected']]) {
  test('live provider race rejects ' + fault, async () => {
    await assert.rejects(trial(fault), {message: 'failed-' + reason})
  })
}

for (const [fault, reason] of [['no-display','dismiss-offer'], ['hide-count','dismiss'],
  ['hidden-commit','dismiss'], ['no-refresh','dismiss-refresh'], ['undo','undo'], ['full-undo','undo'],
  ['undo-suffix','undo'], ['undo-caret','selection'], ['redo','redo'],
  ['undo-count','history-count'], ['redo-count','history-count']]) {
  test('dismissal, undo and redo fixture rejects ' + fault, async () => {
    await assert.rejects(trial(fault), {message: 'failed-' + reason})
  })
}
