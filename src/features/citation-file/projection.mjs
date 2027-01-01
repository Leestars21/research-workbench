import {people, unescapeBib, requireValue} from './formats.mjs';

const risTypes = new Map(Object.entries({JOUR:'journalArticle', JFULL:'journalArticle', CONF:'conferencePaper',
  CPAPER:'conferencePaper', CHAP:'bookSection', BOOK:'book', RPRT:'report', THES:'thesis', ELEC:'webpage', DATA:'dataset'}));
const bibTypes = new Map(Object.entries({article:'journalArticle', inproceedings:'conferencePaper',
  conference:'conferencePaper', incollection:'bookSection', book:'book', techreport:'report',
  phdthesis:'thesis', mastersthesis:'thesis'}));
const attachmentFields = new Set(['L1','L2','L3','L4','file','files','pdf','attachment','attachments','local-url','bdsk-file-1']);
const whitespace = v => v.trim().replace(/\s+/gu,' ');
const controlled = v => /\p{Cc}/u.test(v);

function dateParts(value) {
  const match = /^(\d{4})(?:[-/](\d{1,2})(?:[-/](\d{1,2}))?)?[/]*$/.exec(value);
  if (!match) return;
  const parts = match.slice(1).filter(Boolean).map(Number);
  const [y,m=1,d=1] = parts;
  const leap = y%4 === 0 && (y%100 !== 0 || y%400 === 0);
  if (!y || m < 1 || m > 12 || d < 1 || d > [31,leap?29:28,31,30,31,30,31,31,30,31,30,31][m-1]) return;
  return parts;
}

// Keep uninterpreted bibliographic fields in their original order, including repeats.
export function project(entry,format) {
  const ris = format === 'ris';
  const fields = [], losses = new Set(), errors = new Set(), used = new Set(), attachments = [];
  const warn = code => losses.add(code);
  for (const [name,value] of entry.fields) {
    if (attachmentFields.has(name) || /^bdsk-file-\d+$/.test(name) ||
        (/^(?:url|UR)$/i.test(name) && /^(?:file:|[a-z]:[/\\]|\\\\|[.]*[/])/i.test(value.trim()))) {
      attachments.push({field:name,state:'awaiting-user-selection'});
      warn('ATTACHMENT_REFERENCE_REDACTED');
    } else fields.push([name,value]);
  }
  const values = (...names) => {
    names.forEach(n=>used.add(n));
    return fields.filter(([n])=>names.includes(n)).map(([,v])=>v.trim()).filter(Boolean);
  };
  const get = (...names) => {
    const all = values(...names);
    if (new Set(all).size > 1) warn('MULTIPLE_VALUES_FIRST_PROJECTED');
    return ris ? all[0] || '' : unescapeBib(all[0] || '',warn);
  };
  const ids = ris ? values('ID') : [entry.key];
  if (ris) used.add('TY');
  if (ids.length > 1) errors.add('AMBIGUOUS_RECORD_ID');
  const key = ids[0] || null;
  if (key && (controlled(key) || [...key].length > 256 || (!ris && /\s/.test(key)))) errors.add('INVALID_RECORD_ID');
  const kind = (ris ? risTypes : bibTypes).get(entry.kind);
  if (!kind) warn('GENERIC_TYPE_ORIGINAL_UNCERTAIN');
  const metadata = {itemType:kind || 'article',title:whitespace(ris ? get('TI','T1') : get('title'))};
  if (!metadata.title || controlled(metadata.title) || [...metadata.title].length > 4096) errors.add('INVALID_TITLE');
  const names = (role,...tags) => people(values(...(ris ? tags : [role])),ris,warn);
  metadata.authors = names('author','AU','A1');
  const editors = names('editor','ED','A2');
  if (editors.length) metadata.editors = editors;
  const mappings = ris ? {
    venue:['T2','JO','JF','JA','BT'],volume:['VL'],issue:['IS'],publisher:['PB'],publisherPlace:['CY'],
    language:['LA'],abstract:['AB','N2'],articleNumber:['C7']
  } : {
    venue:['journal','booktitle','howpublished'],volume:['volume'],issue:['number'],publisher:['publisher'],
    publisherPlace:['address'],language:['language'],abstract:['abstract'],pages:['pages'],articleNumber:['eid'],
    isbn:['isbn'],issn:['issn'],version:['version']
  };
  for (const [field,aliases] of Object.entries(mappings)) {
    const v = get(...aliases);
    if (v) metadata[field] = v;
  }
  if (metadata.articleNumber) warn('C7_OR_EID_AS_ARTICLE_NUMBER');
  if (!ris && metadata.issue && entry.kind !== 'article') warn('BIB_NUMBER_AS_ISSUE_BY_C_CONTRACT');
  const doi = get(ris?'DO':'doi');
  // A stores normalized DOIs. Keep the exact source text in rawJson only.
  metadata.doi = doi.trim().toLowerCase().replace(/^(?:https?:[/][/]doi[.]org[/]|doi:)/,'').trim();
  if (doi) {
    if (controlled(doi) || new TextEncoder().encode(doi).length > 2048) errors.add('INVALID_DOI');
    if (!metadata.doi || new TextEncoder().encode(metadata.doi).length > 2048) errors.add('INVALID_DOI');
  }
  const url = get(ris?'UR':'url');
  if (url) {
    let parsed;
    try {parsed = new URL(url);} catch { /* Keep unsupported text out of metadata. */ }
    if (parsed && ['https:','http:'].includes(parsed.protocol) && !parsed.username && !parsed.password &&
        !parsed.search && !parsed.hash) metadata.url = url;
    else warn('URL_RAW_ONLY');
  }
  const tags = ris ? values('KW') : values('keywords').flatMap(v=>unescapeBib(v,warn).split(/[;,]/));
  if (!ris && tags.length) warn('KEYWORD_SEPARATORS_ASSUMED');
  metadata.tags = [...new Set(tags.map(whitespace).filter(Boolean))];
  metadata.collections = [];
  if (ris) {
    const first = get('SP'), last = get('EP');
    if (first) metadata.pages = first + (last ? '-' + last : '');
    if (last && !first) warn('END_PAGE_WITHOUT_START_RAW_ONLY');
    if (values('SN').length) warn('RIS_SN_KIND_UNKNOWN_RAW_ONLY');
    const accessed = get('Y2');
    if (accessed) {
      const parts = dateParts(accessed);
      if (parts) metadata.accessed = {'date-parts':[parts]};
      else warn('ACCESS_DATE_RAW_ONLY');
    }
  } else warn('BIB_DAY_AND_ACCESS_DATE_MAY_BE_LOST');
  const year = ris ? get('PY','Y1') : get('year');
  const month = ris ? '' : get('month');
  const date = ris ? get('DA') : get('date');
  const exact = date || (month ? year + '-' + month : year);
  if (exact) {
    const parsed = dateParts(exact), fallback = dateParts(year);
    if (!parsed) warn('UNPARSED_DATE_COMPONENT_RAW_ONLY');
    if (parsed && fallback && parsed[0] !== fallback[0]) errors.add('CONFLICTING_YEARS');
    const parts = parsed || fallback;
    if (parts) {
      metadata.issued = {'date-parts':[parts]};
      metadata.year = parts[0];
      metadata.date = parts.map((n,i)=>String(n).padStart(i ? 2 : 4,'0')).join('-');
    }
  }
  const rawOnly = [...new Set(fields.map(([k])=>k).filter(k=>!used.has(k)))];
  if (rawOnly.length) warn('UNMAPPED_FIELDS_RAW_ONLY');
  if (ris && fields.some(([name])=>name==='SN')) rawOnly.push('SN');
  warn('ORIGINAL_LIBRARY_AND_REVISION_NOT_IN_EXCHANGE_FORMAT');
  const rawJson = JSON.stringify({format,kind:entry.kind,key,fields});
  return {key,rawJson,metadata,losses:[...losses],rawOnly,attachments,errors:[...errors]};
}
