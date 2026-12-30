import * as v from 'vscode'
import {randomUUID} from 'node:crypto'
import {allowed,context,request} from './client'

const identifier=(name:string)=>typeof name==='string'&&/^[a-zA-Z_$][a-zA-Z0-9_$]{0,63}$/.test(name)

interface Pending {
  editor:v.TextEditor
  controller:AbortController
  sources:WeakSet<v.TextDocument>
  changed:WeakSet<v.TextDocument>
}

async function related(doc:v.TextDocument,pos:v.Position,cmd:string,cancelled:()=>boolean,job:Pending):Promise<string[]> {
  const folder=v.workspace.getWorkspaceFolder(doc.uri)
  if(!folder)return []
  const found=await v.commands.executeCommand<(v.Location|v.LocationLink)[]>(cmd,doc.uri,pos)
  // A provider can finish after its race deadline or after focus changes.
  // Discard its locations before reading any other document.
  if(cancelled()||v.workspace.getWorkspaceFolder(doc.uri)!==folder)return []
  const names=new Set<string>()
  for(const hit of found?.slice(0,4)??[]){
    const uri='targetUri' in hit?hit.targetUri:hit.uri
    const range='targetUri' in hit?(hit.targetSelectionRange??hit.targetRange):hit.range
    if(uri.scheme!=='file'||uri.authority||v.workspace.getWorkspaceFolder(uri)!==folder||!allowed(uri.fsPath))continue
    const open=v.workspace.textDocuments.find(d=>d.uri.toString()===uri.toString())
    // A location may refer to a previous version of the related document.
    if(!open||open.isClosed||!allowed(open.fileName)||job.changed.has(open))continue
    const word=open.getWordRangeAtPosition(range.start)
    if(word){
      const name=open.getText(word)
      if(identifier(name)){
        job.sources.add(open)
        names.add(name)
      }
    }
  }
  return Array.from(names)
}

export function activate(ctx:v.ExtensionContext) {
  // Keep only counts and outstanding IDs. An offered item may never be rendered.
  const offered=new Set<number>()
  // One millisecond bins, bounded independently of document count.
  const timings=new Uint32Array(12001)
  function percentile(fraction:number){
    if(total===0)return 'n/a'
    let left=Math.ceil(fraction*total)
    for(let i=0;i<timings.length-1;i++){
      left-=timings[i]
      if(left<=0)return i+' ms'
    }
    return '≥12000 ms'
  }
  let next=0, total=0, accepted=0, latency=0
  ctx.subscriptions.push(
    v.commands.registerCommand('tsugu.accepted',(id:number)=>{if(offered.delete(id))accepted++}),
    v.commands.registerCommand('tsugu.resetStats',()=>{offered.clear();timings.fill(0);total=accepted=latency=0}),
    v.commands.registerCommand('tsugu.stats',()=>v.window.showInformationMessage(
      `Tsugu: ${accepted}/${total} returned suggestions accepted. Mean provider time ${Math.round(latency/Math.max(1,total))} ms, p50 ${percentile(.5)}, p95 ${percentile(.95)}, p99 ${percentile(.99)}.`))
  )
  // Reopening a file creates a new TextDocument and invalidates its model context.
  const scopes=new WeakMap<v.TextDocument,string>()
  let active:Pending|undefined
  let lastTrigger=-Infinity
  const stop=()=>active?.controller.abort()
  ctx.subscriptions.push({dispose:stop},v.window.onDidChangeActiveTextEditor(stop),
    v.window.onDidChangeWindowState(state=>{if(!state.focused)stop()}),
    v.workspace.onDidChangeWorkspaceFolders(stop),
    v.window.onDidChangeTextEditorSelection(e=>{if(e.textEditor===active?.editor)stop()}),
    v.workspace.onDidChangeConfiguration(e=>{if(e.affectsConfiguration('tsugu'))stop()}),
    v.workspace.onDidCloseTextDocument(doc=>{
      scopes.delete(doc)
      if(active?.sources.has(doc))stop()
    }),
    // A location from an earlier lookup cannot identify a newly opened
    // document, even when it reuses the same URI.
    v.workspace.onDidOpenTextDocument(doc=>{active?.changed.add(doc)}),
    v.workspace.onDidChangeTextDocument(e=>{
      // Saving can clear the dirty flag without changing the text.
      if(!active||e.contentChanges.length===0)return
      if(active.sources.has(e.document))stop()
      else active.changed.add(e.document)
    }),
    v.languages.registerInlineCompletionItemProvider({scheme:'file'},{
      async provideInlineCompletionItems(doc,pos,info,token){
        const config=v.workspace.getConfiguration('tsugu')
        const editor=v.window.activeTextEditor
        const eligible=()=>v.window.state.focused&&v.workspace.isTrusted&&!doc.isClosed&&
          doc.uri.scheme==='file'&&!doc.uri.authority&&allowed(doc.fileName)&&v.workspace.getConfiguration('tsugu').get('enabled')===true
        if(!eligible()||
           editor?.document!==doc||!editor.selection.isEmpty||editor.selections.length!==1||
           !editor.selection.active.isEqual(pos)||token.isCancellationRequested)return []
        // A queued call for an old document, caret or cancelled token must
        // not abort the current editor's follow-up after a partial acceptance.
        stop()
        if(info.selectedCompletionInfo)return []
        const generation=doc.version, language=doc.languageId, uri=doc.uri.toString()
        const controller=new AbortController()
        const job:Pending={editor,controller,sources:new WeakSet([doc]),changed:new WeakSet()}
        active=job
        const cancelled=()=>token.isCancellationRequested||controller.signal.aborted||
          !eligible()||doc.languageId!==language||doc.uri.toString()!==uri||
          editor.document!==doc||!editor.selection.isEmpty||
          editor.selections.length!==1||doc.version!==generation||editor!==v.window.activeTextEditor||!editor.selection.active.isEqual(pos)
        const listener=token.onCancellationRequested(()=>controller.abort())
        try{
          // Only coalesce bursts. An explicit invocation or the first
          // request after a pause can enter the daemon immediately.
          const started=performance.now()
          const burst=started-lastTrigger<150
          lastTrigger=started
          if(burst&&info.triggerKind!==v.InlineCompletionTriggerKind.Invoke){
            await new Promise<void>(resolve=>{
              const finish=()=>{
                clearTimeout(timer)
                controller.signal.removeEventListener('abort',finish)
                resolve()
              }
              const timer=setTimeout(finish,55)
              controller.signal.addEventListener('abort',finish,{once:true})
              if(controller.signal.aborted)finish()
            })
          }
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
          // Opt-in language providers share one deadline. A failed or slow
          // provider must not suppress the other provider or plain FIM.
          const local=config.get<boolean>('symbols')
          const definitions=config.get<boolean>('definitions')
          let symbols=''
          if(local||definitions){
            const deadline=performance.now()+25
            const expired=()=>performance.now()>=deadline||cancelled()
            let names:string[]=[]
            const refs:string[][]=[[],[]]
            const collect=async()=>{
              if(!local||expired())return
              const hits=await v.commands.executeCommand<v.DocumentSymbol[]>('vscode.executeDocumentSymbolProvider',doc.uri)
              if(!expired())names=hits?.slice(0,32).map(s=>s.name).filter(identifier)??[]
            }
            const resolveRelated=async(cmd:string,index:number)=>{
              if(!definitions||expired())return
              const hits=await related(doc,pos,cmd,expired,job)
              if(!expired())refs[index]=hits
            }
            const providers=['vscode.executeDefinitionProvider','vscode.executeTypeDefinitionProvider']
            const pending=Promise.allSettled([collect(),...providers.map(resolveRelated)])
            let timer:ReturnType<typeof setTimeout>|undefined
            try{
              await Promise.race([pending,new Promise<void>(done=>{timer=setTimeout(done,25)})])
            }finally{clearTimeout(timer)}
            symbols=[...new Set([...refs.flat(),...names])].join(' ').slice(0,512)
          }
          if(cancelled())return []
          const preview=info.triggerKind===v.InlineCompletionTriggerKind.Automatic&&config.get('fastPreview')===true
          const text=await request({op:preview?'preview':'complete',language:doc.languageId,scope,...bounds,symbols},controller.signal,config.get<number>("timeoutMs",1100))
          if(cancelled()||!text||bounds.suffix.startsWith(text))return []
          const id=++next
          total++
          const elapsed=performance.now()-started
          timings[Math.min(timings.length-1,Math.ceil(elapsed))]++
          latency+=elapsed
          offered.add(id)
          if(offered.size>128)offered.delete(offered.values().next().value!)
          return [new v.InlineCompletionItem(text,new v.Range(pos,pos),{
            title:'Count acceptance', command:'tsugu.accepted', arguments:[id]
          })]
        }catch{return []}finally{
          listener.dispose()
          if(active===job)active=undefined
        }
      }
    }))
}
