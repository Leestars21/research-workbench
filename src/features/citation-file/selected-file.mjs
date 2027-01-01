import {parseRis, parseBibtex, requireValue} from './formats.mjs';
import {project} from './projection.mjs';
import {prepareImportBatch, prepareZoteroImport, chooseZoteroFile} from '../zotero-file/selected-file.mjs';
import {sha256 as sha} from '../zotero-file/parser.mjs';

const utf8 = new TextEncoder();
const size = v => utf8.encode(v).length;
// No inferred identity from file path, record order, DOI, title or content hash.
// For an unkeyed RIS record the digest only selects an explicit user mapping.
export async function parseCitationFile(file,{libraryId,sourceVersion,allowBaselineZero=false,manualKeys}={}) {
  requireValue(file instanceof File && /[.](ris|bib|bibtex)$/i.test(file.name),'SELECT_RIS_OR_BIBTEX_FILE');
  requireValue(file.size > 0 && file.size <= 2*1024*1024,'FILE_SIZE_OUT_OF_RANGE');
  const format = /[.]ris$/i.test(file.name) ? 'ris' : 'bibtex';
  let text;
  try { text = new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer()); }
  catch { throw new Error('FILE_READ_OR_UTF8_ERROR'); }
  requireValue(!text.includes('\0'),'NUL_IN_FILE');
  const entries = (format === 'ris' ? parseRis : parseBibtex)(text.replace(/\r\n?/g,'\n'));
  requireValue(entries.length,'EMPTY_EXPORT');
  const errors = [], rows = [], records = [], counts = new Map();
  const validLibrary = typeof libraryId === 'string' && /^[A-Za-z0-9_.-]{1,80}$/.test(libraryId);
  if (!validLibrary) errors.push('EXPLICIT_LIBRARY_ID_REQUIRED');
  const version = sourceVersion === undefined && allowBaselineZero === true ? 0 : sourceVersion;
  if (version === undefined) errors.push('EXPLICIT_SOURCE_VERSION_REQUIRED');
  else if (!Number.isSafeInteger(version) || version < 0) errors.push('INVALID_SOURCE_VERSION');
  const sourceId = validLibrary ? 'exchange:' + format + ':' + libraryId : null;
  for (const entry of entries) {
    const {key,rawJson,metadata,...row} = project(entry,format);
    const rawSha256 = await sha(rawJson);
    let sourceItemKey = key;
    if (!key) {
      row.losses.push('NO_EMBEDDED_ITEM_ID');
      const manual = manualKeys?.get(rawSha256);
      if (typeof manual === 'string' && /^[A-Za-z0-9_.-]{1,128}$/.test(manual)) {
        sourceItemKey = 'manual:' + manual;
        row.losses.push('USER_ASSIGNED_ITEM_ID');
      } else row.errors.push('EXPLICIT_ITEM_ID_REQUIRED');
    } else if (key.startsWith('manual:')) row.errors.push('RESERVED_MANUAL_ID_PREFIX');
    if (sourceVersion === undefined && version === 0) row.losses.push('EXPLICIT_BASELINE_ZERO');
    if (size(rawJson) > 256*1024) row.errors.push('RAW_TOO_LARGE');
    if (size(JSON.stringify(metadata)) > 64*1024) row.errors.push('METADATA_TOO_LARGE');
    counts.set(sourceItemKey,(counts.get(sourceItemKey) ?? 0)+1);
    rows.push({...row,sourceItemKey,rawSha256,metadata});
    records.push({sourceItemKey,sourceVersion:version,rawSha256,rawJson,metadata});
  }
  for (const row of rows) {
    if (row.sourceItemKey && counts.get(row.sourceItemKey)>1) row.errors.push('DUPLICATE_INPUT_KEY');
  }
  const candidate = {contractVersion:1,sourceId,libraryIdentity:'exchange:'+libraryId,scope:format,records};
  if (!errors.length && size(JSON.stringify(candidate))>1024*1024) errors.push('BATCH_TOO_LARGE');
  const blocked = !!errors.length || rows.some(row=>row.errors.length);
  return {format,sourceId,sourceVersion:version ?? null,rows,errors,blocked,batch:blocked ? null : candidate};
}

export function chooseImportFile(format) {
  if (format === 'json') return chooseZoteroFile();
  requireValue(format === 'ris' || format === 'bibtex','INVALID_FORMAT');
  return new Promise(resolve => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = format === 'ris' ? '.ris' : '.bib,.bibtex';
    input.multiple = false;
    input.addEventListener('cancel',()=>resolve(null),{once:true});
    input.addEventListener('change',()=>resolve(input.files?.[0] ?? null),{once:true});
    input.click();
  });
}

// Return field problems before IPC. Only the existing Workbench controller can import.
export async function prepareSelected(file, source, host) {
  const {format, library, version, baseline, manualKeys} = source;
  const libraryId = library.trim();
  if (format === 'json') {
    const plan = await prepareZoteroImport(file, {...host,localId:libraryId,allowUnversioned:baseline});
    return {plan,problems:[]};
  }
  requireValue(format === 'ris' ? /[.]ris$/i.test(file.name) :
    format === 'bibtex' && /[.]bib(?:tex)?$/i.test(file.name),'FORMAT_MISMATCH');
  const value = version.trim();
  requireValue(!value || (!baseline && /^\d+$/.test(value)), 'INVALID_SOURCE_VERSION');
  const parsed = await parseCitationFile(file,{libraryId,sourceVersion:value ? Number(value) : undefined,
    allowBaselineZero:baseline,manualKeys});
  if (!parsed.batch) {
    const problems = parsed.errors.map(code=>({code}));
    for (const row of parsed.rows) {
      for (const code of row.errors) problems.push({code,title:row.metadata.title,rawSha256:row.rawSha256});
    }
    return {problems};
  }
  const losses = parsed.rows.flatMap(row=>row.losses.map(code=>({sourceItemKey:row.sourceItemKey,code,
    ...(code==='UNMAPPED_FIELDS_RAW_ONLY' && {fields:row.rawOnly})})));
  const attachments = parsed.rows.flatMap(row=>row.attachments.map(ref=>({...ref,sourceItemKey:row.sourceItemKey})));
  const plan = await prepareImportBatch({batch:parsed.batch,collections:[],attachments,losses},host);
  return {plan,problems:[]};
}
