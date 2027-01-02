// Simulate host scheduling without any editor, daemon or live document.
const test = require('node:test')
const assert = require('node:assert/strict')
const {exercisePeers} = require('../../../tests/desktop/peers.cjs')

async function trial(fault) {
  const positionAt = offset => ({offset, isEqual: other => other.offset === offset})
  const end = positionAt(26)
  const doc = {version: 1, positionAt, getText: () => 'let counter = 42;\nlet coun'}
  const token = {isCancellationRequested: false}
  const observers = []
  const counts = {peers: 0, symbols: 0, cancelled: 0}
  const editor = {document: doc, selections: [{}], selection: {active: end, isEmpty: true}}
  let peer, symbols, late, disposed = 0, commits = 0
  const moved = positionAt(5)
  const listener = () => ({dispose() { disposed++ }})
  const v = {
    window: {state: {focused: true}, activeTextEditor: editor},
    Selection: class { constructor(active) { Object.assign(this, {active, isEmpty: true}) } },
    Range: class {}, DocumentSymbol: class {}, SymbolKind: {Variable: 1},
    InlineCompletionItem: class {}, InlineCompletionTriggerKind: {Invoke: 0},
    languages: {
      registerDocumentSymbolProvider(_, provider) { symbols = provider; return listener() },
      registerInlineCompletionItemProvider(_, provider) { peer = provider; return listener() }
    },
    commands: {
      async executeCommand(name) {
        if (name.endsWith('.commit')) {
          commits++
          assert.equal(late, 1)
          if (fault === 'moved') editor.selection = new v.Selection(moved)
          if (fault === 'multiple') editor.selections.push({})
          if (fault === 'switch') v.window.activeTextEditor = undefined
          if (fault === 'stale') doc.version++
          return
        }
        const pos = editor.selection.active
        if (!pos.isEqual(end)) {
          if (fault === 'edited') doc.version++
          if (fault !== 'cancel') token.isCancellationRequested = true
          return
        }
        if (fault !== 'symbols') symbols.provideDocumentSymbols(doc)
        if (fault !== 'peer') {
          const items = await peer.provideInlineCompletionItems(doc, pos, {triggerKind: 0}, token)
          late = items.length
        }
      }
    }
  }
  const check = (ok, reason) => { if (!ok) throw Error(reason) }
  try {
    await exercisePeers(v, editor, end, observers, counts, check, async ready => ready(), async () => {})
    assert.deepEqual(counts, {peers: 1, symbols: 1, cancelled: 1})
    assert.ok(editor.selection.active.isEqual(end))
    assert.deepEqual(peer.provideInlineCompletionItems(doc, end, {triggerKind: 0}, token), [])
    assert.deepEqual(symbols.provideDocumentSymbols({...doc}), [])
    assert.equal(counts.peers, 1, 'an already cancelled request is not competition')
  } finally {
    observers.forEach(item => item.dispose())
    assert.equal(disposed, 2)
    if (fault === 'moved') assert.equal(editor.selection.active, moved)
    if (fault === 'multiple' || fault === 'switch') assert.equal(editor.selection.active.offset, 0)
    if (fault === 'edited') assert.equal(commits, 0)
  }
}

test('desktop peer probe restores the caret after a cancelled reply', () => trial())
for (const [fault, failure] of [['symbols','start'], ['peer','start'], ['cancel','cancel'], ['stale','stale'], ['edited','stale']]) {
  test('desktop peer probe rejects ' + fault + ' fault', async () => {
    await assert.rejects(trial(fault), {message: 'peer-' + failure})
  })
}

for (const fault of ['moved', 'multiple', 'switch']) {
  test('desktop peer probe stops before restoring the caret on ' + fault, async () => {
    await assert.rejects(trial(fault), {message: 'selection'})
  })
}
