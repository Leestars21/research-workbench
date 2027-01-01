import { extractMetadata } from './vendor/metadata.mjs';
export const FORMAT = 'research-workbench.capture';
export const VERSION = 1;
export const MAX_FILE_BYTES = 1048576;
export const NORMALIZER_SHA256 = 'AC10049418138A4F4CE256A8AEE7AD34A208AFAC348140CC395D7A2941C75089';
export const PRODUCER = Object.freeze({ name: 'research-workbench-web-connector', version: '0.1.0', normalizerSha256: NORMALIZER_SHA256 });
const exactKeys = (value, keys) => value !== null && typeof value === 'object' && !Array.isArray(value)
  && Object.keys(value).length === keys.length && keys.every(k => Object.hasOwn(value,k));
function equivalent(a,b) {
  if (a === b) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object' || Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(b);
  return Object.keys(a).length === keys.length && keys.every(key => Object.hasOwn(a,key) && equivalent(a[key],b[key]));
}
const utf8Size = text => new TextEncoder().encode(text).byteLength;
const uuid = value => typeof value === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(value);
const timestamp = value => typeof value === 'string' && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(value) && Number.isFinite(Date.parse(value)) && new Date(value).toISOString() === value;
const metaKeys = new Set(['citation_title','citation_author','citation_date','citation_publication_date','citation_journal_title','citation_journal_abbrev','citation_doi','citation_pdf_url','citation_pdflink','dc.title','dcterms.title','dc.creator','dcterms.creator','dc.date','dcterms.issued','dc.identifier','dcterms.identifier']);
export const COLLECTION_WARNINGS = Object.freeze(['page-url-query-fragment-removed']);
function validatePayload(input) {
  if (!exactKeys(input,['pageUrl','documentTitle','meta','jsonLd']) || typeof input.pageUrl !== 'string' || typeof input.documentTitle !== 'string'
    || input.pageUrl.length > 2048 || input.documentTitle.length > 2048 || !Array.isArray(input.meta) || input.meta.length > 128
    || !Array.isArray(input.jsonLd) || input.jsonLd.length > 1) throw Error('invalid-payload');
  let page;
  try { page = new URL(input.pageUrl); } catch { throw Error('invalid-page'); }
  if (page.search || page.hash || page.username || page.password) throw Error('invalid-page');
  for (const entry of input.meta) if (!exactKeys(entry,['name','content']) || !metaKeys.has(entry.name) || typeof entry.content !== 'string' || entry.content.length > 4096) throw Error('invalid-meta');
  const allowed = new Set(['@type','headline','name','author','datePublished','identifier','isPartOf','propertyID','value','givenName','familyName']);
  let nodes = 0;
  function walk(value,depth = 0) {
    if (++nodes > 4096 || depth > 16) throw Error('jsonld-limit');
    if (typeof value === 'string') { if (value.length > 4096) throw Error('jsonld-limit'); return; }
    if (Array.isArray(value)) { if (value.length > 256) throw Error('jsonld-limit'); for (const v of value) walk(v,depth + 1); return; }
    if (!value || typeof value !== 'object' || Object.keys(value).length > 16 || Object.keys(value).some(k => !allowed.has(k))) throw Error('invalid-jsonld');
    for (const v of Object.values(value)) walk(v,depth + 1);
  }
  for (const block of input.jsonLd) { if (!Array.isArray(block)) throw Error('invalid-jsonld'); walk(block); }
  const result = extractMetadata(input);
  if (!result.csl.URL || result.issues.some(i => ['text-limit','structure-limit','evidence-limit','invalid-input-schema','non-json-data','unsafe-key'].includes(i.code))) throw Error('normalizer-limit-or-page');
  return result;
}
export function makeCapture(snapshot, { captureId, capturedAt }) {
  // The boundary is JSON transported from the isolated main frame, never host objects.
  if (!exactKeys(snapshot,['ok','payload','warnings']) || snapshot.ok !== true || !Array.isArray(snapshot.warnings)
    || snapshot.warnings.length > 1 || snapshot.warnings.some(v => !COLLECTION_WARNINGS.includes(v))) throw Error('invalid-snapshot');
  if (!uuid(captureId) || !timestamp(capturedAt)) throw Error('invalid-identity');
  const payload = JSON.parse(JSON.stringify(snapshot.payload));
  const result = validatePayload(payload);
  const capture = { format: FORMAT, schemaVersion: VERSION, captureId, capturedAt, producer: { ...PRODUCER },
    collection: { method: 'activeTab-main-frame', warnings: [...snapshot.warnings] }, input: payload, result, requiresReview: true };
  serializeCapture(capture);
  return capture;
}
export function serializeCapture(capture) {
  const text = JSON.stringify(capture,null,2) + '\n';
  if (text.length > MAX_FILE_BYTES || utf8Size(text) > MAX_FILE_BYTES) throw Error('file-too-large');
  return text;
}
export function parseCaptureFile(text) {
  if (typeof text !== 'string' || text.length > MAX_FILE_BYTES || utf8Size(text) > MAX_FILE_BYTES) throw Error('file-too-large');
  let value;
  try { value = JSON.parse(text); } catch { throw Error('invalid-json'); }
  if (!exactKeys(value,['format','schemaVersion','captureId','capturedAt','producer','collection','input','result','requiresReview'])
    || value.format !== FORMAT || value.schemaVersion !== VERSION || value.requiresReview !== true
    || !exactKeys(value.producer,['name','version','normalizerSha256']) || !equivalent(value.producer,PRODUCER)
    || !exactKeys(value.collection,['method','warnings']) || value.collection.method !== 'activeTab-main-frame') throw Error('unsupported-contract');
  const expected = makeCapture({ ok:true, payload:value.input, warnings:value.collection.warnings },value);
  // Treat untrusted metadata only as data, and recompute rather than trusting the supplied result.
  if (!equivalent(value.result,expected.result)) throw Error('result-mismatch');
  return expected;
}
export function captureFilename(capture) {
  return 'rwb-' + capture.capturedAt.slice(0,10) + '-' + capture.captureId + '.rwb-capture.json';
}
