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
  const editor = {document: doc, selection: {active: end, isEmpty: true}}
  let peer, symbols, late, disposed = 0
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
          assert.equal(late, 1)
          if (fault === 'stale') doc.version++
          return
        }
        const pos = editor.selection.active
        if (!pos.isEqual(end)) {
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
  } finally {
    observers.forEach(item => item.dispose())
    assert.equal(disposed, 2)
  }
}

test('desktop peer probe restores the caret after a cancelled reply', () => trial())
for (const [fault, failure] of [['symbols','start'], ['peer','start'], ['cancel','cancel'], ['stale','stale']]) {
  test('desktop peer probe rejects ' + fault + ' fault', async () => {
    await assert.rejects(trial(fault), {message: 'peer-' + failure})
  })
}
