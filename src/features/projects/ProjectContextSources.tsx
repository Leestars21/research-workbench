import { useEffect, useRef, useState } from "react";
import type { ProjectContextBundle, WorkbenchHost } from "../../shared/contracts";
import { projectFileLocation } from "./project-knowledge";
import { snapshotForAttachment } from "../../shared/source-version";
import { projectFileTarget, projectFileLink } from "./project-source";
import { callInWorkspace, getWorkspaceIdentity } from "../../shared/api";
import { createNoteMetadataVerifier, historicalNoteMetadataRequest } from "./project-note-metadata";

export const projectSourceLabels: Record<string, string> = {
  "project-metadata": "项目目标与结论", paper: "关联文献", note: "项目笔记", discussion: "保存讨论", "user-file": "项目资料",
};

/** Historical note excerpts are not links to the current editable note. */
function HistoricalNoteSource({ bundle, source, workspaceId, projectId }: {
  bundle: ProjectContextBundle; source: ProjectContextBundle["sources"][number]; workspaceId?: string; projectId?: string;
}) {
  const [, refresh] = useState(0);
  const verifier = useRef<ReturnType<typeof createNoteMetadataVerifier> | null>(null);
  if (!verifier.current) verifier.current = createNoteMetadataVerifier(getWorkspaceIdentity, callInWorkspace, () => refresh(value => value + 1));
  const check = verifier.current;
  check.scope(bundle, source, workspaceId === getWorkspaceIdentity() ? historicalNoteMetadataRequest(bundle, source, workspaceId, projectId) : undefined);
  useEffect(() => {
    check.activate();
    const switched = () => check.invalidate();
    window.addEventListener("rwb-feedback-workspace-changed", switched);
    return () => { window.removeEventListener("rwb-feedback-workspace-changed", switched); check.dispose(); };
  }, [check]);
  const verification = check.view();
  const statusText = {
    "metadata-matches": "当前版本元数据与保存时相符；未核验正文一致性。",
    changed: "当前版本元数据已变化；原保存片段保持不变。",
    unavailable: "此来源在当前项目中不可用；原保存片段保持不变。",
    unknown: "当前版本未核验。",
  };
  const version = source.version;
  const structured = version !== null && typeof version === "object" && !Array.isArray(version) ? version : undefined;
  const updatedAt = typeof structured?.updatedAt === "string" && structured.updatedAt.trim() ? structured.updatedAt : undefined;
  const lifecycle = typeof structured?.lifecycle === "string" ? structured.lifecycle : undefined;
  const legacyVersion = typeof version === "string" && version.trim() || typeof version === "number" && Number.isFinite(version);
  const fingerprint = typeof source.contentFingerprint === "string" && /^[0-9a-fA-F]{64}$/.test(source.contentFingerprint) ? source.contentFingerprint : undefined;
  return <>
    <p>任务保存时提供的笔记片段，不代表当前笔记全文。</p>
    {verification.eligible && <button disabled={verification.pending} onClick={() => void check.verify()}>核验当前版本元数据</button>}
    <p role="status">{verification.pending ? "正在核验当前版本元数据。" : statusText[verification.status]}</p>
    {legacyVersion && <p>保存时记录的旧格式版本：{version}</p>}
    <p>保存时更新时间：{updatedAt ?? "未记录或未知"}</p>
    <p>保存时生命周期标记：{lifecycle === undefined ? "未记录或未知" : lifecycle === "" ? "空标记（无已记录的生命周期变更）" : lifecycle}</p>
    {fingerprint && <p>保存时内容指纹：{fingerprint}</p>}
    <p>如需打开当前笔记（非历史原文），请从项目笔记列表另行打开。</p>
  </>;
}

/** Keeps local knowledge and verified PDF evidence distinct in the source viewer. */
export default function ProjectContextSources({ bundle, host, historical = false, reveal, citedReferences, workspaceId, projectId }: {
  bundle: ProjectContextBundle; host: Pick<WorkbenchHost, "openPaper" | "openAttachment"> & Partial<Pick<WorkbenchHost, "openNote" | "openLink">>; historical?: boolean; reveal?: { reference: string; at: number }; citedReferences?: string[]; workspaceId?: string; projectId?: string;
}) {
  const element = useRef<HTMLElement>(null);
  useEffect(() => {
    if (!reveal || !/^P\d{1,4}$/.test(reveal.reference)) return;
    const passage = element.current?.querySelector<HTMLElement>(`[data-reference="${reveal.reference}"]`);
    if (!passage) return;
    for (let parent = passage.parentElement; parent; parent = parent.parentElement) if (parent instanceof HTMLDetailsElement) parent.open = true;
    passage.scrollIntoView({ block: "nearest" });
  }, [reveal?.reference, reveal?.at, bundle.projectId]);
  const levels: Record<string, string> = {
    "local-user-content": "本地用户内容", "saved-discussion": "保存的讨论内容",
    "fulltext-mineru": "MinerU 原文提取", "fulltext-pdf-text": "PDF 文本提取", "metadata-abstract": "文献元数据与摘要", none: "未取得正文", excluded: "未纳入资料",
  };
  const isCited = (source: ProjectContextBundle["sources"][number]) => bundle.items.some(item => item.sourceKey === source.sourceKey && citedReferences?.includes(item.reference));
  const sources = citedReferences ? [...bundle.sources].sort((a, b) => Number(isCited(b)) - Number(isCited(a))) : bundle.sources;
  const citedSources = sources.filter(isCited).length;
  return <section ref={element} className="project-context-sources" aria-label="项目任务资料">
    <p>{historical ? "本次任务保存时的资料" : "本次实际提供的资料"} · {bundle.sources.length} 个来源 · {bundle.items.length} 段</p>
    {bundle.stats?.complete !== true && <p role="status">部分资料未完整提供，请查看各来源的段落与读取状态。</p>}
    {bundle.notice && <p className="muted">{bundle.notice}</p>}
    {(bundle.warnings || []).map((warning, index) => <p key={index} role="status">{typeof warning === "string" ? warning : warning.message || warning.reason || warning.code}</p>)}
    {!bundle.items.length && <p>当前选择没有可提供的段落；可调整问题或明确选择项目内资料。</p>}
    <ul className="projects-records project-source-list">{sources.map((source, index) => <li key={source.sourceKey}>
      {citedReferences && (index === 0 || isCited(source) !== isCited(sources[index - 1])) && <h4 className="acx-citation-group">{isCited(source) ? `回答已引用的来源 (${citedSources})` : `本轮提供但未引用的来源 (${sources.length - citedSources})`}</h4>}
      <details><summary>{projectSourceLabels[source.sourceKind] || "项目记录"} · {source.title || source.sourceKey}</summary>
        <p>{levels[source.level] || source.level || "项目范围内已读取"}{!(historical && source.sourceKind === "note") && (typeof source.version === "string" || typeof source.version === "number") ? ` · v${source.version}` : ""}</p>
        {(source.reason || source.statusReason) && <p>{source.reason || source.statusReason}</p>}
        <p>实际提供 {source.included ?? bundle.items.filter(item => item.sourceKey === source.sourceKey).length} 段 · {source.includedCharacters ?? "未知"} 字符{Number.isInteger(source.omitted) ? ` · 未提供 ${source.omitted} 个候选段落` : ""}{source.truncated ? " · 部分提供" : ""}</p>
        {source.included === 0 && <p>此来源没有向本次任务提供段落。</p>}
        {source.locator?.relativePath && <p>文件：{source.locator.relativePath}</p>}
        {historical && source.sourceKind === "note" && <HistoricalNoteSource bundle={bundle} source={source} workspaceId={workspaceId} projectId={projectId} />}
        {!historical && source.sourceKind === "note" && typeof source.sourceId === "string" && <button onClick={() => host.openNote ? host.openNote(source.sourceId) : host.openLink?.(`rwb://note/${encodeURIComponent(source.sourceId)}`)}>打开笔记</button>}
        {source.sourceKind === "paper" && source.paperId && <button onClick={() => host.openPaper(source.paperId)}>打开文献</button>}
        {bundle.items.filter(item => item.sourceKey === source.sourceKey).map(item => {
          const ref = { paperId: item.paperId, attachmentKey: item.attachmentKey || "" };
          const snapshot = snapshotForAttachment({ items: [item] }, ref);
          const codeTarget = projectFileTarget(item);
          return <article key={item.reference} data-reference={item.reference} data-revealed={reveal?.reference === item.reference || undefined}>
          <strong>[{item.reference}] {item.section || item.heading || source.title}</strong>
          <p className="project-evidence-quote">{item.quote}</p>
          {item.locator?.relativePath && <p>{projectFileLocation(item.locator)}</p>}
          {item.sourceKind === "user-file" && (codeTarget ? <><p>资料快照 v{codeTarget.revision} · {codeTarget.fileId} · {codeTarget.treeHash}</p><button disabled={!host.openLink} onClick={() => host.openLink?.(projectFileLink(codeTarget))}>代码第 {codeTarget.lineStart}–{codeTarget.lineEnd} 行</button></> : <p>代码版本或行段未核验，仅保留原片段。</p>)}
          {item.sourceKind === "discussion" && <p>{item.locator?.role === "assistant" ? "历史 AI 回答" : "保存的讨论记录"} · {item.locator?.messageId || item.sourceId}</p>}
          {item.sourceKind === "paper" && item.pageLinkable && Number.isInteger(item.page) && item.page! > 0 && item.paperId && item.attachmentKey
            ? <><button disabled={!snapshot?.contentSha256 || !snapshot.libraryIdentity} onClick={() => host.openAttachment(ref, { page: item.page!, quote: item.quote, sourceSnapshot: snapshot })}>PDF 第 {item.page} 页</button>{(!snapshot?.contentSha256 || !snapshot.libraryIdentity) && <p>此片段缺少可核验的 PDF 内容版本，请查看保存的原文并重新核对附件。</p>}</>
            : <p>{item.sourceKind === "paper" ? item.parserPage ? `解析页码 ${item.parserPage}，尚未核对 PDF 物理页码` : "PDF 物理页码未知" : "本地记录来源，无 PDF 页码"}</p>}
        </article>;
        })}
      </details>
    </li>)}</ul>
  </section>;
}
