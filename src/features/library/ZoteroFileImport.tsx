import { useEffect, useRef, useState } from "react";
import { callInWorkspace, getWorkspaceIdentity } from "../../shared/api";
import { Button, Select } from "../../shared/ui";
import { ImportSourceFields, emptySource } from "./ImportSourceFields";
import { chooseImportFile, prepareSelected, type FileSource, type Problem } from "../citation-file/selected-file.mjs";
import { localAuthors } from "./local-library-service";
import { groupPaths } from "./LocalLibraryEditors";
import type { Group } from "./local-library-service";
import {
  type prepareZoteroImport, selectedGroups, groupCreation, organizationChanges,
  type GroupMapping, type MigrationPreview,
} from "../zotero-file/selected-file.mjs";

type Plan = Awaited<ReturnType<typeof prepareZoteroImport>>;
type Bound = Awaited<ReturnType<Plan["commit"]>>;
type Props = { workspaceId: string; onFinish: (message: string, changed: boolean) => void };
const labels: Record<string, string> = {
  LIBRARY_MISMATCH: "集合或条目的内外库标识不一致，请核对导出文件",
  INVALID_LIBRARY: "导出文件中的库标识无效", FORMAT_MISMATCH: "所选文件与当前格式不符，请重新选择",
  INVALID_SOURCE_VERSION: "修订号应为非负整数，请检查后重新预览",
  ORIGINAL_LIBRARY_AND_REVISION_NOT_IN_EXCHANGE_FORMAT: "来源库及修订号由本次导入指定",
  NO_EMBEDDED_ITEM_ID: "原记录没有稳定条目键", USER_ASSIGNED_ITEM_ID: "已采用手动指定的固定号码",
  EXPLICIT_BASELINE_ZERO: "按版本 0 建立基线", RIS_SN_KIND_UNKNOWN_RAW_ONLY: "SN 无法区分书号和刊号，仅留原值",
  UNMAPPED_FIELDS_RAW_ONLY: "未映射字段仅存入快照", GENERIC_TYPE_ORIGINAL_UNCERTAIN: "原始类型不确定，按通用文章保留",
  ATTACHMENT_REFERENCE_REDACTED: "已排除附件路径", TEX_COMMAND_LITERAL: "未识别的 TeX 指令按文本保留",
  RIS_TRAILING_COMMA_LITERAL: "末尾逗号按机构名称处理", UNSTRUCTURED_NAME_AS_LITERAL: "未拆分姓名",
  NAME_PARTICLES_NOT_RECOVERABLE: "无法可靠恢复姓名前缀", BIB_DAY_AND_ACCESS_DATE_MAY_BE_LOST: "可能缺少出版日和访问日期",
  C7_OR_EID_AS_ARTICLE_NUMBER: "C7 或 eid 按文章号处理", BIB_NUMBER_AS_ISSUE_BY_C_CONTRACT: "number 按期号处理",
  URL_RAW_ONLY: "网址仅保留在快照中", KEYWORD_SEPARATORS_ASSUMED: "按逗号或分号分隔关键词",
  MULTIPLE_VALUES_FIRST_PROJECTED: "字段有多值，仅展示首项", END_PAGE_WITHOUT_START_RAW_ONLY: "缺少起页，末页仅保留在快照中",
  UNPARSED_DATE_COMPONENT_RAW_ONLY: "无法解析的日期仅保留在快照中", ACCESS_DATE_RAW_ONLY: "访问日期仅保留在快照中",
  FILE_READ_OR_UTF8_ERROR: "请选取可读的 UTF-8 文件", FILE_SIZE_OUT_OF_RANGE: "请选择不超过 2 MiB 的非空文件",
  TOO_MANY_RECORDS: "每批最多 100 条，请减少条目", BATCH_TOO_LARGE: "整批请求超过 1 MiB，请减少条目",
  created: "新增", updated: "更新", unchanged: "内容相同", SOURCE_VERSION_DOWNGRADE: "来源版本较旧",
  SOURCE_VERSION_CONFLICT: "同版本内容有变化", NORMALIZATION_CONFLICT: "同版本题录字段有变化",
  SOURCE_IDENTITY_CONFLICT: "来源身份冲突", CREATOR_RAW_ONLY: "部分责任者仅保留在快照中",
  CSL_KEYWORDS_RAW_ONLY: "关键词不自动转为用户标签", DATE_RAW_ONLY: "日期仅保留在快照中",
  URL_OMITTED: "已省略不适用的网址", NON_BIBLIOGRAPHIC_FIELDS_EXCLUDED: "已排除附件、路径等非题录字段",
  COLLECTION_KEYS_ONLY: "仅有集合键，没有集合定义", COLLECTION_MEMBER_OUTSIDE_SELECTION: "部分集合成员不在本批次",
  ATTACHMENT_PARENT_OUTSIDE_SELECTION: "附件所属题录不在本批次", NOTE_OR_ANNOTATION_NOT_IMPORTED: "笔记或批注未导入",
  UNVERSIONED_BASELINE_ZERO: "未提供修订号，按版本 0 处理", CSL_LIMITED_SOURCE_FIELDS: "CSL 仅保留支持的字段",
  PARENT_COLLECTION_NOT_SUPPLIED: "缺少父集合定义", LOCAL_LIBRARY_ID_REQUIRED: "请填写固定的本地库标识后重新选择",
  SOURCE_VERSION_REQUIRED: "文件缺少修订号，请核对是否接受版本 0 后重新选择",
  INVALID_FILE_SIZE: "请选择不超过 2 MiB 的非空文件", MIXED_LIBRARIES: "请每次只选择一个库的题录",
  EXPLICIT_GROUP_MAPPING_REQUIRED: "请先为父集合选择已有分组或新建分组",
  PREVIEW_STALE: "来源或本地修订已变化，请重新预览", REVISION_CONFLICT: "本地整理发生版本冲突",
  ORGANIZATION_LIMIT: "添加后将超过标签或分组上限", RECORDS_MUST_BE_1_TO_100: "每批支持 1 至 100 条父题录",
};
function reviewMessage(error: unknown) {
  const code = error instanceof Error ? error.message : String(error);
  if (code.startsWith("RIS_")) return "RIS 记录结构不完整，请检查 TY、ER 和字段行";
  if (code.startsWith("BIB_")) return "无法读取 BibTeX，请检查括号、引号、重复字段或不支持的宏";
  return labels[code] || "无法核对文件或操作结果，请确认文件格式、来源标识和版本后重新预览";
}
function Review({ preview }: { preview: MigrationPreview }) {
  return <>
    <p>来源 {preview.sourceId} · {preview.scope} · {preview.rows.length} 篇</p>
    {preview.blocked && <p role="alert">存在来源或版本冲突，整批暂停。请核对文件后重新选择。</p>}
    {preview.rows.map(row => <article key={row.sourceItemKey}>
      <strong>{row.title}</strong> · {labels[row.state] || row.state}
      <p>{row.sourceItemKey} · 来源版本 {row.sourceVersion} · 已有版本 {row.previousVersion ?? "无"}</p>
      <p>作者 {localAuthors(row.metadata.authors) || "未提供"} · DOI {row.metadata.doi || "未提供"}</p>
      {row.sameDoiCandidate && <p className="ll-losses">同 DOI 候选，按来源与条目键分别保留</p>}
      <p>来源标签 {row.metadata.tags.join("、") || "无"} · 集合 {row.metadata.collections.join("、") || "无"}</p>
    </article>)}
    {!!preview.collections.length && <details><summary>来源集合（{preview.collections.length}）</summary>
      {preview.collections.map(g => <p key={g.key}>{g.name} · {g.key} · 父集合 {g.parentKey || "无"}</p>)}</details>}
    <details open={!!preview.losses.length}><summary>导入字段与损失（{preview.losses.length}）</summary>
      {preview.losses.map(({sourceItemKey, code, fields}, i) => <p key={i}>{sourceItemKey} · {labels[code] || code}{fields?.length ? "（" + fields.join("、") + "）" : ""}</p>)}</details>
    {!!preview.attachments.length && <details open><summary>附件仅供核对，需另行选择（{preview.attachments.length}）</summary>
      {preview.attachments.map((a,i) => "field" in a
        ? <p key={i}>{a.sourceItemKey} · {a.field} · 等待另行选择附件</p>
        : <p key={a.sourceAttachmentKey}>{a.sourceItemKey ?? "未绑定"} → {a.sourceAttachmentKey} · {a.isPdf ? "PDF" : "其他附件"} · 版本 {a.sourceVersion ?? "未知"}</p>)}</details>}
  </>;
}

export default function ZoteroFileImport({workspaceId, onFinish}: Props) {
  const [source, setSource] = useState<FileSource>(() => emptySource());
  const [file, setFile] = useState<File>();
  const [problems, setProblems] = useState<Problem[]>([]);
  const [plan, setPlan] = useState<Plan>();
  const [reviewed, setReviewed] = useState(false);
  const [bound, setBound] = useState<Bound>();
  const [catalog, setCatalog] = useState<Group[]>([]);
  const [choices, setChoices] = useState<Record<string,string>>({});
  const [tags, setTags] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [stopped, setStopped] = useState(false);
  const live = useRef(true), running = useRef(false), changed = useRef(false);
  useEffect(() => {
    live.current = true;
    const invalidate = () => { live.current = false; };
    window.addEventListener("rwb-feedback-workspace-changed", invalidate);
    return () => { invalidate(); window.removeEventListener("rwb-feedback-workspace-changed", invalidate); };
  }, []);
  function current() { return live.current && getWorkspaceIdentity() === workspaceId; }
  async function call(id: string, op: string, args: Record<string,unknown>) {
    if (!current() || id !== workspaceId) throw Error("STALE_WORKSPACE");
    if (op === "localLibrary.import") changed.current = true;
    const result = await callInWorkspace(id,op,args);
    if (!current()) throw Error("STALE_WORKSPACE");
    return result;
  }
  async function run(work: () => Promise<void>) {
    if (!current() || running.current || stopped) return;
    running.current = true;
    setBusy(true); setError("");
    try { await work(); }
    catch (reason) {
      if (!current()) return;
      if (changed.current) setStopped(true);
      else { setPlan(undefined); setReviewed(false); }
      setError(reviewMessage(reason) + (changed.current ? "。已停止后续操作，已完成的步骤会保留。请返回本地库刷新核对。" : "。"));
    } finally { running.current = false; if (current()) setBusy(false); }
  }
  function reset() { setPlan(undefined); setReviewed(false); setError(""); }
  function changeSource(next: FileSource) {
    reset();
    if (source.format !== next.format) { setFile(undefined); setProblems([]); }
    setSource(next);
  }
  async function previewFile(selected: File, values: FileSource) {
    reset(); setProblems([]);
    const next = await prepareSelected(selected,values,{workspaceId,callInWorkspace:call});
    if (current()) { setProblems(next.problems); setPlan(next.plan); }
  }
  async function choose() {
    const selected = await chooseImportFile(source.format);
    if (!selected || !current()) return;
    const next = {...source,manualKeys:new Map<string,string>()};
    setSource(next); setFile(selected);
    await previewFile(selected,next);
  }
  async function commit() {
    if (!plan || plan.preview.blocked || !reviewed || bound) return;
    const items = await plan.commit(plan.preview.planHash);
    if (!current()) return;
    setBound(items);
    const groups = await call(workspaceId,"localLibrary.groups.list",{});
    if (!Array.isArray(groups.items)) throw Error("GROUP_CATALOG");
    setCatalog(groups.items);
  }
  const preview = plan?.preview;
  const paths = groupPaths(catalog);
  const keys = [...new Set([...(preview?.collections.flatMap(g => g.parentKey ? [g.parentKey,g.key] : [g.key]) ?? []),
    ...(preview?.rows.flatMap(r => r.metadata.collections) ?? [])])];
  const definitions = new Map(preview?.collections.map(g => [g.key,g]));
  const mapping: GroupMapping = {sourceId:preview?.sourceId ?? "", byKey:new Map()};
  const create: string[] = [];
  for (const [key,value] of Object.entries(choices)) {
    if (value === "new") create.push(key);
    else if (value) mapping.byKey.set(key,value);
  }
  let order: ReturnType<typeof selectedGroups> = [], problem = "";
  if (preview && bound) {
    try { order = selectedGroups(preview,mapping,create); }
    catch (e) { problem = reviewMessage(e); }
  }
  async function organize() {
    if (!bound || !preview || problem) return;
    const groups: Group[] = (await call(workspaceId,"localLibrary.groups.list",{})).items;
    for (const id of mapping.byKey.values()) {
      const group = groups.find(g => g.id === id), original = catalog.find(g => g.id === id);
      if (!group || !original || group.revision !== original.revision || group.parentId !== original.parentId || group.name !== original.name) throw Error("REVISION_CONFLICT");
    }
    const details = [];
    for (const item of bound) {
      const detail = await call(workspaceId,"localLibrary.record.get",{paperId:item.paperId});
      if (detail.metadata.id !== item.paperId || detail.origin.sourceId !== preview.sourceId ||
          detail.origin.sourceItemKey !== item.sourceItemKey || detail.origin.rawSha256 !== item.rawSha256 ||
          !Number.isSafeInteger(item.revision) || detail.revision !== item.revision) throw Error("REVISION_CONFLICT");
      details.push(detail);
    }
    for (const group of order) {
      const {op,args} = groupCreation(group,mapping);
      const result = await call(workspaceId,op,args);
      if (!result.id || result.name !== args.name.trim() || result.parentId !== args.parentId || result.revision !== 1) throw Error("GROUP_RECEIPT");
      mapping.byKey.set(group.key,result.id);
    }
    for (const detail of details) {
      const metadata = tags ? detail.metadata : {...detail.metadata, tags:[]};
      for (const {op,args} of organizationChanges({...detail,metadata},mapping).calls) {
        const saved = await call(workspaceId,op,args);
        if (saved.paperId !== args.paperId || saved.revision !== args.expectedRevision + 1) throw Error("REVISION_CONFLICT");
      }
    }
    if (current()) onFinish("已核对 " + bound.length + " 篇题录，并保存所选整理项。",true);
  }
  return <section aria-label="文献文件导入" className="local-library library-table-workspace ll-zotero">
    <div className="ll-line"><h2>导入文献文件</h2>
      <Button small disabled={busy} onClick={() => onFinish(stopped ? "请核对实际保存结果。" : bound ? "已核对 " + bound.length + " 篇题录。" : "", changed.current)}>
        {bound || stopped ? "返回本地库" : "取消导入"}</Button></div>
    {error && <p role="alert">{error}</p>}
    {!bound && !stopped && <>
      <ImportSourceFields source={source} busy={busy} problems={problems} file={file} change={changeSource}
        choose={() => void run(choose)} retry={() => { if (file) void run(() => previewFile(file,source)); }} />
      {preview && <><Review preview={preview} />
        <label><input type="checkbox" checked={reviewed} disabled={busy || preview.blocked} onChange={e => setReviewed(e.target.checked)} /> 我已核对题录、版本和字段损失</label>
        <div><Button disabled={busy || preview.blocked || !reviewed} onClick={() => void run(commit)}>确认导入题录</Button></div>
      </>}
    </>}
    {bound && preview && <>
      <p role="status">已核对 {bound.length} 篇题录。可以直接返回本地库，或另行确认整理。</p>
      {!stopped && <><p>仅追加选中的标签与分组，保留本地已有关系。映射仅本次有效。整理逐项保存，遇到冲突即停止。</p>
        <label><input type="checkbox" checked={tags} disabled={busy} onChange={e => setTags(e.target.checked)} /> 添加本批来源标签</label>
        {keys.map(key => {
          const group = definitions.get(key);
          return <Select key={key} label={(group?.name || "未提供集合名") + " · " + key + (group?.parentKey ? " · 父组 " + group.parentKey : "")} value={choices[key] || ""} disabled={busy}
            onChange={e => setChoices({...choices,[key]:e.target.value})}>
            <option value="">跳过</option>{group && <option value="new">新建分组</option>}
            {catalog.map(g => <option key={g.id} value={g.id}>已有 · {paths.get(g.id)}</option>)}
          </Select>;
        })}
        {problem && <p role="alert">{problem}</p>}
        <div><Button disabled={busy || !!problem || (!tags && !create.length && !mapping.byKey.size)} onClick={() => void run(organize)}>确认添加标签与分组</Button></div>
      </>}
    </>}
    {busy && <p role="status">正在核对，请稍候…</p>}
  </section>;
}
