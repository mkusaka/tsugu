import * as v from 'vscode'
import {createHash} from 'node:crypto'
import {allowed,context,request} from './client'

export function activate(ctx:v.ExtensionContext) {
  let active:AbortController|undefined
  const stop=()=>active?.abort()
  ctx.subscriptions.push({dispose:stop},v.window.onDidChangeActiveTextEditor(stop),
    v.window.onDidChangeTextEditorSelection(stop),v.workspace.onDidChangeConfiguration(stop),
    v.workspace.onDidChangeTextDocument(stop),
    v.languages.registerInlineCompletionItemProvider({scheme:'file'},{
      async provideInlineCompletionItems(doc,pos,info,token){
        stop()
        const config=v.workspace.getConfiguration('tsugu')
        const editor=v.window.activeTextEditor
        if(!v.workspace.isTrusted||!config.get('enabled')||!allowed(doc.fileName)||
           editor?.document!==doc||!editor.selection.isEmpty||editor.selections.length!==1||
           !editor.selection.active.isEqual(pos)||info.selectedCompletionInfo||token.isCancellationRequested)return []
        const generation=doc.version
        const controller=active=new AbortController()
        const cancelled=()=>token.isCancellationRequested||controller.signal.aborted||
          doc.version!==generation||editor!==v.window.activeTextEditor||!editor.selection.active.isEqual(pos)
        const listener=token.onCancellationRequested(()=>controller.abort())
        try{
          await new Promise(r=>setTimeout(r,55))
          if(cancelled())return []
          const i=doc.offsetAt(pos)
          const bounds=context(doc.getText(new v.Range(doc.positionAt(Math.max(0,i-4096)),pos)),
            doc.getText(new v.Range(pos,doc.positionAt(i+1024))))
          if(!bounds.prefix.trim())return []
          const workspace=v.workspace.getWorkspaceFolder(doc.uri)?.uri.toString()??doc.uri.toString()
          const scope='editor.'+createHash('sha256').update(workspace).digest('hex')
          let symbols=''
          if(config.get('symbols')){
            const names=await Promise.race([
              v.commands.executeCommand<v.DocumentSymbol[]>('vscode.executeDocumentSymbolProvider',doc.uri),
              new Promise<undefined>(r=>setTimeout(r,25))
            ])
            symbols=names?.slice(0,32).map(s=>s.name).join(' ').slice(0,512)??''
          }
          if(cancelled())return []
          const text=await request({op:'complete',language:doc.languageId,scope,...bounds,symbols},controller.signal)
          if(cancelled()||!text||bounds.suffix.startsWith(text))return []
          return [new v.InlineCompletionItem(text,new v.Range(pos,pos))]
        }catch{return []}finally{listener.dispose()}
      }
    }))
}
