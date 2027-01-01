// Browser File + Web Crypto only. No path, network or Zotero client.
const utf8 = new TextEncoder();
const uriPattern = /^https?:[/][/](?:www[.])?zotero[.]org[/](users[/](?:local[/][a-zA-Z0-9_-]{1,64}|[1-9]\d{0,15})|groups[/][1-9]\d{0,15})[/]items[/]([A-Z0-9]{8})[/]?$/;
export function check(ok, code) {
  if (!ok) throw new Error(code);
}
export const bytes = s => utf8.encode(s).length;
export const canonical = value => JSON.stringify(value, (_, v) =>
  v && typeof v === 'object' && !Array.isArray(v)
    ? Object.fromEntries(Object.keys(v).sort().map(k => [k, v[k]])) : v);
export async function sha256(text) {
  const digest = await crypto.subtle.digest('SHA-256', utf8.encode(text));
  return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
}
function object(v) {
  check(v && typeof v === 'object' && !Array.isArray(v), 'EXPECTED_OBJECT');
  return v;
}
export function list(v) {
  if (v === undefined) return [];
  check(Array.isArray(v), 'EXPECTED_ARRAY');
  return v;
}
function key(v) {
  check(typeof v === 'string' && /^[A-Z0-9]{8}$/.test(v), 'MISSING_OR_INVALID_ZOTERO_KEY');
  return v;
}
function agree(values, code) {
  const unique = new Set(values.filter(v => v !== undefined));
  check(unique.size <= 1, code);
  return unique.values().next().value;
}
function libraryScope(library) {
  if (library === undefined) return;
  const {type, id} = object(library);
  check((type === 'user' || type === 'group') && Number.isSafeInteger(id) &&
    (id > 0 || (type === 'user' && id === 0)), 'INVALID_LIBRARY');
  return type + 's/' + id;
}
function identify(row, data, csl = false) {
  const uri = agree([row.uri, data.uri, csl ? data.id : undefined], 'URI_MISMATCH');
  const match = uri === undefined ? null : typeof uri === 'string' && uriPattern.exec(uri);
  check(uri === undefined || match, 'UNSUPPORTED_ZOTERO_URI');
  const itemKey = key(agree([row.key, data.key, data.itemKey, match?.[2]], 'ITEM_KEY_MISMATCH'));
  const itemVersion = csl ? undefined : agree([row.version, data.version], 'VERSION_MISMATCH');
  check(itemVersion === undefined || Number.isSafeInteger(itemVersion) && itemVersion >= 0, 'INVALID_SOURCE_VERSION');
  const scope = agree([libraryScope(row.library), libraryScope(data.library), match?.[1]], 'LIBRARY_MISMATCH');
  return {itemKey, scope, itemVersion};
}

// Check object keys before JSON.parse collapses duplicates, and bound nesting.
function decode(text) {
  const stack = [];
  let tokens = 0;
  for (const match of text.matchAll(/"(?:[^"\\]|\\.)*"|[{}\[\],]/gu)) {
    check(++tokens <= 80000, 'JSON_TOO_COMPLEX');
    const token = match[0];
    if (token === '{' || token === '[') {
      stack.push(token === '{' ? new Set() : null);
      check(stack.length <= 40, 'JSON_TOO_DEEP');
    } else if (token === '}' || token === ']') stack.pop();
    else if (token.startsWith('"')) {
      const name = JSON.parse(token);
      check(!/[\uD800-\uDFFF]/u.test(name), 'INVALID_UNICODE');
      if (stack.at(-1) && /^\s*:/.test(text.slice(match.index + token.length))) {
        check(!stack.at(-1).has(name), 'DUPLICATE_JSON_FIELD');
        stack.at(-1).add(name);
      }
    }
  }
  return JSON.parse(text, (_, v) => {
    if (typeof v === 'number') check(Number.isFinite(v) && Math.abs(v) <= Number.MAX_SAFE_INTEGER, 'UNSAFE_NUMBER');
    return v;
  });
}

function collectionIndex(definitions, acceptScope, note) {
  const entries = Array.isArray(definitions) ? definitions.map(row => [undefined, row])
    : Object.entries(object(definitions === undefined ? {} : definitions));
  check(entries.length <= 1000, 'TOO_MANY_COLLECTIONS');
  const groups = new Map();
  for (const [id, row] of entries) {
    const data = object(object(row).data ?? row);
    // Collection envelopes and their nested data must agree before membership is linked.
    acceptScope(agree([libraryScope(row.library), libraryScope(data.library)], 'LIBRARY_MISMATCH'));
    const k = key(agree([id, row.key, data.key], 'COLLECTION_KEY_MISMATCH'));
    const parent = agree([data.parentCollection, data.parent], 'COLLECTION_PARENT_MISMATCH');
    check(!groups.has(k) && typeof data.name === 'string' && data.name.trim() && !/\p{Cc}/u.test(data.name), 'INVALID_COLLECTION');
    groups.set(k, {key:k, name:data.name, parentKey:parent == null || parent === false ? null : key(parent),
      members:list(data.items).map(key)});
  }
  for (const group of groups.values()) {
    const visited = new Set();
    for (let cur = group; cur; cur = groups.get(cur.parentKey)) {
      check(!visited.has(cur.key), 'COLLECTION_CYCLE');
      visited.add(cur.key);
    }
    if (group.parentKey && !groups.has(group.parentKey)) note(group.key, 'PARENT_COLLECTION_NOT_SUPPLIED');
  }
  return groups;
}

export async function readSelected(file, options = {}) {
  check(file instanceof File && /[.]json$/i.test(file.name), 'SELECT_ZOTERO_JSON_FILE');
  check(file.size > 0 && file.size <= 2 * 1024 * 1024, 'INVALID_FILE_SIZE');
  let input;
  try {
    input = decode(new TextDecoder('utf-8', {fatal:true}).decode(await file.arrayBuffer()));
  } catch (error) {
    if (error instanceof SyntaxError || error instanceof TypeError) throw new Error('INVALID_UTF8_OR_JSON');
    throw error;
  }
  const bundle = !Array.isArray(input) && Array.isArray(object(input).items);
  const rows = bundle ? input.items : Array.isArray(input) ? input : [input];
  check(rows.length > 0 && rows.length <= 1000, 'INVALID_ROW_COUNT');
  const scopes = new Set(), papers = new Map(), children = new Set();
  const attachments = [], losses = [];
  const note = (sourceItemKey, code) => losses.push({sourceItemKey, code});
  const acceptScope = scope => { if (scope !== undefined) scopes.add(scope); };
  const sharedScope = bundle ? libraryScope(input.library) : undefined;
  acceptScope(sharedScope);
  const groups = collectionIndex(bundle ? input.collections : undefined, acceptScope, note);
  const unused = id => check(!children.has(id) && !papers.has(id), 'DUPLICATE_INPUT_KEY');
  function addAttachment(row, parent) {
    const data = object(object(row).data ?? row);
    check(!data.itemType || data.itemType === 'attachment', 'INVALID_ATTACHMENT');
    const {itemKey, scope, itemVersion} = identify(row, data);
    acceptScope(scope);
    unused(itemKey);
    children.add(itemKey);
    const owner = agree([parent, data.parentItem], 'ATTACHMENT_PARENT_MISMATCH');
    attachments.push({sourceItemKey:owner == null ? null : key(owner), sourceAttachmentKey:itemKey,
      sourceVersion:itemVersion ?? null, isPdf:data.contentType === 'application/pdf', state:'awaiting-user-selection'});
  }
  let unscoped = false;
  for (const row of rows) {
    const data = object(object(row).data ?? row);
    if (data.itemType === 'attachment') { addAttachment(row); continue; }
    const csl = !data.itemType && typeof data.type === 'string' && typeof data.id === 'string';
    const {itemKey, itemVersion, scope} = identify(row, data, csl);
    acceptScope(scope);
    unused(itemKey);
    if (['note','annotation'].includes(data.itemType)) {
      children.add(itemKey);
      note(itemKey, 'NOTE_OR_ANNOTATION_NOT_IMPORTED');
      continue;
    }
    check(!data.deleted && !data.parentItem && typeof (csl ? data.type : data.itemType) === 'string' &&
      (csl ? data.type : data.itemType).trim(), 'UNSUPPORTED_ITEM');
    if (!scope && !sharedScope) unscoped = true;
    if (itemVersion === undefined) {
      check(options.allowUnversioned === true, 'SOURCE_VERSION_REQUIRED');
      note(itemKey, 'UNVERSIONED_BASELINE_ZERO');
    }
    if (csl) note(itemKey, 'CSL_LIMITED_SOURCE_FIELDS');
    papers.set(itemKey, {itemKey, itemVersion, data, csl, collections:new Set(list(data.collections).map(key))});
    for (const child of list(data.attachments)) addAttachment(child, itemKey);
    if (data.notes?.length || data.annotations?.length) note(itemKey, 'NOTE_OR_ANNOTATION_NOT_IMPORTED');
  }
  check(papers.size >= 1 && papers.size <= 100, 'RECORDS_MUST_BE_1_TO_100');
  check(scopes.size <= 1 && !(scopes.size && unscoped), 'MIXED_LIBRARIES');
  const scope = scopes.values().next().value ?? 'users/0';
  if (scope === 'users/0') {
    check(typeof options.localId === 'string' && /^[A-Za-z0-9_-]{1,64}$/.test(options.localId), 'LOCAL_LIBRARY_ID_REQUIRED');
  }
  const identity = 'zotero:' + (scope === 'users/0' ? 'profile/' + options.localId : scope);
  const source = {contractVersion:1, sourceId:identity, libraryIdentity:identity, scope};
  for (const group of groups.values()) {
    for (const member of group.members) {
      if (papers.has(member)) papers.get(member).collections.add(group.key);
      else note(group.key, 'COLLECTION_MEMBER_OUTSIDE_SELECTION');
    }
  }
  for (const item of papers.values()) {
    if ([...item.collections].some(k => !groups.has(k))) note(item.itemKey, 'COLLECTION_KEYS_ONLY');
  }
  for (const ref of attachments) {
    if (!papers.has(ref.sourceItemKey)) note(ref.sourceAttachmentKey, 'ATTACHMENT_PARENT_OUTSIDE_SELECTION');
  }
  return {source, papers:[...papers.values()], collections:[...groups.values()], attachments, losses};
}
