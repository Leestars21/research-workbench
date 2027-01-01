/** Uses the already installed reader parser; never gives PDF.js a URL. */
export async function inspectLocalPdf(base64:string):Promise<{pageCount:number}> {
  if(base64.length>70*1024*1024)throw Error('PDF预览超过50MiB');
  const pdfjs=await import('pdfjs-dist');
  const worker=await import('pdfjs-dist/build/pdf.worker.min.mjs?url');
  pdfjs.GlobalWorkerOptions.workerSrc=worker.default;
  const task=pdfjs.getDocument({data:Uint8Array.from(atob(base64),c=>c.charCodeAt(0)),disableAutoFetch:true,disableStream:true,disableFontFace:true,useSystemFonts:false,stopAtErrors:true});
  let password=false,timedOut=false;
  task.onPassword=()=>{password=true;void task.destroy();};
  const timer=setTimeout(()=>{timedOut=true;void task.destroy();},30000);
  try{
    const document=await task.promise;
    if(document.numPages<1||document.numPages>200)throw Error('仅支持1..200页PDF');
    const actions=await document.getJSActions(),attachments=await document.getAttachments();
    if(actions?.size||attachments?.size)throw Error('PDF包含脚本或嵌入附件，未导入');
    for(let i=1;i<=document.numPages;i++){const page=await document.getPage(i);if((await page.getJSActions())?.size)throw Error('PDF页面包含脚本，未导入');page.cleanup();}
    if(timedOut)throw Error('PDF预览超过30秒');
    return {pageCount:document.numPages};
  }catch(error){if(password)throw Error('加密PDF需先在外部合法解密，再由用户选择导入');if(timedOut)throw Error('PDF预览超过30秒');throw error;}
  finally{clearTimeout(timer);await task.destroy().catch(()=>{});}
}
