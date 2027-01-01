// Original, offline implementation. The host supplies bounded JSON data, never page objects.
export const LIMITS = Object.freeze({
  metaEntries: 128, jsonLdBlocks: 8, string: 32768, totalCharacters: 131072,
  nodes: 4096, depth: 16, objectKeys: 64, array: 256, authors: 64,
  title: 2048, metaContent: 4096, url: 2048, evidence: 512, issues: 128,
});

class InputError extends Error {
  constructor(code, path) { super(code); this.code = code; this.path = path; }
}
function cloneData(value, path, budget, ancestors = new Set(), depth = 0) {
  if (++budget.nodes > LIMITS.nodes || depth > LIMITS.depth) throw new InputError('structure-limit', path);
  if (typeof value === 'string') {
    budget.characters += value.length;
    if (value.length > LIMITS.string || budget.characters > LIMITS.totalCharacters) throw new InputError('text-limit', path);
    return value;
  }
  if (value === null || typeof value === 'boolean') return value;
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value !== 'object') throw new InputError('non-json-data', path);
  if (ancestors.has(value)) throw new InputError('cyclic-data', path);
  const array = Array.isArray(value);
  const proto = Object.getPrototypeOf(value);
  if (proto !== null && proto !== (array ? Array.prototype : Object.prototype)) throw new InputError('non-plain-object', path);
  const keys = Reflect.ownKeys(value);
  const length = array ? Object.getOwnPropertyDescriptor(value, 'length').value : 0;
  if ((array && length > LIMITS.array) || keys.length > (array ? LIMITS.array + 1 : LIMITS.objectKeys)) throw new InputError('structure-limit', path);
  const out = array ? [] : Object.create(null);
  ancestors.add(value);
  for (const key of keys) {
    if (array && key === 'length') continue;
    if (typeof key !== 'string' || ['__proto__', 'prototype', 'constructor'].includes(key)) throw new InputError('unsafe-key', path);
    if (array && !/^(0|[1-9][0-9]*)$/.test(key)) throw new InputError('non-json-data', path);
    budget.characters += key.length;
    if (budget.characters > LIMITS.totalCharacters) throw new InputError('text-limit', path);
    const descriptor = Object.getOwnPropertyDescriptor(value, key);
    if (!Object.hasOwn(descriptor, 'value') || !descriptor.enumerable) throw new InputError('accessor-or-hidden-data', path + '.' + key);
    out[key] = cloneData(descriptor.value, path + '.' + key, budget, ancestors, depth + 1);
  }
  ancestors.delete(value);
  if (array && out.length !== length) throw new InputError('sparse-array', path);
  if (array) for (let i = 0; i < length; i++) if (!Object.hasOwn(out, i)) throw new InputError('sparse-array', path);
  return out;
}
const record = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const clean = (value, max) => typeof value === 'string' && value.length <= max
  && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/u.test(value)
  ? value.normalize('NFC').replace(/\s+/gu, ' ').trim() : '';

export function normalizeDoi(raw) {
  if (typeof raw !== 'string' || raw.length > LIMITS.url) return null;
  let value = raw.trim().replace(/^doi:\s*/i, '');
  if (/^https?:\/\//i.test(value)) {
    try {
      const url = new URL(value);
      if (!['doi.org', 'dx.doi.org'].includes(url.hostname.toLowerCase()) || url.username || url.password || url.port || url.search || url.hash) return null;
      value = decodeURIComponent(url.pathname.slice(1));
    } catch { return null; }
  }
  return value.length <= 256 && /^10\.[0-9]{4,9}\/[!-~]+$/.test(value)
    && !/[<>"?#\\]/.test(value) ? value.toLowerCase() : null;
}
function publicPageUrl(raw) {
  if (typeof raw !== 'string' || !raw || raw.length > LIMITS.url || /[\u0000-\u0020\u007f\\]/u.test(raw)) return null;
  try {
    const url = new URL(raw);
    const host = url.hostname.replace(/\.$/, '').toLowerCase();
    if (!['https:', 'http:'].includes(url.protocol) || url.username || url.password
      || !host.includes('.') || host.includes(':') || /^[0-9.]+$/.test(host)
      || /(^|\.)(localhost|local|internal|lan)$/.test(host)) return null;
    return url.href;
  } catch { return null; }
}
function pdfUrl(raw, pageUrl) {
  if (typeof raw !== 'string' || !pageUrl || raw.length > LIMITS.url || /[\s%\\\u0000-\u001f\u007f]/u.test(raw)
    || raw.startsWith('//') || /(^|\/)\.{1,2}(\/|$)/.test(raw)) return null;
  try {
    const page = new URL(pageUrl);
    const url = new URL(raw, page);
    return page.protocol === 'https:' && url.protocol === 'https:' && url.origin === page.origin
      && !url.username && !url.password && !url.search && !url.hash
      && /^\/[A-Za-z0-9/_~!$&'()+,;=.@-]+\.pdf$/i.test(url.pathname) ? url.href : null;
  } catch { return null; }
}
function issuedDate(raw) {
  if (typeof raw !== 'string' || raw.length > 128) return null;
  const match = raw.trim().match(/^([0-9]{4})(?:([-\/])([0-9]{2})(?:\2([0-9]{2}))?)?(?:T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]{1,3})?(Z|[+-][0-9]{2}:[0-9]{2}))?$/);
  if (!match) return null;
  const [, yy, , mm, dd, hh, min, ss, zone] = match;
  const year = Number(yy), month = Number(mm), day = Number(dd);
  if (year < 1 || (mm && (month < 1 || month > 12)) || (hh && (!dd || Number(hh) > 23 || Number(min) > 59 || Number(ss) > 59))) return null;
  if (zone && zone !== 'Z' && (Number(zone.slice(1, 3)) > 14 || Number(zone.slice(4)) > 59 || (Number(zone.slice(1, 3)) === 14 && Number(zone.slice(4)) !== 0))) return null;
  const days = [31, year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  if (dd && (day < 1 || day > days[month - 1])) return null;
  return { 'date-parts': [[year, ...(mm ? [month] : []), ...(dd ? [day] : [])]] };
}
function schemaType(value, type) {
  const types = Array.isArray(value) ? value : [value];
  return types.some(t => t === type || t === 'https://schema.org/' + type || t === 'http://schema.org/' + type);
}
function authorList(raw) {
  const values = Array.isArray(raw) ? raw : [raw];
  if (!values.length || values.length > LIMITS.authors) return null;
  const result = [], seen = new Set();
  for (const value of values) {
    let author;
    if (typeof value === 'string') {
      const literal = clean(value, 512);
      if (!literal) return null;
      author = { literal };
    } else if (record(value)) {
      if (value['@type'] !== undefined && !schemaType(value['@type'], 'Person') && !schemaType(value['@type'], 'Organization')) return null;
      if (schemaType(value['@type'], 'Organization')) {
        const literal = clean(value.name, 512);
        if (!literal) return null;
        author = { literal };
      } else if (value.givenName !== undefined || value.familyName !== undefined) {
        const given = value.givenName === undefined ? '' : clean(value.givenName, 256);
        const family = value.familyName === undefined ? '' : clean(value.familyName, 256);
        if ((!given && !family) || (value.givenName !== undefined && !given) || (value.familyName !== undefined && !family)) return null;
        if (value.name !== undefined && clean(value.name, 512) !== [given, family].filter(Boolean).join(' ')) return null;
        author = { ...(given ? { given } : {}), ...(family ? { family } : {}) };
      } else {
        const literal = clean(value.name, 512);
        if (!literal) return null;
        author = { literal };
      }
    } else return null;
    const key = JSON.stringify(author).normalize('NFC');
    if (!seen.has(key)) { seen.add(key); result.push(author); }
  }
  return result;
}

/** Accept JSON-like data only; never pass DOM objects, accessors or Proxies. */
export function extractMetadata(input) {
  const out = { schemaVersion: 1, csl: { type: 'article' }, evidence: [], conflicts: [], missing: [], issues: [], pdfCandidates: [], requiresReview: true };
  const budget = { nodes: 0, characters: 0 };
  const issue = (code, path) => { if (out.issues.length < LIMITS.issues) out.issues.push({ code, path }); };
  let data;
  try { data = cloneData(input, '$', budget); }
  catch (error) { issue(error instanceof InputError ? error.code : 'invalid-input', error instanceof InputError ? error.path : '$'); }
  const groups = new Map();
  let evidenceLimitReached = false;
  function add(field, raw, value, source, errorCode = 'invalid-field') {
    if (out.evidence.length >= LIMITS.evidence) {
      if (!evidenceLimitReached) issue('evidence-limit', source);
      evidenceLimitReached = true;
      return;
    }
    const evidence = { field, source, raw, value, status: value === null ? 'rejected' : 'candidate' };
    out.evidence.push(evidence);
    if (value === null) { issue(errorCode, source); return; }
    if (!groups.has(field)) groups.set(field, []);
    groups.get(field).push(evidence);
  }
  if (data !== undefined) {
    if (!record(data) || Object.keys(data).some(k => !['pageUrl', 'documentTitle', 'meta', 'jsonLd'].includes(k))) { issue('invalid-input-schema', '$'); data = undefined; }
  }
  if (data !== undefined) {
    const page = publicPageUrl(data.pageUrl);
    add('URL', data.pageUrl ?? null, page, '$.pageUrl', 'invalid-page-url');
    const meta = data.meta === undefined ? [] : data.meta;
    if (!Array.isArray(meta) || meta.length > LIMITS.metaEntries) issue('invalid-meta-list', '$.meta');
    else {
      const authorGroups = new Map();
      for (let i = 0; i < meta.length; i++) {
        const entry = meta[i], path = '$.meta[' + i + ']';
        if (!record(entry) || Object.keys(entry).some(k => !['name', 'property', 'content'].includes(k))
          || typeof entry.content !== 'string' || entry.content.length > LIMITS.metaContent) { issue('invalid-meta-entry', path); continue; }
        const names = ['name', 'property'].filter(k => entry[k] !== undefined).map(k => clean(entry[k], 128).toLowerCase().replace(/:/g, '.'));
        if (!names.length || names.some(n => !n) || new Set(names).size > 1) { issue('ambiguous-meta-key', path); continue; }
        const key = names[0], raw = entry.content, source = path + '.content';
        if (['citation_author', 'dc.creator', 'dcterms.creator'].includes(key)) {
          const group = key === 'citation_author' ? 'citation' : 'dc';
          if (!authorGroups.has(group)) authorGroups.set(group, { raw: [], sources: [] });
          authorGroups.get(group).raw.push(raw); authorGroups.get(group).sources.push(source);
        } else if (['citation_title', 'dc.title', 'dcterms.title'].includes(key)) add('title', raw, clean(raw, LIMITS.title) || null, source);
        else if (['citation_journal_title', 'citation_journal_abbrev'].includes(key)) {
          // Abbreviations are kept separately and cannot silently replace the full title.
          add(key === 'citation_journal_abbrev' ? 'container-title-short' : 'container-title', raw, clean(raw, 1024) || null, source);
        } else if (['citation_date', 'citation_publication_date', 'dc.date', 'dcterms.issued'].includes(key)) add('issued', raw, issuedDate(raw), source, 'invalid-date');
        else if (key === 'citation_doi' || (['dc.identifier', 'dcterms.identifier'].includes(key) && /^(doi:|10\.|https?:\/\/(dx\.)?doi\.org\/)/i.test(raw.trim()))) add('DOI', raw, normalizeDoi(raw), source, 'invalid-doi');
        else if (key === 'citation_pdf_url' || key === 'citation_pdflink') add('pdf', raw, pdfUrl(raw, page), source, 'untrusted-pdf-url');
      }
      for (const group of authorGroups.values()) add('author', group.raw, authorList(group.raw), group.sources, 'invalid-authors');
    }
    function article(node, path) {
      if (node['@type'] !== undefined && !(typeof node['@type'] === 'string' || (Array.isArray(node['@type']) && node['@type'].every(t => typeof t === 'string')))) { issue('invalid-jsonld-type', path); return; }
      if (!schemaType(node['@type'], 'ScholarlyArticle')) return;
      for (const name of ['headline', 'name']) if (node[name] !== undefined) add('title', node[name], clean(node[name], LIMITS.title) || null, path + '.' + name);
      if (node.author !== undefined) add('author', node.author, authorList(node.author), path + '.author', 'invalid-authors');
      if (node.datePublished !== undefined) add('issued', node.datePublished, issuedDate(node.datePublished), path + '.datePublished', 'invalid-date');
      if (node.isPartOf !== undefined) {
        const journal = node.isPartOf;
        if (record(journal) && schemaType(journal['@type'], 'Periodical') && typeof journal.name === 'string') add('container-title', journal.name, clean(journal.name, 1024) || null, path + '.isPartOf.name');
        else issue('unsupported-jsonld-container', path + '.isPartOf');
      }
      const identifiers = node.identifier === undefined ? [] : Array.isArray(node.identifier) ? node.identifier : [node.identifier];
      for (let i = 0; i < identifiers.length; i++) {
        const id = identifiers[i], source = path + '.identifier[' + i + ']';
        if (record(id) && typeof id.propertyID === 'string' && id.propertyID.toLowerCase() === 'doi') add('DOI', id.value ?? null, normalizeDoi(id.value), source, 'invalid-doi');
        else if (typeof id === 'string' && /^(doi:|10\.|https?:\/\/(dx\.)?doi\.org\/)/i.test(id.trim())) add('DOI', id, normalizeDoi(id), source, 'invalid-doi');
        else if (!record(id) && typeof id !== 'string') issue('invalid-jsonld-identifier', source);
      }
    }
    function visit(node, path) {
      if (Array.isArray(node)) { for (let i = 0; i < node.length; i++) visit(node[i], path + '[' + i + ']'); return; }
      if (!record(node)) { issue('invalid-jsonld-root', path); return; }
      article(node, path);
      if (node['@graph'] !== undefined) {
        if (Array.isArray(node['@graph'])) visit(node['@graph'], path + '.@graph');
        else issue('invalid-jsonld-graph', path + '.@graph');
      }
    }
    const blocks = data.jsonLd === undefined ? [] : data.jsonLd;
    if (!Array.isArray(blocks) || blocks.length > LIMITS.jsonLdBlocks) issue('invalid-jsonld-list', '$.jsonLd');
    else for (let i = 0; i < blocks.length; i++) {
      const path = '$.jsonLd[' + i + ']';
      try {
        const block = typeof blocks[i] === 'string' ? cloneData(JSON.parse(blocks[i]), path, budget) : blocks[i];
        visit(block, path);
      } catch (error) { issue(error instanceof InputError ? error.code : 'invalid-json', path); }
    }
    if (!groups.has('title') && data.documentTitle !== undefined) add('title', data.documentTitle, clean(data.documentTitle, LIMITS.title) || null, '$.documentTitle');
  }
  for (const [field, evidence] of groups) {
    const values = new Map();
    for (const item of evidence) {
      const key = JSON.stringify(item.value);
      if (!values.has(key)) values.set(key, { value: item.value, sources: [] });
      values.get(key).sources.push(item.source);
    }
    const candidates = [...values.values()];
    if (field === 'pdf') out.pdfCandidates = candidates.map(c => ({ url: c.value, sources: c.sources, verification: 'syntax-only' }));
    if (candidates.length > 1) out.conflicts.push({ field, candidates, resolution: 'unresolved' });
    else if (field !== 'pdf') out.csl[field] = candidates[0].value;
  }
  if (groups.has('container-title')) out.csl.type = 'article-journal';
  if (evidenceLimitReached) { out.csl = { type: 'article' }; out.pdfCandidates = []; }
  out.missing = ['title', 'author', 'issued', 'DOI'].filter(field => !Object.hasOwn(out.csl, field));
  return out;
}
