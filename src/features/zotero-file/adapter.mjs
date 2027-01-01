import {bytes, canonical, check, list, readSelected, sha256} from './parser.mjs';

const text = v => typeof v === 'string' ? v.trim() : '';
const unique = values => [...new Set(values)];
const normalizedTag = v => v.trim().split(/\s+/u).join(' ').toLowerCase();
const doiOf = value => text(value).toLowerCase().replace(/^(?:https?:[/][/]doi[.]org[/]|doi:)/, '').trim();
const omitted = new Set(['attachments','notes','annotations','note','links','library','path','file','filename',
  'localPath','pdfPath','pdfSha256','storage','attachmentPath','accessToken','apiKey','__proto__','constructor','prototype']);

function creators(data, csl, note) {
  const authors = [], editors = [];
  const input = csl ? [...list(data.author).map(v => [v,'author']), ...list(data.editor).map(v => [v,'editor'])]
    : list(data.creators).map(v => [v, v?.creatorType ?? 'author']);
  for (const [v, role] of input) {
    const literal = text(csl ? v?.literal : v?.name);
    const family = text(csl ? v?.family : v?.lastName);
    const given = text(csl ? v?.given : v?.firstName);
    if (!['author','editor'].includes(role) || (!literal && !family && !given)) {
      note('CREATOR_RAW_ONLY');
      continue;
    }
    const person = literal || !family ? {literal:literal || given} : {family, ...(given && {given})};
    (role === 'editor' ? editors : authors).push(person);
  }
  return {authors, ...(editors.length && {editors})};
}

function project({data, csl, collections}, note) {
  check(text(data.title) && !/\p{Cc}/u.test(data.title) && [...data.title].length <= 4096, 'INVALID_TITLE');
  const tags = list(data.tags).map(v => {
    const name = text(typeof v === 'string' ? v : v?.tag);
    check(name && !/\p{Cc}/u.test(name), 'INVALID_TAG');
    return name;
  });
  if (csl && data.keyword) note('CSL_KEYWORDS_RAW_ONLY');
  const metadata = {title:text(data.title), itemType:text(csl ? data.type : data.itemType),
    ...creators(data,csl,note), tags:unique(tags), collections:[...collections].sort()};
  const doi = data.DOI ?? data.doi ?? '';
  check(typeof doi === 'string' && !/\p{Cc}/u.test(doi) && bytes(doi) <= 2048, 'INVALID_DOI');
  metadata.doi = doiOf(doi);
  check(bytes(metadata.doi) <= 2048, 'INVALID_DOI');
  const aliases = {
    venue:['publicationTitle','proceedingsTitle','conferenceName','bookTitle','repository','university','institution','websiteTitle','container-title'],
    abstract:['abstractNote','abstract'], issn:['ISSN'], isbn:['ISBN'], pages:['pages','page'], publisherPlace:['place','publisher-place'],
    volume:['volume'], issue:['issue'], publisher:['publisher'], language:['language'], date:['date'],
    dateAdded:['dateAdded'], dateModified:['dateModified'], articleNumber:['articleNumber'],
    version:csl ? ['version'] : ['versionNumber']
  };
  for (const [name, fields] of Object.entries(aliases)) {
    const field = fields.find(k => text(data[k]) || Number.isSafeInteger(data[k]));
    if (field) metadata[name] = String(data[field]).trim();
  }
  const year = metadata.date?.split(/\D+/).find(v => v.length === 4);
  if (Number(year)) metadata.year = Number(year);
  if (csl && data.issued) {
    const issued = data.issued;
    const parts = issued['date-parts'];
    if (Array.isArray(parts) && parts.length === 1 && Array.isArray(parts[0]) && parts[0].length >= 1 &&
        parts[0].length <= 3 && parts[0].every(n => Number.isSafeInteger(n) && n > 0)) {
      metadata.issued = {'date-parts':parts};
      metadata.year = parts[0][0];
    } else if (text(issued.literal)) metadata.issued = {literal:issued.literal};
    else note('DATE_RAW_ONLY');
  }
  const url = data.url ?? data.URL;
  if (url) {
    let parsed;
    try { parsed = new URL(text(url)); } catch { /* Report only the category. */ }
    if (parsed && ['http:', 'https:'].includes(parsed.protocol) && !parsed.username && !parsed.password &&
        !parsed.search && !parsed.hash) metadata.url = parsed.href;
    else note('URL_OMITTED');
  }
  check(bytes(canonical(metadata)) <= 64 * 1024, 'METADATA_TOO_LARGE');
  return metadata;
}

export async function parseZoteroFile(file, options) {
  const {source, papers, collections, attachments, losses} = await readSelected(file, options);
  const records = [];
  for (const item of papers) {
    const {itemKey, itemVersion, data, csl} = item;
    const note = code => losses.push({sourceItemKey:itemKey, code});
    const metadata = project(item, note);
    // Record-local, deterministic snapshot. Transport links, children and external
    // collection names change independently of a Zotero parent item version.
    const raw = JSON.parse(JSON.stringify(data, (name, value) => {
      if (omitted.has(name) || (['url','URL'].includes(name) && !metadata.url)) return undefined;
      return value;
    }));
    if (Object.keys(data).some(k => omitted.has(k))) note('NON_BIBLIOGRAPHIC_FIELDS_EXCLUDED');
    if (!csl) {
      raw.key = itemKey;
      if (itemVersion !== undefined) raw.version = itemVersion;
    }
    const rawJson = canonical(raw);
    check(bytes(rawJson) <= 256 * 1024, 'RAW_TOO_LARGE');
    records.push({sourceItemKey:itemKey, sourceVersion:itemVersion ?? 0,
      rawSha256:await sha256(rawJson), rawJson, metadata});
  }
  const batch = {...source, records};
  check(bytes(JSON.stringify(batch)) <= 1024 * 1024, 'BATCH_TOO_LARGE');
  return {batch, collections, attachments, losses};
}

// A record.get returns the stored paper including four fields written by import.rs.
function classify(batch, record, detail) {
  if (!detail) return 'created';
  const {origin, metadata} = detail;
  if (origin.libraryIdentity !== batch.libraryIdentity || origin.scope !== batch.scope) return 'SOURCE_IDENTITY_CONFLICT';
  if (record.sourceVersion < origin.sourceVersion) return 'SOURCE_VERSION_DOWNGRADE';
  if (record.sourceVersion > origin.sourceVersion) return 'updated';
  if (record.rawSha256 !== origin.rawSha256) return 'SOURCE_VERSION_CONFLICT';
  if (typeof detail.matchesMetadata === 'boolean') return detail.matchesMetadata ? 'unchanged' : 'NORMALIZATION_CONFLICT';
  const {id, key, source, ...fields} = metadata;
  return canonical(fields) === canonical(record.metadata) ? 'unchanged' : 'NORMALIZATION_CONFLICT';
}

export function previewConflicts(batch, details, binding = null, otherDois = []) {
  const existing = new Map(), dois = new Map();
  let bindingConflict = !!binding && (binding.libraryIdentity !== batch.libraryIdentity || binding.scope !== batch.scope);
  function count(doi) { if (doi) dois.set(doi, (dois.get(doi) ?? 0) + 1); }
  const keys = new Set(batch.records.map(r => r.sourceItemKey));
  for (const doi of otherDois) count(doi);
  for (const detail of details) {
    const {origin, metadata} = detail;
    if (origin.sourceId === batch.sourceId) {
      if (origin.libraryIdentity !== batch.libraryIdentity || origin.scope !== batch.scope) bindingConflict = true;
      check(!existing.has(origin.sourceItemKey), 'DUPLICATE_SNAPSHOT_KEY');
      existing.set(origin.sourceItemKey, detail);
      if (keys.has(origin.sourceItemKey)) continue;
    }
    count(doiOf(metadata.doi));
  }
  for (const record of batch.records) count(record.metadata.doi);
  return batch.records.map(record => {
    const {sourceItemKey, metadata} = record;
    const old = existing.get(sourceItemKey);
    const state = bindingConflict ? 'SOURCE_IDENTITY_CONFLICT' : classify(batch, record, old);
    return {sourceItemKey, title:metadata.title, state, paperId:old?.metadata.id ?? null,
      previousRevision:old?.revision ?? null, previousVersion:old?.origin.sourceVersion ?? null,
      sameDoiCandidate:dois.get(metadata.doi) > 1, blocked:!['created','updated','unchanged'].includes(state)};
  });
}

// Explicit, additive user action only. Resolve Zotero keys to local group IDs
// separately. Never infer a local group by name or use Zotero keys as group IDs.
export function organizationChanges(detail, mapping) {
  const {metadata, userTags, groupIds, revision, origin} = detail;
  check(mapping.sourceId === origin.sourceId && mapping.byKey instanceof Map, 'GROUP_MAP_SOURCE_MISMATCH');
  const tags = new Map(userTags.map(t => [normalizedTag(t.name), t.name]));
  for (const tag of metadata.tags) {
    if (!tags.has(normalizedTag(tag))) tags.set(normalizedTag(tag), tag);
  }
  const ids = new Set(groupIds), unresolved = [];
  for (const k of metadata.collections) {
    if (!mapping.byKey.has(k)) { unresolved.push(k); continue; }
    const id = mapping.byKey.get(k);
    check(text(id) && [...id].length <= 256 && !/\p{Cc}/u.test(id), 'INVALID_GROUP_ID');
    ids.add(id);
  }
  check(tags.size <= 100 && [...tags.values()].every(v => [...v].length <= 128 && !/\p{Cc}/u.test(v)) &&
    ids.size <= 100, 'ORGANIZATION_LIMIT');
  const paperId = metadata.id;
  const calls = [];
  if (tags.size > userTags.length) calls.push({op:'localLibrary.tags.set',
    args:{paperId, expectedRevision:revision, tags:[...tags.values()]}});
  if (ids.size > groupIds.length) calls.push({op:'localLibrary.memberships.set',
    args:{paperId, expectedRevision:revision + calls.length, groupIds:[...ids]}});
  return {calls, unresolved};
}
