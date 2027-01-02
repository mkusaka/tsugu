// Called only by the isolated, model-free Extension Development Host fixture.
// Exercise a delayed peer alongside Tsugu without reading any other document.
exports.exercisePeers = async (v, editor, end, observers, counts, check, waitFor, pause) => {
  const doc = editor.document
  const version = doc.version
  const initial = doc.getText()
  const selector = {scheme: 'file', language: 'rust'}
  let pending
  observers.push(v.languages.registerDocumentSymbolProvider(selector, {
    provideDocumentSymbols(target) {
      if (target !== doc) return []
      counts.symbols++
      const range = new v.Range(0, 4, 0, 11)
      return [new v.DocumentSymbol('counter', '', v.SymbolKind.Variable, range, range)]
    }
  }))
  observers.push(v.languages.registerInlineCompletionItemProvider(selector, {
    provideInlineCompletionItems(target, pos, context, token) {
      if (target !== doc || !pos.isEqual(end) || token.isCancellationRequested) return []
      counts.peers++
      if (pending || context.triggerKind !== v.InlineCompletionTriggerKind.Invoke) return []
      return new Promise(resolve => { pending = {token, resolve} })
    }
  }))
  const command = action => v.commands.executeCommand('editor.action.inlineSuggest.' + action)
  const focused = () => v.window.state.focused && v.window.activeTextEditor === editor &&
    editor.document === doc && !doc.isClosed && editor.selections.length === 1 && editor.selection.isEmpty
  const unchanged = () => doc.version === version && doc.getText() === initial
  const at = pos => focused() && editor.selection.active.isEqual(pos)
  // Let startup selection notifications settle before arming the probe.
  await pause(350)
  check(at(end), 'selection')
  check(unchanged(), 'peer-stale')
  // Do not await the first trigger until the deliberately slow peer returns.
  // The host may reject the command when its request is cancelled.
  const first = Promise.resolve(command('trigger')).then(() => true, error => error?.name === 'Canceled')
  try {
    check(await waitFor(() => pending && counts.symbols > 0, 3000), 'peer-start')
    check(at(end) && !pending.token.isCancellationRequested, 'peer-start')
    check(unchanged(), 'peer-stale')
    const start = doc.positionAt(0)
    editor.selection = new v.Selection(start, start)
    check(await waitFor(() => at(start), 2000), 'selection')
    check(unchanged(), 'peer-stale')
    // An empty prefix at the new caret cannot produce a Tsugu suggestion.
    const next = Promise.resolve(command('trigger')).then(() => true, () => false)
    check(await waitFor(() => pending.token.isCancellationRequested, 3000), 'peer-cancel')
    counts.cancelled++
    pending.resolve([new v.InlineCompletionItem('stale_peer', new v.Range(end, end))])
    check((await Promise.all([first, next])).every(Boolean), 'commands')
    await pause(250)
    check(at(start), 'selection')
    check(unchanged(), 'peer-stale')
    await command('commit')
    await pause(250)
    check(unchanged(), 'peer-stale')
    check(at(start), 'selection')
    editor.selection = new v.Selection(end, end)
    check(await waitFor(() => at(end), 2000), 'selection')
  } finally {
    pending?.resolve([])
  }
}
