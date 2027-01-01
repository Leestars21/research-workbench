export function metadataSelection(capture:any,selectedTitle?:string):Record<string,unknown>;
export class CaptureImportSession {
  constructor(options:{workspaceId:string;getWorkspace:()=>string|undefined;call:(op:string,args?:any)=>Promise<any>;inspectPdf:(base64:string)=>Promise<{pageCount:number}>;prepareMaterial:(namespace:string,paperId:string,key:string)=>Promise<any>});
  selectCapture(path:string):Promise<any>;confirmCapture(selectedTitle:string|undefined,confirmed:boolean):Promise<any>;
  listSources(paperId:string):Promise<{paperId:string;urls:string[]}>;
  cancelSources():Promise<void>;
  selectHttps(paperId:string,url:string,licenseStatus:string,legalAccessConfirmed:boolean,approved:boolean):Promise<any>;
  selectPdf(paperId:string,path:string):Promise<any>;discardPdf():Promise<void>;confirmPdf(confirmed:boolean,summaryRequested:boolean,expectedPaperId?:string):Promise<any>;
  close():Promise<void>;dispose():void;
}
