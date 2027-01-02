// TSUGU_MODEL=<pinned Qwen GGUF> TSUGU_FIM_TEST=1 node --test tests/fim.js
// Build the extension and release tsugud first. Only the VS Code API and
// socket transport are simulated. The client still frames and times replies.
const test = require('node:test')
const assert = require('node:assert/strict')
const {spawn, spawnSync} = require('node:child_process')
const {createHash} = require('node:crypto')
const {EventEmitter, once} = require('node:events')
const fs = require('node:fs')
const Module = require('node:module')
const os = require('node:os')
const path = require('node:path')
const {setTimeout: delay} = require('node:timers/promises')

const arithmetic = [
  {language: 'typescript', fileName: 'square.ts', prefix: 'function square(x: number): number {\n    return ',
    suffix: ';\n}\n', expected: 'x * x'},
  {language: 'python', fileName: 'add.py', prefix: 'def add(a: int, b: int) -> int:\n    return (',
    suffix: ')\n', expected: 'a + b'},
  {language: 'python', fileName: 'line.py', prefix: 'def add(a: int, b: int) -> int:\n    return ',
    suffix: '\n', expected: 'a + b', partial: 'a'}
]

const repeatedRight = [
  {language: 'typescript', fileName: 'echo.ts', prefix: 'function echo(address: string): string {\n    return addre',
    suffix: 's;\n}\n', expected: 's', symbol: 'address'},
  {language: 'python', fileName: 'echo.py', prefix: 'def echo(success: bool):\n    return succe',
    suffix: 's\n', expected: 's', symbol: 'success'},
  {language: 'typescript', fileName: 'nested.ts',
    prefix: 'function pick(x: number): number {\n    if (x) {\n        return ((x));\n    }\n    return ((x',
    suffix: ');\n}\n', expected: ')'},
  {language: 'typescript', fileName: 'word.ts',
    prefix: 'function pick(input: number): number {\n    if (input) {\n        return ((input));\n    }\n    return ((inpu',
    suffix: ');\n}\n', expected: 't)', partial: 't'},
  {language: 'javascript', fileName: 'word.js',
    prefix: 'function pick(input = 0) {\n    if (input) {\n        return ((input));\n    }\n    return ((inpu',
    suffix: ');\n}\n', expected: 't)', partial: 't'},
  {language: 'python', fileName: 'nested.py', prefix: 'def pick(x):\n    if x:\n        return ((x))\n    return ((x',
    suffix: ')\n', expected: ')'}
]

// Check the actual insertion, even when it differs from the reference.
// Limit TypeScript to this in-memory arithmetic function. No imports,
// project configuration, emitted output or execution of generated code.
function checkSource({language, fileName, prefix, suffix, expected}, answer) {
  const exact = answer === expected
  const source = prefix + answer + suffix
  let valid
  if (language === 'typescript' || language === 'javascript') {
    const ts = require('typescript')
    const options = {target: ts.ScriptTarget.ES2022, noEmit: true, noLib: true,
      allowJs: true, checkJs: true, noResolve: true, strict: true, types: []}
    const file = ts.createSourceFile(fileName, source, options.target)
    const host = {...ts.createCompilerHost(options),
      getSourceFile: name => name === fileName ? file : undefined,
      readFile: name => name === fileName ? source : undefined,
      fileExists: name => name === fileName}
    const program = ts.createProgram([fileName], options, host)
    valid = !program.getSyntacticDiagnostics(file).length && !program.getSemanticDiagnostics(file).length
  } else {
    assert.equal(language, 'python')
    // Compile only. The code object is discarded without evaluating it.
    const result = spawnSync('python3', ['-I', '-B', '-S', '-c',
      'import sys; compile(sys.stdin.buffer.read().decode("utf-8"), "<fixture>", "exec")'],
    {input: source, stdio: ['pipe', 'ignore', 'ignore'], timeout: 3000})
    assert.ok(!result.error && result.signal === null, 'Python compiler unavailable')
    valid = result.status === 0
  }
  return {exact, valid}
}

test('source checks distinguish a wrong expression from invalid source without executing it', () => {
  for (const row of arithmetic) {
    assert.deepEqual(checkSource(row, row.expected), {exact: true, valid: true})
    const other = row.language === 'typescript' ? 'x + x' : 'a - b'
    assert.deepEqual(checkSource(row, other), {exact: false, valid: true})
    assert.deepEqual(checkSource(row, '1 +'), {exact: false, valid: false})
  }
  assert.deepEqual(checkSource(arithmetic[0], '"string"'), {exact: false, valid: false})
})

test('missing and extra closing delimiters both fail the source checks', () => {
  for (const row of repeatedRight.filter(r => r.expected === ')')) {
    for (const answer of ['', '))']) assert.deepEqual(checkSource(row, answer), {exact: false, valid: false})
    assert.deepEqual(checkSource(row, ')'), {exact: true, valid: true})
  }
})

test('word acceptance must still complete the outer delimiter in TS and JS', () => {
  for (const row of repeatedRight.filter(r => r.partial)) {
    assert.deepEqual(checkSource(row, row.partial), {exact: false, valid: false})
    assert.deepEqual(checkSource(row, row.expected), {exact: true, valid: true})
    assert.deepEqual(checkSource(row, row.expected + ')'), {exact: false, valid: false})
  }
})

test('Qwen FIM in separate typed-prefix and whole-hole provider scopes',
  {skip: process.env.TSUGU_FIM_TEST !== '1', timeout: 75000}, async t => {
    const model = process.env.TSUGU_MODEL
    assert.ok(model && fs.existsSync(model), 'missing Qwen fixture')
    const hash = createHash('sha256')
    for await (const data of fs.createReadStream(model)) hash.update(data)
    assert.ok(hash.digest('hex') === '1d9614638d18024d0fbb36575a15f1302a3adf044df10345688ec4f6e1c4ff32',
      'expected the public Qwen fixture')
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'tg-'))
    const binary = path.resolve(__dirname, '../../../target/release/tsugud')
    const child = spawn(binary, ['--stdio'], {
      env: {TSUGU_HOME: home, TSUGU_MODEL: model, TSUGU_COMPLETION_MS: '4500',
        TSUGU_PREPARE_MIB: '384', RAYON_NUM_THREADS: '4',
        TSUGU_BACKEND: process.platform === 'darwin' ? 'accelerate' : 'cpu'},
      stdio: ['pipe', 'pipe', 'ignore']
    })
    t.after(async () => {
      if (child.pid && child.exitCode === null && !child.signalCode) {
        const exit = once(child, 'exit')
        child.kill()
        await exit
      }
      fs.rmSync(home, {force: true, recursive: true})
    })
    await once(child, 'spawn')
    const sent = []
    let framed = false, sentAt = 0
    function createConnection() {
      const socket = new EventEmitter()
      const reply = chunk => {
        if (chunk.includes(10)) framed = true
        socket.emit('data', chunk)
      }
      socket.write = frame => {
        framed = false
        const data = JSON.parse(frame)
        if (data.op === 'complete' || data.scope.startsWith('editor.')) sent.push(data)
        child.stdout.on('data', reply)
        sentAt = performance.now()
        child.stdin.write(frame)
      }
      socket.destroy = () => child.stdout.off('data', reply)
      queueMicrotask(() => socket.emit('connect'))
      return socket
    }
    const on = () => ({dispose() {}})
    const commands = {}
    let provider, edited
    const config = {enabled: true, timeoutMs: 5000}
    const v = {
      EndOfLine: {LF: 1, CRLF: 2},
      InlineCompletionTriggerKind: {Invoke: 0, Automatic: 1},
      workspace: {isTrusted: true, getConfiguration: () => ({get: k => config[k]}),
        onDidChangeConfiguration: on, onDidOpenTextDocument: on, onDidCloseTextDocument: on,
        onDidChangeTextDocument(fn) { edited = fn; return on() }, onDidChangeWorkspaceFolders: on},
      window: {state: {focused: true}, onDidChangeWindowState: on, onDidChangeActiveTextEditor: on,
        onDidChangeTextEditorSelection: on, showInformationMessage: msg => msg},
      languages: {registerInlineCompletionItemProvider: (_, p) => { provider = p }},
      commands: {registerCommand: (id, fn) => { commands[id] = fn }},
      Range: class { constructor(start, end) { Object.assign(this, {start, end}) } },
      InlineCompletionItem: class {
        constructor(insertText, range, command) { Object.assign(this, {insertText, range, command}) }
      }
    }
    const load = Module._load
    let client
    try {
      Module._load = function (name, ...args) {
        if (name === 'vscode') return v
        if (name === 'node:net') return {createConnection}
        return load.call(this, name, ...args)
      }
      client = require('../out/client')
      require('../out/extension').activate({subscriptions: []})
    } finally { Module._load = load }
    const start = 'fn add(a: i32, b: i32) -> i32 {\n    '
    const suffix = '\n}\n'
    const call = op => client.request({op, scope: 'preflight', language: 'rust',
      prefix: start, suffix, symbols: ''}, new AbortController().signal, 6000)
    const loading = performance.now()
    const deadline = loading + 45000
    while (!JSON.parse(await call('status')).completion) {
      assert.ok(performance.now() < deadline, 'model load timed out')
      await delay(50)
    }
    t.diagnostic(`Model ready after ${Math.round(performance.now() - loading)} ms`)
    // Keep these previews distinct from cold FIM inference. Each request
    // gets a new document scope and travels through the real client framing.
    const cases = [
      ['rust', 'fn main() {\n    println!("ready");\n    print', ');\n}\n', 'ln!("ready"'],
      ['python', 'def show(x):\n    print(render(x))\n    print(ren', '))\n', 'der(x'],
      ['text', '本日の会議です。\n本日の会', '。準備中です。', '議です'],
      ['text', 'Reviewed the changes.\nReview', '. Next.', 'ed the changes']
    ]
    const times = []
    for (let i = 0; i < 20; i++) {
      const [language, prefix, suffix, expected] = cases[i % cases.length]
      const begin = performance.now()
      const result = await client.request({op: 'preview', scope: 'line-' + i, language,
        prefix, suffix}, new AbortController().signal, 6000)
      times.push(performance.now() - begin)
      assert.ok(result === expected, 'unexpected repeated-line preview')
    }
    times.sort((a, b) => a - b)
    t.diagnostic(`Repeated-line stdio n=20 p95=${times[18].toFixed(3)} ms`)
    assert.ok(await client.request({op: 'preview', scope: 'symbol', language: 'rust',
      prefix: 'let output = task.rend', suffix: '_state();', symbols: 'render_state render_scene'},
    new AbortController().signal, 6000) === 'er', 'unexpected identifier preview')

    assert.ok(await client.request({op: 'preview', scope: 'declaration', language: 'rust',
      prefix: 'impl Job { fn render_state(&self) {} }\nfn run(j: Job) { j.rend', suffix: '_state(); }'},
    new AbortController().signal, 6000) === 'er', 'unexpected identifier preview')

    // Keep prompts, replies, paths and document IDs out of diagnostics.
    // A second request can distinguish an interrupted decode from a stable
    // wrong answer. A successful retry never rescues the first assertion.
    async function diagnose(stage, expected, text, begin, timeout) {
      const elapsed = Math.round(performance.now() - begin)
      const kind = !framed ? 'no-frame' : !text ? 'empty' : text === expected ? 'exact'
        : expected.startsWith(text) ? 'partial' : 'mismatch'
      t.diagnostic(`FIM ${stage} ${kind} units=${text.length}/${expected.length} time=${elapsed} ms`)
      // A late frame on the shared stdio pipe could masquerade as a retry.
      if (!framed || text === expected) return
      const retry = performance.now()
      const again = await client.request(sent.at(-1), new AbortController().signal, timeout)
      t.diagnostic(`FIM ${stage} retry framed=${framed} exact=${again === expected} same=${again === text} ` +
        `units=${again.length} time=${Math.round(performance.now() - retry)} ms`)
    }

    const preflight = performance.now()
    const reply = await call('complete')
    await diagnose('preflight', 'a + b', reply, preflight, 6000)
    assert.ok(reply === 'a + b', 'preflight completion failed')

    async function scenario(fileName, prefix, eol = v.EndOfLine.LF, duplicate = false) {
      const render = text => eol === v.EndOfLine.CRLF ? text.replaceAll('\n', '\r\n') : text
      const initial = render(prefix + suffix)
      const positionAt = offset => ({offset, isEqual: p => p.offset === offset})
      const pos = positionAt(render(prefix).length)
      const doc = {fileName, eol, languageId: 'rust', version: 1, positionAt,
        uri: {scheme: 'file', toString: () => fileName}, offsetAt: p => p.offset,
        getText: range => initial.slice(range.start.offset, range.end.offset)}
      v.window.activeTextEditor = {document: doc, selection: {isEmpty: true, active: pos}, selections: [{}]}
      const before = sent.length
      const begin = performance.now()
      const request = () => provider.provideInlineCompletionItems(doc, pos,
        {triggerKind: duplicate ? v.InlineCompletionTriggerKind.Automatic : v.InlineCompletionTriggerKind.Invoke},
        {isCancellationRequested: false, onCancellationRequested: on})
      const first = request()
      if (duplicate) {
        // The stdio bridge connects on a microtask. Hand off after the
        // frame was sent, before the event loop can deliver its reply.
        await Promise.resolve()
        assert.equal(sent.length, before + 1)
      }
      const items = await (duplicate ? request() : first)
      if (duplicate) assert.deepEqual(await first, [])
      if (fileName === '.env') {
        assert.equal(sent.length, before)
        assert.equal(items.length, 0)
        return
      }
      assert.equal(sent.length, before + 1)
      const payload = sent.at(-1)
      assert.ok(payload.prefix === prefix && payload.suffix === suffix && payload.symbols === '')
      assert.ok(/^editor\.[0-9a-f-]{36}$/.test(payload.scope))
      const typed = prefix !== start
      await diagnose(duplicate ? 'handoff' : typed ? 'typed' : 'whole', typed ? ' + b' : 'a + b',
        items[0]?.insertText ?? '', begin, config.timeoutMs)
      assert.equal(items.length, 1)
      const [{range, insertText, command}] = items
      assert.ok(range.start.offset === pos.offset && range.end.offset === pos.offset, 'wrong insertion range')
      const result = initial.slice(0, range.start.offset) + insertText + initial.slice(range.end.offset)
      assert.ok(result === render(start + 'a + b' + suffix), 'unexpected FIM insertion')
      commands[command.command](...command.arguments)
    }
    await scenario('example.rs', start + 'a', v.EndOfLine.CRLF)
    await scenario('.env', start + 'a')
    await scenario('second.rs', start)
    assert.equal(new Set(sent.map(r => r.scope)).size, 3)
    assert.match(commands['tsugu.stats'](), /2\/2/)

    // Reopen the same hole in the live second document. Simulate accepting
    // only the first word, then ask for an automatic preview at the new caret.
    // Partial insertion alone must not count as a full acceptance.
    const editor = v.window.activeTextEditor
    const doc = editor.document
    const scope = sent.at(-1).scope
    const offer = triggerKind => provider.provideInlineCompletionItems(doc, editor.selection.active,
      {triggerKind}, {isCancellationRequested: false, onCancellationRequested: on})
    const wordTimes = []
    config.fastPreview = true
    async function wordTrial(i, symbols = '') {
      if (i) {
        // Undo the partial edit between rounds. The command above records
        // acceptance but the mock editor never inserts the remainder.
        doc.version++
        doc.getText = range => (start + suffix).slice(range.start.offset, range.end.offset)
        editor.selection.active = doc.positionAt(start.length)
        edited({document: doc, contentChanges: [{rangeOffset: start.length, rangeLength: 1, text: ''}]})
      }
      const previous = sent.length
      const started = performance.now()
      const [whole] = await offer(v.InlineCompletionTriggerKind.Invoke)
      assert.equal(sent.length, previous + 1)
      assert.ok(sent.at(-1).scope === scope && sent.at(-1).symbols === symbols)
      if (symbols || whole?.insertText !== 'a + b') {
        await diagnose(symbols ? 'symbol-hole' : 'repeat', 'a + b', whole?.insertText ?? '', started, config.timeoutMs)
      }
      assert.ok(whole?.insertText === 'a + b', 'unexpected repeated completion')
      const accepted = whole.insertText.slice(0, 1)
      const prefix = start + accepted
      const text = prefix + suffix
      doc.version++
      doc.getText = range => text.slice(range.start.offset, range.end.offset)
      editor.selection.active = doc.positionAt(prefix.length)
      const begin = performance.now()
      edited({document: doc, contentChanges: [{rangeOffset: start.length, rangeLength: 0, text: accepted}]})
      const [rest] = await offer(v.InlineCompletionTriggerKind.Automatic)
      if (!symbols) wordTimes.push(performance.now() - begin)
      assert.equal(sent.length, previous + 2)
      const last = sent.at(-1)
      assert.ok(last.op === 'preview' && last.scope === scope && last.prefix === prefix && last.suffix === suffix)
      assert.ok(last.symbols === symbols, 'symbol context changed after the partial edit')
      if (!i || symbols || rest?.insertText !== ' + b') {
        await diagnose(symbols ? 'reordered-symbols' : 'after-word', ' + b', rest?.insertText ?? '', begin, config.timeoutMs)
      }
      assert.ok(rest?.range.start.offset === prefix.length && rest.range.end.offset === prefix.length)
      assert.ok(prefix + rest.insertText + suffix === start + 'a + b' + suffix, 'unexpected word continuation')
      assert.ok(commands['tsugu.stats']().startsWith(`Tsugu: ${2 + i}/${4 + i * 2} `))
      commands[rest.command.command](...rest.command.arguments)
      assert.ok(commands['tsugu.stats']().startsWith(`Tsugu: ${3 + i}/${4 + i * 2} `))
    }
    for (let i = 0; i < 20; i++) await wordTrial(i)
    wordTimes.sort((a, b) => a - b)
    t.diagnostic(`Warm word continuation stdio n=20 p50=${wordTimes[9].toFixed(3)} p95=${wordTimes[18].toFixed(3)} ms`)

    // Check duplicate parameter hints and a separate symbol-enriched
    // prompt. Reverse each list after accepting a word. The canonical
    // wire key must still match, even if the model omits redundant names.
    config.symbols = true
    for (const [round, names] of [[20, ['a', 'b']], [21, ['a', 'add', 'b']]]) {
      let lookups = 0
      v.commands.executeCommand = async () => (++lookups === 1 ? names : [...names].reverse()).map(name => ({name}))
      await wordTrial(round, names.join(' '))
      assert.equal(lookups, 2)
    }
    config.symbols = config.fastPreview = false
    const scopes = new Set(sent.map(request => request.scope))
    const results = []
    for (const row of [...arithmetic, ...repeatedRight]) {
      const {language, fileName, prefix, suffix, symbol} = row
      const preview = repeatedRight.includes(row)
      config.fastPreview = preview
      config.symbols = !!symbol
      if (symbol) v.commands.executeCommand = async () => [{name: symbol}]
      const source = prefix + suffix
      const fresh = {...doc, version: 1, languageId: language, fileName,
        uri: {scheme: 'file', toString: () => fileName},
        getText: range => source.slice(range.start.offset, range.end.offset)}
      editor.document = fresh
      const pos = fresh.positionAt(prefix.length)
      editor.selection.active = pos
      const count = sent.length
      const begin = performance.now()
      const triggerKind = preview ? v.InlineCompletionTriggerKind.Automatic : v.InlineCompletionTriggerKind.Invoke
      const items = await provider.provideInlineCompletionItems(fresh, pos,
        {triggerKind}, {isCancellationRequested: false, onCancellationRequested: on})
      const elapsed = Math.round(performance.now() - begin)
      assert.ok(framed && sent.length === count + 1, 'missing language completion frame')
      const payload = sent.at(-1)
      assert.ok(payload.op === (preview ? 'preview' : 'complete') && payload.language === language && payload.prefix === prefix &&
        payload.suffix === suffix && payload.symbols === (symbol || '') && payload.scope && !scopes.has(payload.scope))
      scopes.add(payload.scope)
      const item = items[0]
      const answer = item?.insertText ?? ''
      const {exact, valid} = checkSource(row, answer)
      t.diagnostic(`${preview ? 'Right-context preview' : 'FIM'} ${language} exact=${exact} source_valid=${valid} units=${answer.length} time=${elapsed} ms`)
      results.push({exact, valid, inserted: items.length === 1 &&
        item.range.start.isEqual(pos) && item.range.end.isEqual(pos)})
      if (row.partial && exact) {
        // The line ends at the first newline. Decoding beyond it can
        // exhaust the request budget and leave no full answer to replay.
        const next = prefix + row.partial
        fresh.version++
        fresh.getText = range => (next + suffix).slice(range.start.offset, range.end.offset)
        editor.selection.active = fresh.positionAt(next.length)
        edited({document: fresh, contentChanges: [{rangeOffset: prefix.length, rangeLength: 0, text: row.partial}]})
        config.fastPreview = true
        const start = performance.now()
        const [rest] = await provider.provideInlineCompletionItems(fresh, editor.selection.active,
          {triggerKind: v.InlineCompletionTriggerKind.Automatic}, {isCancellationRequested: false, onCancellationRequested: on})
        const last = sent.at(-1)
        assert.ok(sent.length === count + 2 && last.op === 'preview' && last.scope === payload.scope &&
          last.language === language && last.prefix === next && last.suffix === suffix)
        assert.ok(rest?.range.start.offset === next.length && rest.range.end.offset === next.length &&
          row.partial + rest.insertText === row.expected, 'unexpected line continuation')
        const accepted = () => Number(commands['tsugu.stats']().match(/Tsugu: (\d+)/)[1])
        const prior = accepted()
        commands[rest.command.command](...rest.command.arguments)
        commands[rest.command.command](...rest.command.arguments)
        assert.equal(accepted(), prior + 1)
        t.diagnostic(`${preview ? 'Right-context preview' : 'FIM'} ${language} after-word exact=true time=${Math.round(performance.now() - start)} ms`)
        config.fastPreview = false
      }
    }
    assert.ok(results.every(row => row.inserted), 'missing or misplaced language completion')
    assert.ok(results.every(row => row.valid), 'invalid completed source')
    assert.ok(results.every(row => row.exact), 'unexpected language completion')
    config.symbols = config.fastPreview = false
    // A cancelled decode leaves nothing to replay. Use a new scope per
    // accepted operand so every continuation must be generated from scratch.
    for (const row of [...arithmetic, {
      language: 'javascript', fileName: 'sum.js',
      prefix: 'function add(a = 0, b = 0) {\n    return ', suffix: ';\n}\n', expected: 'a + b'
    }]) {
      const partial = row.expected[0]
      const answer = await client.request({op: 'preview', scope: 'cold.' + row.fileName,
        language: row.language, prefix: row.prefix + partial, suffix: row.suffix, symbols: ''},
        new AbortController().signal, config.timeoutMs)
      const {exact, valid} = checkSource(row, partial + answer)
      t.diagnostic(`FIM cold after-word ${row.fileName} exact=${exact} source_valid=${valid}`)
      assert.ok(exact && valid, `invalid cold continuation for ${row.fileName}`)
    }
    await scenario('handoff.rs', start, v.EndOfLine.LF, true)
    v.window.activeTextEditor = editor
    if (process.env.TSUGU_FIM_BENCH !== '1') return

    // Model already loaded. Simulate a host coalescing typing for 65 ms.
    // Separate fresh documents from same-prefix and partial-answer reuse.
    const samples = {fresh: [], burst: [], replay: [], partial: [], parameter: []}
    function open(prefix, suffix) {
      let left = prefix.slice(0, -1)
      const fresh = {...doc, version: 1,
        getText: range => (left + suffix).slice(range.start.offset, range.end.offset)}
      editor.document = fresh
      editor.selection.active = fresh.positionAt(left.length)
      const request = triggerKind => provider.provideInlineCompletionItems(fresh, editor.selection.active,
        {triggerKind}, {isCancellationRequested: false, onCancellationRequested: on})
      function edit(remove, text) {
        const rangeOffset = left.length - remove
        left = left.slice(0, rangeOffset) + text
        editor.selection.active = fresh.positionAt(left.length)
        fresh.version++
        edited({document: fresh, contentChanges: [{rangeOffset, rangeLength: remove, text}]})
      }
      async function measure(stage, event, expected) {
        const count = sent.length
        const trigger = performance.now()
        const [item] = await request(v.InlineCompletionTriggerKind.Automatic)
        const finish = performance.now()
        assert.equal(sent.length, count + 1)
        assert.ok(item?.insertText === expected, 'unexpected ' + stage + ' reply')
        samples[stage].push([trigger - event, sentAt - trigger, finish - event])
      }
      return {edit, request, measure}
    }
    for (let i = 0; i < 3; i++) {
      const {edit, request, measure} = open(start, suffix)
      let current
      for (let j = 0; j < 9; j++) {
        if (j) edit(2, '')
        const count = sent.length
        const prior = request(v.InlineCompletionTriggerKind.Invoke)
        const changed = performance.now()
        edit(0, ' ')
        assert.equal((await prior).length, 0)
        assert.equal(sent.length, count, 'obsolete prompt reached the daemon')
        // Trigger one replay immediately to include the full burst delay.
        const stage = j === 0 ? 'fresh' : j === 1 ? 'burst' : 'replay'
        if (stage !== 'burst') await delay(65)
        await measure(stage, changed, 'a + b')
        if (!j) {
          current = sent.at(-1).scope
          assert.ok(current && !scopes.has(current))
          scopes.add(current)
        }
        assert.ok(sent.at(-1).scope === current)
        const partial = performance.now()
        edit(0, 'a')
        await measure('partial', partial, ' + b')
        assert.ok(sent.at(-1).scope === current)
      }
    }
    // Keep local previews from a model-loaded daemon separate from
    // model decoding. No prior completed prompt has the same scope.
    config.fastPreview = true
    const parameters = [
      ['fn display(render_state: i32) -> i32 {\n    rend', '_state\n}', 'er'],
      ['fn process(request_bytes: usize) {\n    consume(requ', ');\n}', 'est_bytes'],
      ['fn add(first_value: i32, second_value: i32) -> i32 {\n    first_value + seco', '_value\n}', 'nd'],
      ['fn process(mut request_id: i32) -> i32 {\n    let copy = requ', '_id;\n    copy\n}', 'est']
    ]
    for (let i = 0; i < 12; i++) {
      const [prefix, end, expected] = parameters[i % parameters.length]
      const {edit, request, measure} = open(prefix, end)
      const count = sent.length
      const prior = request(v.InlineCompletionTriggerKind.Automatic)
      const changed = performance.now()
      edit(0, prefix.at(-1))
      assert.deepEqual(await prior, [])
      assert.equal(sent.length, count)
      await measure('parameter', changed, expected)
      const payload = sent.at(-1)
      assert.ok(payload.op === 'preview' && payload.prefix === prefix && payload.suffix === end &&
        payload.scope && !scopes.has(payload.scope))
      scopes.add(payload.scope)
    }
    for (const [stage, rows] of Object.entries(samples)) {
      const metrics = ['host', 'dispatch', 'total'].map((name, i) => {
        const values = rows.map(row => row[i]).sort((a, b) => a - b)
        const percentile = p => values[Math.ceil(p * rows.length) - 1].toFixed(3)
        return `${name} p50=${percentile(.5)} p95=${percentile(.95)}`
      })
      t.diagnostic(`FIM ${stage} stdio n=${rows.length} ${metrics.join(' ')} ms`)
    }
  })
