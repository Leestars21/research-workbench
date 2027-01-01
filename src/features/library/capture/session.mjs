import { parseCaptureFile } from './vendor/contract.mjs';
export function metadataSelection(capture,selectedTitle) {
  const csl=capture.result.csl;
  let title=csl.title;
  if(!title){const choices=capture.result.conflicts.find(c=>c.field==='title')?.candidates??[];if(!choices.some(c=>c.value===selectedTitle))throw Error('请明确选择一个标题候选');title=selectedTitle;}
  if(typeof title!=='string'||!title.trim())throw Error('没有可导入的标题');
  return {title,...(csl.DOI?{doi:csl.DOI}:{}),...(csl.author?{authors:csl.author.map(a=>a.literal??[a.given,a.family].filter(Boolean).join(' '))}:{}),...(csl.issued?{issued:csl.issued}:{})};
}
function validLink(raw,page){
  try{
    const url=new URL(raw);
    return raw.length<=2048&&url.href===raw&&url.origin===new URL(page).origin&&url.protocol==='https:'
      &&!url.port&&!url.username&&!url.password&&!url.search&&!url.hash&&url.hostname.includes('.')
      &&!url.hostname.endsWith('.')&&!/^[0-9.]+$/.test(url.hostname)&&!/[?#%\\]/.test(raw)
      &&!url.pathname.startsWith('//')&&/\.pdf$/i.test(url.pathname);
  }catch{return false;}
}
export class CaptureImportSession {
  constructor({workspaceId,getWorkspace,call,inspectPdf,prepareMaterial}){this.owner=workspaceId;this.getWorkspace=getWorkspace;this.call=call;this.inspectPdf=inspectPdf;this.prepareMaterial=prepareMaterial;this.disposed=false;this.busy=false;this.source=null;this.preview=null;this.pdf=null;}
  check(){if(this.disposed||!this.owner||this.getWorkspace()!==this.owner)throw Error('工作区已切换，请重新打开导入预览');}
  async guarded(op,args){this.check();const result=await this.call(op,args);this.check();return result;}
  async exclusive(work){this.check();if(this.busy)throw Error('请等待当前操作完成');this.busy=true;try{return await work();}finally{this.busy=false;}}
  async selectCapture(path){return this.exclusive(async()=>{await this.clearToken('source');await this.clearToken('pdf');await this.clearToken('preview');const preview=await this.guarded('localLibrary.capture.preview',{path});this.preview=preview;try{const capture=parseCaptureFile(preview.raw);return {preview:{token:preview.token,sha256:preview.sha256},capture};}catch(error){await this.clearToken('preview');throw error;}});}
  async confirmCapture(selectedTitle,confirmed){return this.exclusive(async()=>{if(!confirmed||!this.preview)throw Error('请先预览并确认');await this.clearToken('pdf');const metadata=metadataSelection(parseCaptureFile(this.preview.raw),selectedTitle);const receipt=await this.guarded('localLibrary.capture.confirm',{token:this.preview.token,expectedSha256:this.preview.sha256,confirmed:true,metadata});if(receipt?.state!=='committed'||receipt.items?.length!==1)throw Error('题录未返回已提交回执');const paperId=receipt.items[0].paperId;if(!paperId)throw Error('缺少题录身份');const paper=await this.guarded('paper.get',{paperId});if(paper?.id!==paperId||paper.source!=='workbench-local-library')throw Error('题录回执身份不一致');await this.clearToken('preview');return {receipt,paper};});}
  async selectPdf(paperId,path){
    return this.exclusive(async()=>{
      if(this.preview||this.pdf||this.source)throw Error('请先完成或取消当前预览');
      const staged=await this.guarded('localLibrary.pdf.stage',{paperId,path});
      return this.inspectStage(paperId,staged);
    });
  }
  async inspectStage(paperId,staged,sourceUrl){
    this.pdf={token:staged.token,sha256:staged.sha256,paperId,bytes:staged.bytes,originalName:staged.originalName};
    try{
      if(!paperId||staged.paperId!==paperId||!staged.token||!/^[0-9a-f]{64}$/.test(staged.sha256)
        ||!Number.isSafeInteger(staged.bytes)||staged.bytes<1||staged.bytes>50*1024*1024)throw Error('暂存回执与所选文献不符');
      if(sourceUrl){
        const p=staged.provenance;
        if(staged.workspaceId!==this.owner||p?.requestedUrl!==sourceUrl||p.sourceKind!=='https'
          ||!validLink(p.sourceUrl,sourceUrl))throw Error('暂存来源与批准不符');
        this.pdf.sourceUrl=p.sourceUrl;
      }
      const inspection=await this.inspectPdf(staged.base64);
      this.check();
      if(!Number.isInteger(inspection?.pageCount)||inspection.pageCount<1||inspection.pageCount>200)throw Error('PDF页数无效');
      this.pdf.pageCount=inspection.pageCount;
      return {...this.pdf};
    }catch(error){await this.clearToken('pdf');throw error;}
    finally{staged.base64='';}
  }
  async listSources(paperId){
    return this.exclusive(async()=>{
      if(!paperId||this.preview||this.pdf||this.source)throw Error('请先完成或取消当前预览');
      const result=await this.guarded('localLibrary.pdf.httpsSources',{paperId});
      this.source={token:result.token,paperId,sha:result.sha256,expiresAt:result.expiresAt};
      try{
        if(result.paperId!==paperId||!result.token||!/^[0-9a-f]{64}$/.test(result.sha256)
          ||!Number.isSafeInteger(result.expiresAt)||result.expiresAt<=Date.now())throw Error('来源预览已失效');
        const capture=parseCaptureFile(result.raw);
        const urls=capture.result.pdfCandidates.filter(c=>c.verification==='syntax-only'&&validLink(c.url,capture.input.pageUrl)).map(c=>c.url);
        if(!urls.length)throw Error('这条题录没有符合条件的网页PDF，可选择本地文件');
        this.source.urls=Object.freeze(urls);
        return {paperId,urls:[...urls]};
      }catch(error){await this.clearToken('source');throw error;}
    });
  }
  async cancelSources(){return this.exclusive(()=>this.clearToken('source'));}
  async selectHttps(paperId,url,licenseStatus,legalAccessConfirmed,approved){
    return this.exclusive(async()=>{
      const source=this.source;
      if(!source||this.preview||this.pdf||source.paperId!==paperId||!source.urls.includes(url)
        ||!['open-access','authorized-copy'].includes(licenseStatus)||legalAccessConfirmed!==true||approved!==true)
        throw Error('请核对文献、选择来源并明确批准本次获取');
      if(source.expiresAt<=Date.now())throw Error('来源预览已过期，请取消并重新选择');
      const staged=await this.guarded('localLibrary.pdf.stageHttps',{token:source.token,paperId,
        expectedSha256:source.sha,sourceUrl:url,licenseStatus,legalAccessConfirmed,approved});
      this.source=null;
      return this.inspectStage(paperId,staged,url);
    });
  }
  async discardPdf(){return this.exclusive(()=>this.clearToken('pdf'));}
  async confirmPdf(confirmed,summaryRequested,expectedPaperId){return this.exclusive(async()=>{if(!confirmed||!this.pdf?.pageCount)throw Error('请先完成PDF预览并确认');const pdf=this.pdf;if(expectedPaperId!==undefined&&pdf.paperId!==expectedPaperId)throw Error('当前文献已变化');const receipt=await this.guarded('localLibrary.pdf.confirm',{token:pdf.token,expectedSha256:pdf.sha256,confirmed:true,pageCount:pdf.pageCount,summaryRequested:!!summaryRequested});if(receipt?.state!=='committed')throw Error('附件未提交');this.pdf=null;if(receipt.paperId!==pdf.paperId||receipt.sha256!==pdf.sha256||!receipt.attachmentKey)throw Error('附件回执与预览不一致，已停止文字准备');let material;try{material=await this.prepareMaterial(this.owner,receipt.paperId,receipt.attachmentKey);this.check();if(summaryRequested)await this.guarded('localLibrary.summary.refresh',{id:'summary-pending-'+receipt.attachmentKey});}catch(error){this.check();material={status:'failed',message:String(error)};}return {receipt,material};});}
  async clearToken(field){const value=this[field];this[field]=null;if(value?.token&&!this.disposed&&this.getWorkspace()===this.owner)await this.call('localLibrary.capture.cancel',{token:value.token});}
  async close(){if(this.busy)throw Error('请等待当前操作完成');try{await this.clearToken('source');await this.clearToken('preview');await this.clearToken('pdf');}finally{this.disposed=true;}}
  dispose(){this.disposed=true;this.source=null;this.preview=null;this.pdf=null;}
}
