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
  const api = await extension.activate()
  check(typeof api?.providerStats === 'function', 'activation')
  check(extension.isActive, 'activation')
  milestone('activated')
  check(await waitFor(enabled, 5000), 'setting')
  check(v.workspace.getConfiguration('tsugu').inspect('enabled')?.globalValue === true, 'profile')
  check(v.workspace.getConfiguration('editor').get('inlineSuggest.enabled') === true, 'inline')
  milestone('configured')

  const fim = fs.existsSync(path.join(base, 'fim'))
  // Count provider activity and cancellation events. Do not log
  // command arguments, document identifiers, cursor positions or text.
  const counts = {typed: 0, triggers: 0, commits: 0, selections: 0, documents: 0,
    windows: 0, editors: 0, config: 0, trigger_ms: 0, accepted: 0, words: 0, suffixEdits: 0, peers: 0, symbols: 0, cancelled: 0,
    peerOffers: 0, peerWins: 0, dismissed: 0, undos: 0, redos: 0}
  const observe = (event, key) => event(() => { counts[key]++ })
  const observers = [
    observe(v.window.onDidChangeTextEditorSelection, 'selections'),
    observe(v.workspace.onDidChangeTextDocument, 'documents'),
    observe(v.window.onDidChangeWindowState, 'windows'),
    observe(v.window.onDidChangeActiveTextEditor, 'editors'),
    observe(v.workspace.onDidChangeConfiguration, 'config')
  ]
  const snapshot = () => fs.writeFileSync(path.join(base, 'provider-events'), JSON.stringify({...counts, ...api.providerStats()}))
  class CaseFailure extends Error {}
  let failures = 0
  const scenario = async (filename, positive, label, independent = false) => {
    const before = api.providerStats()
    const symbol = label === 'symbols'
    const race = label === 'race'
    const history = label === 'history'
    const changedRight = label === 'revised' || label === 'word-revised'
    // In the model-free word trial the 4096-unit left cut is inside
    // the first emoji. Accepting "ter" moves the cut into the ZWJ sequence.
    // Both requests must keep the same declaration after the CRLF.
    const tail = '\r\nlet counter = 42;\r\nlet coun'
    const cluster = '🧑🏽‍💻か\u3099'
    const long = !fim && label === 'reactivated'
    const [start, suffix, completion] = changedRight
      ? ['let counter = 42; // before\nlet counter = 73; // after\nlet coun', ' // before', 'ter = 73;']
      : symbol ? ['fn run() { task.rend', '_state(); }', 'er']
      : fim ? ['fn add(a: i32, b: i32) -> i32 {\n    ', '\n}\n', 'a + b']
      : long ? ['// ' + 'x'.repeat(300) + cluster +
          '\r\n// ' + 'y'.repeat(4097 - 5 - cluster.length - tail.length) + tail, '', 'ter = 42;']
      : history ? ['let counter = 42;\nlet coun', ';', 'ter = 42']
      : ['let counter = 42;\nlet coun', '', 'ter = 42;']
    const tsuguExpected = start + completion + (changedRight ? ' // after' : suffix)
    // Exercise the typed-prefix and whole-hole forms in separate files.
    const word = history || label === 'word-revised' || label === (fim ? 'continued' : 'reactivated')
    const prefix = fim && !word && label !== 'reactivated' ? start + 'a' : start
    const initial = prefix + suffix
    // Type only the last character of the synthetic prefix. The extension
    // must supply the entire remaining hole, including the first operand
    // in the second document. Leave the negative control pristine.
    const typeLast = fim && positive
    const opened = typeLast ? prefix.slice(0, -1) : prefix
    const file = path.join(base, filename)
    fs.writeFileSync(file, opened + suffix, {flag: 'wx', mode: 0o600})
    const doc = await v.workspace.openTextDocument(v.Uri.file(file))
    const editor = await v.window.showTextDocument(doc, {preview: false, preserveFocus: false})
    let end = doc.positionAt(opened.length)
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
    check(doc.getText() === opened + suffix, 'initial')
    if (typeLast) {
      // Let focus and programmatic selection notifications settle before
      // allowing a real typing event to trigger automatic inline completion.
      await pause(350)
      check(ready(), 'selection')
      counts.typed++
      await v.commands.executeCommand('type', {text: prefix.slice(-1)})
      check(await waitFor(() => doc.getText() === initial, 2000), 'initial')
      end = doc.positionAt(prefix.length)
      check(await waitFor(ready, 2000), 'selection')
    }
    const commands = await v.commands.getCommands()
    check(['trigger','commit'].every(action => commands.includes('editor.action.inlineSuggest.' + action)), 'commands')
    milestone(label + '-ready')
    // Only independent result mismatches may leave a synthetic document open.
    // Never save, revert or close a failing buffer. The next case opens a new
    // file and must establish its own editor, focus and exact initial text.
    const result = (ok, reason) => {
      if (ok) return
      if (!independent) check(false, reason)
      check(active(), 'focus')
      check(v.workspace.getConfiguration('tsugu').inspect('enabled')?.globalValue === true, 'profile')
      check(v.workspace.getConfiguration('tsugu').get('symbols') === true, 'setting')
      check(v.workspace.getConfiguration('editor').get('inlineSuggest.enabled') === true, 'inline')
      milestone('failed-' + reason)
      throw new CaseFailure()
    }
    const peers = !fim && label === 'committed'
    if (peers) {
      check(v.workspace.getConfiguration('tsugu').get('symbols') === true, 'setting')
      await require('./peers.cjs').exercisePeers(v, editor, end, observers, counts, check, waitFor, pause)
    }
    const peerText = 'ter = 73;'
    if (race) {
      // Both providers are eligible at the same hole. The host chooses
      // the winner. Its command alone may record the accepted text.
      const command = 'tsuguFixture.peerAccepted'
      observers.push(v.commands.registerCommand(command, () => { counts.peerWins++ }))
      observers.push(v.languages.registerInlineCompletionItemProvider({scheme: 'file', language: 'rust'}, {
        provideInlineCompletionItems(target, pos, info, token) {
          if (target !== doc || !pos.isEqual(end) || token.isCancellationRequested ||
              info.triggerKind !== v.InlineCompletionTriggerKind.Invoke || doc.getText() !== initial) return []
          counts.peerOffers++
          return [new v.InlineCompletionItem(peerText, new v.Range(end, end), {title: 'Peer acceptance', command})]
        }
      }))
    }
    const priorSymbols = counts.symbols
    if (symbol) {
      // Neither the prefix nor the previous lines declare either name.
      // Only the extra provider knows which letters fit the existing suffix.
      const match = new v.Range(doc.positionAt(prefix.length - 4), doc.positionAt(prefix.length + 6))
      const selector = {scheme: 'file', language: 'rust'}
      observers.push(v.languages.registerDocumentSymbolProvider(selector, {
        provideDocumentSymbols(target) {
          if (target !== doc) return []
          counts.symbols++
          return ['render_scene', 'render_state'].map(name =>
            new v.DocumentSymbol(name, '', v.SymbolKind.Method, match, match))
        }
      }))
    }
    const priorPeers = counts.peers
    let beforeWord
    const accept = async (baseline, action) => {
      const revision = doc.version
      // Retry only while the document and selection for this phase are unchanged.
      for (let attempt = 0; attempt < (positive ? 3 : 2); attempt++) {
        check(ready() && doc.version === revision && doc.getText() === baseline, 'changed')
        let previousTsugu, previousPeer
        // Explicit triggers can reuse a completed empty reply. Hide it
        // before trying again. Leave an initial automatic FIM request alone.
        if (!typeLast || (word && action === 'commit') || attempt > 0) {
          if (attempt > 0 && commands.includes('editor.action.inlineSuggest.hide')) {
            await v.commands.executeCommand('editor.action.inlineSuggest.hide')
            await pause(100)
          }
          if (race || history) {
            previousTsugu = api.providerStats().returned
            previousPeer = counts.peerOffers
          }
          counts.triggers++
          const started = performance.now()
          await v.commands.executeCommand('editor.action.inlineSuggest.trigger')
          counts.trigger_ms += Math.round(performance.now() - started)
        }
        snapshot()
        await pause(fim ? 5300 : 1300)
        check(ready() && doc.version === revision && doc.getText() === baseline, 'changed')
        if (action === 'show') {
          if (race) {
            if (counts.peerOffers > previousPeer && api.providerStats().returned > previousTsugu) return true
          } else if (api.providerStats().returned > (history ? previousTsugu : before.returned)) return true
          continue
        }
        if (action === 'commit') counts.commits++
        else beforeWord = api.providerStats().returned
        await v.commands.executeCommand('editor.action.inlineSuggest.' + action)
        if (await waitFor(() => doc.version !== revision, 600)) return
      }
    }
    const original = doc.version
    let baseline = initial
    const historyStep = async (command, expected, confirmed) => {
      check(active(), 'focus')
      const revision = doc.version
      await v.commands.executeCommand(command)
      check(await waitFor(() => doc.version > revision && doc.getText() === expected, 1500), command)
      end = doc.positionAt(expected.length - suffix.length)
      check(await waitFor(ready, 1500), 'selection')
      result(api.providerStats().confirmed === confirmed, 'history-count')
      if (command === 'undo') counts.undos++
      else counts.redos++
    }
    if (history) {
      check(['undo', 'redo', 'editor.action.inlineSuggest.hide'].every(id => commands.includes(id)), 'commands')
      result(await accept(initial, 'show'), 'dismiss-offer')
      result(api.providerStats().confirmed === before.confirmed, 'dismiss-offer')
      await v.commands.executeCommand('editor.action.inlineSuggest.hide')
      counts.commits++
      await v.commands.executeCommand('editor.action.inlineSuggest.commit')
      check(!(await waitFor(() => doc.version !== original, 600)) && ready() && doc.getText() === initial &&
        api.providerStats().confirmed === before.confirmed, 'dismiss')
      counts.dismissed++
    }
    if (word) {
      check(['acceptNextWord', 'hide'].every(action => commands.includes('editor.action.inlineSuggest.' + action)), 'commands')
      const prior = api.providerStats().returned
      await accept(initial, 'acceptNextWord')
      if (history) result(beforeWord > prior, 'dismiss-refresh')
      const partial = prefix + (fim ? 'a' : 'ter')
      baseline = partial + suffix
      check(active(), 'focus')
      result(doc.version !== original && doc.getText() === baseline, 'word')
      end = doc.positionAt(partial.length)
      check(await waitFor(ready, 2000), 'selection')
      if (!changedRight) {
        // The plain word trial explicitly requests a fresh remainder.
        // The suffix trial must exercise the host's existing cached item.
        await v.commands.executeCommand('editor.action.inlineSuggest.hide')
        await pause(100)
      }
      result(api.providerStats().confirmed === before.confirmed, 'word-count')
      counts.words++
      if (history) {
        // Undo only the accepted word. Leave the suffix in place, then
        // require a new provider reply before accepting the whole hole.
        await historyStep('undo', initial, before.confirmed)
        baseline = initial
        beforeWord = api.providerStats().returned
      }
    }
    if (changedRight) {
      if (!word) await accept(initial, 'show')
      const old = api.providerStats()
      result(old.returned > before.returned && old.confirmed === before.confirmed, 'suffix-offer')
      // Replace only the comment well to the right of the caret. No hide
      // or explicit refresh is allowed before the first commit attempt.
      const revision = doc.version
      const startOfComment = baseline.length - 'before'.length
      const comment = new v.Range(doc.positionAt(startOfComment), doc.positionAt(baseline.length))
      baseline = baseline.slice(0, startOfComment) + 'after'
      check(await editor.edit(edit => edit.replace(comment, 'after')), 'suffix-edit')
      check(await waitFor(() => doc.version !== revision && doc.getText() === baseline, 2000), 'suffix-edit')
      check(ready(), 'selection')
      counts.suffixEdits++
      const revised = doc.version
      counts.commits++
      await v.commands.executeCommand('editor.action.inlineSuggest.commit')
      if (await waitFor(() => doc.version !== revised, 600)) {
        // A fast replacement is valid, but an old completion is never repaired.
        result(doc.getText() === tsuguExpected, 'suffix-stale')
      } else {
        check(ready(), 'selection')
        result(doc.getText() === baseline && api.providerStats().confirmed === old.confirmed, 'suffix-stale')
        await accept(baseline, 'commit')
      }
      result(api.providerStats().returned > old.returned, 'suffix-refresh')
    } else if (race) {
      result(await accept(initial, 'show'), 'peer-offer')
      result(counts.peerWins === 0 && api.providerStats().confirmed === before.confirmed, 'peer-count')
      counts.commits++
      await v.commands.executeCommand('editor.action.inlineSuggest.commit')
      result(await waitFor(() => doc.version !== original, 1500), 'unchanged')
    } else await accept(baseline, 'commit')
    if (word) result(api.providerStats().returned > beforeWord, 'word-refresh')
    const peerWon = race && doc.getText() === start + peerText
    const expected = peerWon ? start + peerText : tsuguExpected
    if (positive && !peerWon && doc.getText() === expected) counts.accepted++
    check(active(), 'focus')
    const actual = doc.getText()
    if (positive && actual !== expected) {
      const body = actual.slice(prefix.length, suffix.length ? -suffix.length : undefined)
      result(false, actual === baseline ? 'unchanged' :
        actual.replace(/\s/g, '') === expected.replace(/\s/g, '') ? 'whitespace' :
        !actual.endsWith(suffix) ? 'omitted-suffix' :
        body && actual.length < expected.length && expected.startsWith(prefix + body) ? 'partial' : 'unexpected')
    }
    if (race) {
      result(await waitFor(() => counts.peerWins + api.providerStats().confirmed > before.confirmed, 1500), 'peer-count')
    } else if (positive) {
      result(await waitFor(() => api.providerStats().confirmed === before.confirmed + 1, 1500), 'acceptance')
    } else {
      const after = api.providerStats()
      check(after.confirmed === before.confirmed && after.returned === before.returned, 'exclusion')
    }
    if (history) {
      // Undo/redo edits text. Neither command may count as another acceptance.
      await historyStep('undo', initial, before.confirmed + 1)
      await historyStep('redo', expected, before.confirmed + 1)
    }
    if (peers) check(counts.peers > priorPeers, 'peer-start')
    if (symbol) result(counts.symbols > priorSymbols, 'symbol-start')
    if (!positive) check(actual === initial, 'exclusion')
    if (positive) {
      check(doc.version !== original && await doc.save(), 'save')
    } else {
      check(doc.version === original && !doc.isDirty, 'exclusion')
    }
    check(fs.readFileSync(file, 'utf8') === (positive ? expected : initial), 'disk')
    check(active(), 'focus')
    await v.commands.executeCommand('workbench.action.closeActiveEditor')
    if (history) check(api.providerStats().confirmed === before.confirmed + 1, 'history-count')
    if (race) {
      check(counts.peerWins === Number(peerWon) &&
        api.providerStats().confirmed === before.confirmed + Number(!peerWon), 'peer-count')
    }
    milestone(label)
  }
  try {
    await scenario('example.rs', true, 'committed')
    await scenario('.env', false, 'excluded')
    await scenario('second.rs', true, 'reactivated')
    if (fim) await scenario('partial.rs', true, 'continued')
    else {
      for (const [file, label] of [['symbols.rs', 'symbols'], ['right.rs', 'revised'],
        ['word-right.rs', 'word-revised'], ['race.rs', 'race'], ['history.rs', 'history']]) {
        const mark = observers.length
        try {
          await scenario(file, true, label, true)
        } catch (error) {
          if (!(error instanceof CaseFailure)) throw error
          failures++
        } finally {
          for (const listener of observers.splice(mark)) listener.dispose()
        }
      }
      if (failures) throw Error('independent fixture assertions failed')
    }
  } finally {
    for (const listener of observers) listener.dispose()
    snapshot()
  }
}
