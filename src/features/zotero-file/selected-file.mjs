import {canonical, check, sha256} from './parser.mjs';
import {parseZoteroFile, previewConflicts} from './adapter.mjs';

// Call directly inside the user's click handler. Cancel never starts an import.
export function chooseZoteroFile() {
  return new Promise(resolve => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.json,application/json';
    input.multiple = false;
    input.addEventListener('cancel', () => resolve(null), {once:true});
    input.addEventListener('change', () => resolve(input.files?.[0] ?? null), {once:true});
    input.click();
  });
}

// One read snapshot per preview or recheck, bounded by the selected identities.
async function inspect(batch, call) {
  const keys = batch.records.map(r => r.sourceItemKey);
  const dois = [...new Set(batch.records.map(r => r.metadata.doi).filter(Boolean))];
  const snapshot = await call('localLibrary.import.inspect', {sourceId:batch.sourceId,keys,dois});
  const {binding, matches, otherDois} = snapshot;
  check(snapshot.sourceId === batch.sourceId && (binding === null ||
    (binding?.libraryIdentity && binding?.scope)) && Array.isArray(matches) &&
    Array.isArray(otherDois) && otherDois.every(doi => dois.includes(doi)), 'STALE_DETAIL');
  const details = [];
  for (const item of matches) {
    const record = batch.records.find(r => r.sourceItemKey === item.sourceItemKey);
    check(binding && record && item.paperId && Number.isSafeInteger(item.revision) && item.revision > 0 &&
      Number.isSafeInteger(item.sourceVersion) && item.sourceVersion >= 0 && /^[a-f0-9]{64}$/.test(item.rawSha256) &&
      /^[a-f0-9]{64}$/.test(item.metadataSha256), 'STALE_DETAIL');
    details.push({origin:{...binding,sourceId:batch.sourceId,sourceItemKey:item.sourceItemKey,
      sourceVersion:item.sourceVersion,rawSha256:item.rawSha256},revision:item.revision,
      metadata:{id:item.paperId},matchesMetadata:item.metadataSha256 === await sha256(canonical(record.metadata))});
  }
  return previewConflicts(batch, details, binding, otherDois);
}

export async function prepareZoteroImport(file, {workspaceId, callInWorkspace, localId, allowUnversioned}) {
  check(typeof workspaceId === 'string' && workspaceId && typeof callInWorkspace === 'function', 'WORKSPACE_REQUIRED');
  const parsed = await parseZoteroFile(file, {localId, allowUnversioned});
  return prepareImportBatch(parsed, {workspaceId,callInWorkspace});
}

// All three file formats share inspection, confirmation and post-commit binding checks.
export async function prepareImportBatch({batch, collections, attachments, losses}, {workspaceId, callInWorkspace}) {
  check(typeof workspaceId === 'string' && workspaceId && typeof callInWorkspace === 'function', 'WORKSPACE_REQUIRED');
  const call = (op,args) => callInWorkspace(workspaceId, op, args);
  const rows = await inspect(batch, call);
  const blocked = rows.some(row => row.blocked);
  const fingerprint = await sha256(canonical({workspaceId,batch,rows,collections,attachments,losses}));
  let submitted = false;
  // Keep the actual batch private. The preview can be rendered as plain text.
  const preview = structuredClone({sourceId:batch.sourceId, scope:batch.scope, collections, attachments, losses,
    rows:rows.map((row,i) => ({...row, metadata:batch.records[i].metadata, sourceVersion:batch.records[i].sourceVersion})),
    blocked, planHash:fingerprint});
  async function commit(confirmedHash) {
    check(!blocked, 'BLOCKED_CONFLICT');
    check(!submitted && confirmedHash === fingerprint, 'PREVIEW_CONFIRMATION_REQUIRED');
    submitted = true;
    check(canonical(rows) === canonical(await inspect(batch, call)), 'PREVIEW_STALE');
    const result = await call('localLibrary.import', batch);
    check(result?.state === 'committed' && result.contractVersion === 1 &&
      result.items?.length === batch.records.length, 'CHECK_COMMIT_RESULT');
    // Unchanged responses have no key. Validate order against record.get before offering organization.
    const bindings = [];
    for (const [i, item] of result.items.entries()) {
      const expected = batch.records[i];
      check(item.paperId && item.state === rows[i].state && ['created','updated','unchanged'].includes(item.state) && (!rows[i].paperId || item.paperId === rows[i].paperId) && (item.sourceItemKey === expected.sourceItemKey ||
        (item.state === 'unchanged' && item.sourceItemKey === undefined)), 'CHECK_COMMIT_RESULT');
      const detail = await call('localLibrary.record.get', {paperId:item.paperId});
      const {origin} = detail;
      check(Number.isSafeInteger(detail.revision) && detail.revision > 0 &&
        detail.metadata.id === item.paperId && origin.sourceId === batch.sourceId &&
        origin.sourceItemKey === expected.sourceItemKey && origin.sourceVersion === expected.sourceVersion &&
        origin.libraryIdentity === batch.libraryIdentity && origin.scope === batch.scope &&
        origin.rawSha256 === expected.rawSha256, 'CHECK_COMMIT_RESULT');
      bindings.push({paperId:item.paperId, sourceItemKey:origin.sourceItemKey, state:item.state, revision:detail.revision, rawSha256:origin.rawSha256});
    }
    return bindings;
  }
  return {preview, commit};
}

export {organizationChanges} from './adapter.mjs';

// User-approved keys only. A has no source-collection mapping table. Resolve a
// child's parent from prior group receipts, never from names or implicit paths.
export function selectedGroups(preview, mapping, selectedKeys) {
  check(preview.sourceId === mapping.sourceId && mapping.byKey instanceof Map, 'GROUP_MAP_SOURCE_MISMATCH');
  const byKey = new Map(preview.collections.map(group => [group.key, group]));
  const selected = new Set(selectedKeys), pending = new Set(), ready = new Set(), ordered = [];
  function visit(key) {
    if (ready.has(key)) return;
    check(!pending.has(key), 'COLLECTION_CYCLE');
    const group = byKey.get(key);
    check(group && selected.has(key) && !mapping.byKey.has(key), 'EXPLICIT_GROUP_MAPPING_REQUIRED');
    check(typeof group.name === 'string' && group.name.trim() && [...group.name].length <= 128 &&
      !/\p{Cc}/u.test(group.name), 'INVALID_GROUP_NAME');
    pending.add(key);
    if (group.parentKey && !mapping.byKey.has(group.parentKey)) visit(group.parentKey);
    pending.delete(key);
    ready.add(key);
    ordered.push({sourceId:preview.sourceId, key, name:group.name, parentKey:group.parentKey});
  }
  for (const key of selected) visit(key);
  return ordered;
}

// Produce one call at a time. The host stores each returned ID under its source key.
export function groupCreation(group, mapping) {
  check(group.sourceId === mapping.sourceId && mapping.byKey instanceof Map, 'GROUP_MAP_SOURCE_MISMATCH');
  check(!mapping.byKey.has(group.key), 'COLLECTION_ALREADY_MAPPED');
  const parentId = group.parentKey ? mapping.byKey.get(group.parentKey) : null;
  check(!group.parentKey || typeof parentId === 'string' && parentId.trim() && [...parentId].length <= 256 &&
    !/\p{Cc}/u.test(parentId), 'PARENT_NOT_MAPPED');
  return {op:'localLibrary.groups.create', args:{name:group.name, parentId}};
}
