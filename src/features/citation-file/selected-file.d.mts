import type {prepareZoteroImport} from '../zotero-file/selected-file.mjs';
export type FileSource = {
  format: 'json'|'ris'|'bibtex'; library:string; version:string; baseline:boolean;
  manualKeys: Map<string,string>;
};
export type Problem = {code:string; title?:string; rawSha256?:string};
export function chooseImportFile(format:FileSource['format']): Promise<File|null>;
export function prepareSelected(file:File, source:FileSource, host:Parameters<typeof prepareZoteroImport>[1]):Promise<{
  plan?:Awaited<ReturnType<typeof prepareZoteroImport>>; problems:Problem[];
}>;
