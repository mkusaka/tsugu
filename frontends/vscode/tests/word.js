// Exercise the hosted fixture's assertions offline. No editor or live profile.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const test = require('node:test')
const vm = require('node:vm')
const source = fs.readFileSync(path.join(__dirname, '../../../tests/desktop/extension.cjs'), 'utf8')

async function trial(fault) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'tg-word-'))
  const stats = {returned: 0, confirmed: 0, provider_ms: 0}
  const api = {providerStats: () => ({...stats})}
  let now = 0, counts, value, file, doc
  const on = () => ({dispose() {}})
  const positionAt = offset => ({offset, isEqual: other => offset === other.offset})
  class Selection {
    constructor(active) { Object.assign(this, {active, isEmpty: true}) }
  }
  const editor = {selections: [{}]}
  const insert = text => {
    value += text
    doc.version++
    editor.selection = new Selection(positionAt(value.length))
  }
  const vscode = {
    extensions: {getExtension: () => ({isActive: true, activate: async () => api})},
    Uri: {file: name => name}, Selection,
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
      async executeCommand(name) {
        if (file === '.env') return
        if (name.endsWith('.trigger')) {
          if (file === 'example.rs') counts.peers++
          if (!(['cached','automatic'].includes(fault) && value.endsWith('counter'))) stats.returned++
        } else if (name.endsWith('.acceptNextWord')) {
          if (fault === 'missing') return
          insert(fault === 'whole' ? 'ter = 42;' : 'ter')
          if (fault === 'automatic') stats.returned++
          if (fault === 'premature') stats.confirmed++
          if (fault === 'caret') editor.selection = new Selection(positionAt(0))
        } else if (name.endsWith('.commit')) {
          insert(value.endsWith('counter') ? ' = 42;' : 'ter = 42;')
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
    assert.equal(counts.words, 1)
    assert.equal(counts.accepted, 2)
    assert.equal(stats.confirmed, 2)
    assert.equal(stats.returned, 3)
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
