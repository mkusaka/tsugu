import * as v from 'vscode'
import {randomUUID} from 'node:crypto'
import {allowed,context,request} from './client'

const identifier=(name:string)=>typeof name==='string'&&/^[a-zA-Z_$][a-zA-Z0-9_$]{0,63}$/.test(name)

async function related(doc:v.TextDocument,pos:v.Position,cancelled:()=>boolean):Promise<string[]> {
  const folder=v.workspace.getWorkspaceFolder(doc.uri)
  if(!folder)return []
  const found=await Promise.allSettled(['vscode.executeDefinitionProvider','vscode.executeTypeDefinitionProvider']
    .map(cmd=>v.commands.executeCommand<(v.Location|v.LocationLink)[]>(cmd,doc.uri,pos)))
  // A provider can finish after its race deadline or after focus changes.
  // Discard its locations before reading any other document.
  if(cancelled()||v.workspace.getWorkspaceFolder(doc.uri)!==folder)return []
  const names=new Set<string>()
  for(const result of found){
    if(result.status!=='fulfilled'||!result.value)continue
    for(const hit of result.value.slice(0,4)){
      const uri='targetUri' in hit?hit.targetUri:hit.uri
      const range='targetUri' in hit?(hit.targetSelectionRange??hit.targetRange):hit.range
      if(uri.scheme!=='file'||uri.authority||v.workspace.getWorkspaceFolder(uri)!==folder||!allowed(uri.fsPath))continue
      const open=v.workspace.textDocuments.find(d=>d.uri.toString()===uri.toString())
      if(!open||open.isClosed||!allowed(open.fileName))continue
      const word=open.getWordRangeAtPosition(range.start)
      if(word){
        const name=open.getText(word)
        if(identifier(name))names.add(name)
      }
    }
  }
  return Array.from(names)
}

export function activate(ctx:v.ExtensionContext) {
  // Keep only counts and outstanding IDs. An offered item may never be rendered.
  const offered=new Set<number>()
  let next=0, total=0, accepted=0, latency=0
  ctx.subscriptions.push(
    v.commands.registerCommand('tsugu.accepted',(id:number)=>{if(offered.delete(id))accepted++}),
    v.commands.registerCommand('tsugu.resetStats',()=>{offered.clear();total=accepted=latency=0}),
    v.commands.registerCommand('tsugu.stats',()=>v.window.showInformationMessage(
      `Tsugu: ${accepted}/${total} returned suggestions accepted. Mean request time ${Math.round(latency/Math.max(1,total))} ms.`))
  )
  // Reopening a file creates a new TextDocument and invalidates its model context.
  const scopes=new WeakMap<v.TextDocument,string>()
  let active:AbortController|undefined
  const stop=()=>active?.abort()
  ctx.subscriptions.push({dispose:stop},v.window.onDidChangeActiveTextEditor(stop),
    v.window.onDidChangeWindowState(stop),v.workspace.onDidChangeWorkspaceFolders(stop),
    v.window.onDidChangeTextEditorSelection(stop),v.workspace.onDidChangeConfiguration(stop),
    v.workspace.onDidChangeTextDocument(stop),
    v.languages.registerInlineCompletionItemProvider({scheme:'file'},{
      async provideInlineCompletionItems(doc,pos,info,token){
        stop()
        const config=v.workspace.getConfiguration('tsugu')
        const editor=v.window.activeTextEditor
        const eligible=()=>v.window.state.focused&&v.workspace.isTrusted&&!doc.isClosed&&
          doc.uri.scheme==='file'&&!doc.uri.authority&&allowed(doc.fileName)&&v.workspace.getConfiguration('tsugu').get('enabled')===true
        if(!eligible()||
           editor?.document!==doc||!editor.selection.isEmpty||editor.selections.length!==1||
           !editor.selection.active.isEqual(pos)||info.selectedCompletionInfo||token.isCancellationRequested)return []
        const generation=doc.version, language=doc.languageId, uri=doc.uri.toString()
        const controller=active=new AbortController()
        const cancelled=()=>token.isCancellationRequested||controller.signal.aborted||
          !eligible()||doc.languageId!==language||doc.uri.toString()!==uri||
          editor.document!==doc||!editor.selection.isEmpty||
          editor.selections.length!==1||doc.version!==generation||editor!==v.window.activeTextEditor||!editor.selection.active.isEqual(pos)
        const listener=token.onCancellationRequested(()=>controller.abort())
        try{
          await new Promise(r=>setTimeout(r,55))
          if(cancelled())return []
          const i=doc.offsetAt(pos)
          const bounds=context(doc.getText(new v.Range(doc.positionAt(Math.max(0,i-4096)),pos)),
            doc.getText(new v.Range(pos,doc.positionAt(i+1024))))
          if(!bounds.prefix.trim())return []
          let scope=scopes.get(doc)
          if(!scope){
            scope='editor.'+randomUUID()
            scopes.set(doc,scope)
          }
          let symbols=''
          if(config.get('symbols')){
            const names=await Promise.race([
              v.commands.executeCommand<v.DocumentSymbol[]>('vscode.executeDocumentSymbolProvider',doc.uri),
              new Promise<undefined>(r=>setTimeout(r,25))
            ])
            if(cancelled())return []
            symbols=names?.slice(0,32).map(s=>s.name).filter(identifier).join(' ').slice(0,512)??''
          }
          if(config.get('definitions')&&!cancelled()){
            let expired=false
            const deadline=performance.now()+25
            const names=await Promise.race([
              related(doc,pos,()=>expired||performance.now()>=deadline||cancelled()),
              new Promise<string[]>(r=>setTimeout(()=>{expired=true;r([])},25))
            ])
            symbols=[...names,symbols].join(' ').slice(0,512)
          }
          if(cancelled())return []
          const started=performance.now()
          const text=await request({op:'complete',language:doc.languageId,scope,...bounds,symbols},controller.signal,config.get<number>("timeoutMs",1100))
          if(cancelled()||!text||bounds.suffix.startsWith(text))return []
          const id=++next
          total++
          latency+=performance.now()-started
          offered.add(id)
          if(offered.size>128)offered.delete(offered.values().next().value!)
          return [new v.InlineCompletionItem(text,new v.Range(pos,pos),{
            title:'Count acceptance', command:'tsugu.accepted', arguments:[id]
          })]
        }catch{return []}finally{listener.dispose()}
      }
    }))
}
