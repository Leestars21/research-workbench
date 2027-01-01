import {engine,getStyle,localeHashes} from './styles.mjs';
import {protect,formatRows,serialize} from './output.mjs';

const validId = id => typeof id==='string' && /^[A-Za-z0-9._-]{1,256}$/.test(id);
const unique = ids => [...new Set(ids)];
const same = (a,b) => Array.isArray(a) && a.length===b.length && b.every((id,i)=>id===a[i]);
const fields = new Set(('id type title author editor issued accessed container-title volume issue page publisher '+
  'publisher-place DOI URL language version ISBN ISSN number').split(' '));
const maxBytes = 8*1024*1024;
export async function sha256(text) {
  const bytes = new TextEncoder().encode(text);
  if (bytes.length>maxBytes) throw Error('CSL_SIZE_LIMIT');
  const hash = await crypto.subtle.digest('SHA-256',bytes);
  return [...new Uint8Array(hash)].map(x=>x.toString(16).padStart(2,'0')).join('');
}
function prepare(selectedIds, input) {
  if (!Array.isArray(selectedIds) || !selectedIds.length || selectedIds.length>1000 || !selectedIds.every(validId))
    throw Error('CSL_INVALID_SELECTION');
  const ids = unique(selectedIds);
  const clusters = input===undefined ? [{id:'C1',citationItems:ids.map(id=>({id}))}] : input;
  if (!Array.isArray(clusters) || !clusters.length || clusters.length>1000) throw Error('CSL_INVALID_CLUSTERS');
  const seen = new Set(), cited = new Set();
  let count=0;
  const clean = clusters.map(({id,citationItems})=>{
    if (!validId(id) || seen.has(id) || !Array.isArray(citationItems) || !citationItems.length)
      throw Error('CSL_INVALID_CLUSTER');
    seen.add(id);
    return {id,citationItems:citationItems.map(item=>{
      if (++count>10000 || !validId(item.id) || Object.keys(item).some(k=>!['id','locator','label'].includes(k)))
        throw Error('CSL_INVALID_CITE');
      cited.add(item.id);
      if (item.locator===undefined && item.label===undefined) return {id:item.id};
      if (typeof item.locator!=='string' || !item.locator.trim() || item.locator.length>128 ||
          /[\u0000-\u001f]/.test(item.locator) || !['page','chapter','section','paragraph'].includes(item.label))
        throw Error('CSL_INVALID_LOCATOR');
      return {id:item.id,locator:item.locator,label:item.label};
    })};
  });
  if (cited.size!==ids.length || !ids.every(id=>cited.has(id))) throw Error('CSL_SCOPE_MISMATCH');
  return {ids,clusters:clean,order:[...cited]};
}

// getRaw is bound to one workspace. Only the A+C normalized snapshot reaches the runtime.
export async function preview({selectedIds,clusters:input,style:key,locale}, {getRaw,render},signal) {
  signal?.throwIfAborted();
  const style=getStyle(key);
  locale ??= style.locale;
  if (!Object.hasOwn(localeHashes,locale)) throw Error('CSL_LOCALE_UNAVAILABLE');
  const {ids,clusters,order}=prepare(selectedIds,input);
  const raw=await getRaw('localLibrary.export.preview',{
    contractVersion:1,format:'csl-json',selectedIds:[...selectedIds],
  });
  signal?.throwIfAborted();
  if (raw.contractVersion!==1 || raw.format!=='csl-json' || !same(raw.selectedIds,ids) ||
      !Array.isArray(raw.losses) || !Array.isArray(raw.duplicateSelectedIds) ||
      typeof raw.content!=='string' || await sha256(raw.content)!==raw.contentSha256)
    throw Error('CSL_INVALID_SNAPSHOT');
  const items=JSON.parse(raw.content);
  if (!Array.isArray(items) || !same(items.map(i=>i.id),ids) || items.some(item=>
      !item.title || !item.type || Object.keys(item).some(k=>!fields.has(k)))) throw Error('CSL_INVALID_RECORDS');
  const records=new Map(items.map(item=>[item.id,item]));
  const request=protect({style:key,locale,clusters,items:order.map(id=>records.get(id))});
  signal?.throwIfAborted();
  const result=await render(request,signal);
  signal?.throwIfAborted();
  if (result.styleSha256!==style.sha256 || 'citeproc-lua@'+result.engine!==engine || result.locale!==locale ||
      !same(result.citations.map(row=>row.id),clusters.map(c=>c.id)) ||
      !same(result.bibliography.map(row=>row.id).sort(),[...ids].sort())) throw Error('CSL_INVALID_RESULT');
  const bibliography=formatRows(result.bibliography);
  const citation=formatRows(result.citations);
  const notices = [];
  if (result.sortWarning) notices.push(locale+' 缺少对应排序规则，请复核排序。');
  if (raw.duplicateSelectedIds.length) notices.push('重复选择已合并 '+raw.duplicateSelectedIds.length+' 次。');
  for (const row of bibliography) {
    const item=records.get(row.id);
    for (const field of ['number','DOI','version','URL']) {
      if (item[field] && !row.text.includes(item[field])) notices.push(row.id+' 书目中未逐字显示 '+field+'。');
    }
  }
  return Object.freeze({style,locale,engine,sourceSha256:raw.contentSha256,
    bibliography,citation,notices:Object.freeze(notices),losses:structuredClone(raw.losses)});
}

export async function fileFor(preview, kind, format) {
  if (kind!=='bibliography' && kind!=='citation') throw Error('CSL_INVALID_KIND');
  const content=serialize(preview[kind],format);
  return Object.freeze({name:kind+'-'+preview.style.key+'.'+format,content,sha256:await sha256(content)});
}
