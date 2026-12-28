import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { Dialog } from "../../shared/ui";
import { candidateNumberLabel, candidatePageLabel, journalClubSections, journalClubSource, savedJournalClub, type JournalClubAsset, type JournalClubCandidate, type JournalClubPrepared, type JournalClubRun } from "./journal-club-model";
import { verifiedImageBytes } from "./journal-club-images";
import JournalClubPdfCrop from "./JournalClubPdfCrop";

const pageSize = 6;
type ImageView = { url?: string; error?: string; loading?: boolean };

export default function JournalClubFigures({ workspaceId, host, prepared, run, disabled = false, onSavingChange, onRunChange }: {
  workspaceId: string; host: WorkbenchHost; prepared?: JournalClubPrepared; run?: JournalClubRun; disabled?: boolean;
  onSavingChange?: (saving: boolean) => void; onRunChange?: (run: JournalClubRun) => void;
}) {
  const candidates = run?.figures || prepared?.figures || [], papers = run?.prepared?.papers || prepared?.papers || run?.papers || [];
  const [page, setPage] = useState(1), [views, setViews] = useState<Record<string, ImageView>>({}), [large, setLarge] = useState<JournalClubCandidate>();
  const [crop, setCrop] = useState<{ paper: Row; candidate?: JournalClubCandidate }>(), [selection, setSelection] = useState<Record<string, Row>>({});
  const [dirty, setDirty] = useState(false), [saving, setSaving] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const sequence = useRef(0), urls = useRef(new Map<string, string>()), latest = useRef({ workspaceId, runId: run?.id, disabled });
  latest.current = { workspaceId, runId: run?.id, disabled };
  const locked = disabled || saving, pages = Math.max(1, Math.ceil(candidates.length / pageSize));
  const visible = candidates.slice((Math.min(page, pages) - 1) * pageSize, Math.min(page, pages) * pageSize);
  const recommendations: Row[] = Array.isArray(run?.report?.figureRecommendations) ? run.report.figureRecommendations : [];
  const recommendationCoverage = run?.report?.figureRecommendationCoverage;
  const signature = JSON.stringify(visible.map(candidate => [candidate.id, candidate.assetRef?.id, candidate.imageSha256]));
  const current = (value: number) => sequence.current === value && latest.current.workspaceId === workspaceId && latest.current.runId === run?.id && getWorkspaceIdentity() === workspaceId;
  const core = (op: string, args: Row) => callInWorkspace(workspaceId, op, { ...args, workspaceId });

  async function load(candidate: JournalClubCandidate, value = sequence.current) {
    if (candidate.availability !== "available") return;
    if (urls.current.has(candidate.id)) return;
    setViews(previous => ({ ...previous, [candidate.id]: { loading: true } }));
    try {
      const args = run && candidate.assetRef
        ? { runId: run.id, assetId: candidate.assetRef.id }
        : { paperId: candidate.paperId, attachmentKey: candidate.attachmentKey, candidateId: candidate.id, sourceFingerprint: candidate.sourceFingerprint };
      const response: JournalClubAsset = await core(run && candidate.assetRef ? "journal-club.asset.read" : "journal-club.figures.preview", args);
      const bytes = await verifiedImageBytes(response, candidate.assetRef?.sha256 || candidate.imageSha256);
      if (!current(value)) return;
      const url = URL.createObjectURL(new Blob([bytes.buffer], { type: response.mime })); urls.current.set(candidate.id, url);
      setViews(previous => ({ ...previous, [candidate.id]: { url } }));
    } catch (failure) { if (current(value)) setViews(previous => ({ ...previous, [candidate.id]: { error: errorText(failure) } })); }
  }
  useEffect(() => {
    const value = ++sequence.current; setViews({});
    for (const url of urls.current.values()) URL.revokeObjectURL(url); urls.current.clear();
    void (async () => { for (const candidate of visible) { if (!current(value)) return; await load(candidate, value); } })();
    return () => { sequence.current++; for (const url of urls.current.values()) URL.revokeObjectURL(url); urls.current.clear(); };
  }, [workspaceId, run?.id, prepared?.fingerprint, page, signature]);
  useEffect(() => {
    const saved: Record<string, Row> = {};
    for (const item of Array.isArray(run?.selections) ? run.selections : []) saved[item.candidateId] = item;
    setSelection(saved); setDirty(false); setError(""); setPage(1); setLarge(undefined); setCrop(undefined);
  }, [workspaceId, run?.id]);
  const selectionSignature = JSON.stringify(run?.selections || []);
  useEffect(() => {
    if (dirty) return;
    const saved: Record<string, Row> = {};
    for (const item of Array.isArray(run?.selections) ? run.selections : []) saved[item.candidateId] = item;
    setSelection(saved);
  }, [selectionSignature, dirty]);

  function change(candidate: JournalClubCandidate, value: Row) { setSelection(previous => ({ ...previous, [candidate.id]: { candidateId: candidate.id, selected: false, reportSectionIds: [], usageNote: "", ...previous[candidate.id], ...value } })); setDirty(true); }
  async function saveSelection() {
    if (!run || locked || getWorkspaceIdentity() !== workspaceId) return;
    const value = sequence.current; setSaving(true); onSavingChange?.(true); setError("");
    try {
      const items = candidates.filter(candidate => selection[candidate.id]?.selected).map(candidate => ({ candidateId: candidate.id, selected: true, reportSectionIds: selection[candidate.id].reportSectionIds || [], usageNote: selection[candidate.id].usageNote || "" }));
      const response = await core("journal-club.selection.save", { runId: run.id, items });
      if (!current(value) || latest.current.disabled) return;
      if (response.run && (response.run.id !== run.id || response.run.workspaceId !== workspaceId)) throw Error("图片选择保存回执不属于当前汇报，原记录已保留。");
      const saved = savedJournalClub(await core("journal-club.run.get", { id: run.id }), workspaceId, run.id);
      if (current(value)) { setDirty(false); onRunChange?.(saved); host.notice("图片选择和汇报用途已保存在当前汇报中。"); }
    } catch (failure) { if (current(value)) setError(errorText(failure)); }
    finally { onSavingChange?.(false); if (latest.current.runId === run.id) setSaving(false); }
  }
  async function cropSaved(candidate: JournalClubCandidate, returnedRun?: Row) {
    if (!run) return;
    const value = sequence.current;
    if (!current(value)) return;
    setCrop(undefined); host.notice(`已保存物理第 ${candidate.page} 页裁剪。`);
    try {
      if (returnedRun && (returnedRun.id !== run.id || returnedRun.workspaceId !== workspaceId)) throw Error("裁剪保存回执不属于当前汇报，原记录已保留。");
      const saved = savedJournalClub(await core("journal-club.run.get", { id: run.id }), workspaceId, run.id);
      if (current(value)) onRunChange?.(saved);
    } catch (failure) { if (current(value)) setError(`裁剪已保存；最新汇报记录读取失败：${errorText(failure)}。可从历史重新打开本汇报。`); }
  }

  return <section className="journal-club-figures" aria-label="汇报图片候选与选择">
    <div className="journal-club-heading"><h4>图片候选 · {candidates.length}</h4>{run && <button disabled={locked || !dirty} onClick={() => void saveSelection()}>保存图片选择与用途</button>}</div>
    <p>推荐用途依据图注与正文。解析页单独保留；未核验的图号、物理页和缺失图片不补写。</p>
    {recommendationCoverage && <p aria-label="图片推荐实际覆盖">候选 {recommendationCoverage.totalCandidates} 张，计划提供 {recommendationCoverage.plannedCandidates} 张，实际发送 {recommendationCoverage.sentCaptions} 条图注，已推荐 {recommendationCoverage.recommendedCandidates} 张。{recommendationCoverage.partial && "其余候选保留未评估或资料未发送的缺口。"}</p>}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{dirty && <p role="status">图片选择有未保存修改。</p>}
    {!run && <p>计划阶段可查看来源图片；开始汇报后才保存长期图片副本和选择。</p>}
    {run && papers.some((paper: Row) => paper.attachmentKey) && <details><summary>从当前文献 PDF 裁剪图片</summary><div className="toolbar">{papers.filter((paper: Row) => paper.attachmentKey).map((paper: Row) => <button key={`${paper.paperId}-${paper.attachmentKey}`} disabled={locked} onClick={() => setCrop({ paper })}>{paper.title || paper.paperId} · 打开裁剪</button>)}</div></details>}
    <div className="journal-club-figure-grid">{visible.map(candidate => {
      const view = views[candidate.id], selected = selection[candidate.id];
      const recommendation = recommendations.find(item => item.candidateId === candidate.id && item.paperId === candidate.paperId && item.attachmentKey === candidate.attachmentKey && typeof item.sourceModelRunId === "string" && item.sourceModelRunId.length > 0 && item.sourceModelRunId === run?.report?.sourceModelRunId);
      const gap = Array.isArray(recommendationCoverage?.gaps) ? recommendationCoverage.gaps.find((item: Row) => item.candidateId === candidate.id) : undefined;
      return <article key={candidate.id} className="journal-club-figure" aria-label={`图片候选 ${candidateNumberLabel(candidate)}`}>
      <strong>{candidate.paperTitle}</strong><p>{candidateNumberLabel(candidate)} · {candidatePageLabel(candidate)}</p>{candidate.parserPage && <p className="muted">解析器页：{candidate.parserPage} · 不作为物理页入口</p>}
      {view?.url ? <button className="journal-club-image-button" onClick={() => setLarge(candidate)}><img src={view.url} alt={`${candidate.paperTitle} · ${candidateNumberLabel(candidate)} 的来源图片`} /></button> : <div className="journal-club-image-placeholder">{candidate.availability === "metadata-only" ? candidate.unavailableReason || "只有图注，没有可提取图片。" : view?.error || (view?.loading ? "正在读取原图片…" : "原图片尚未读取")}{candidate.availability === "available" && !view?.loading && <button onClick={() => void load(candidate)}>重新读取图片</button>}</div>}
      <p>{candidate.caption || "原图注未提供。"}</p>
      {recommendation ? <div aria-label="Agent 图片推荐"><p>推荐理由：{recommendation.reason}</p><p>推荐用途：{recommendation.usage}</p><p className="muted">依据实际发送的图注与文字；模型未读取图片像素。{recommendation.captionTruncated && "图注已按字符预算截取。"}</p>{recommendation.sectionIds?.length ? <p>建议关联：{recommendation.sectionIds.map((id: string) => journalClubSections.find(([sectionId]) => sectionId === id)?.[1] || id).join("、")}</p> : null}<div className="toolbar">{(recommendation.sourceReferences || []).map((reference: string, index: number) => {
        const source = run && journalClubSource(run, reference);
        return source ? <button key={reference} onClick={() => host.openAttachment({ paperId: source.paperId, attachmentKey: source.attachmentKey }, source.pageLinkable && source.page ? { page: source.page } : undefined)}>查看推荐来源 {index + 1}</button> : null;
      })}</div></div> : candidate.recommendation && <p>推荐用途：{typeof candidate.recommendation === "string" ? candidate.recommendation : candidate.recommendation.reason || candidate.recommendation.usage || "依据图注与正文选择"}</p>}
      {gap && <p className="muted">图片推荐缺口：{({ "missing-caption": "缺少可发送图注", "recommendation-input-limit": "未纳入本次推荐资料预算", "caption-not-sent": "图注未实际发送", "model-not-assessed": "模型未评估此候选" } as Record<string, string>)[gap.reason] || "推荐资料或结果尚未核验"}。</p>}
      {candidate.sectionIds?.length ? <p>正文关联：{candidate.sectionIds.map(id => journalClubSections.find(([sectionId]) => sectionId === id)?.[1] || id).join("、")}</p> : null}
      <p className="muted">{candidate.originKind === "user-pdf-crop" ? "用户确认的 PDF 原文裁剪" : candidate.imageVerification === "decoded" ? "MinerU 来源图片 · 已解码检查" : "MinerU 图注 · 图片不可用"}</p>
      <div className="toolbar"><button onClick={() => host.openAttachment({ paperId: candidate.paperId, attachmentKey: candidate.attachmentKey }, candidate.page ? { page: candidate.page } : undefined)}>查看原文</button>{run && <button disabled={locked} onClick={() => setCrop({ paper: { paperId: candidate.paperId, attachmentKey: candidate.attachmentKey, title: candidate.paperTitle }, candidate })}>从原文裁剪</button>}</div>
      {run && <fieldset disabled={locked}><label><input type="checkbox" checked={Boolean(selected?.selected)} onChange={event => change(candidate, { selected: event.target.checked })} />选入汇报</label>{selected?.selected && <><details><summary>关联汇报部分</summary>{journalClubSections.map(([id, title]) => <label key={id}><input type="checkbox" checked={(selected.reportSectionIds || []).includes(id)} onChange={event => change(candidate, { reportSectionIds: event.target.checked ? [...(selected.reportSectionIds || []), id] : (selected.reportSectionIds || []).filter((value: string) => value !== id) })} />{title}</label>)}</details><label>展示用途<textarea rows={2} value={selected.usageNote || ""} onChange={event => change(candidate, { usageNote: event.target.value })} /></label></>}</fieldset>}
    </article>; })}</div>
    {!candidates.length && <p>当前资料没有可识别的图片候选。可检查解析图注，或在开始汇报后从实际 PDF 页面裁剪。</p>}
    {pages > 1 && <div className="toolbar"><button disabled={locked || page <= 1} onClick={() => setPage(value => value - 1)}>上一组图片</button><span>{Math.min(page, pages)} / {pages}</span><button disabled={locked || page >= pages} onClick={() => setPage(value => value + 1)}>下一组图片</button></div>}
    {large && <Dialog title={`${large.paperTitle} · ${candidateNumberLabel(large)}`} onClose={() => setLarge(undefined)}><div className="journal-club-large-image">{views[large.id]?.url && <img src={views[large.id].url} alt={large.caption || candidateNumberLabel(large)} />}<p>{large.caption}</p><p>{candidatePageLabel(large)}</p></div></Dialog>}
    {crop && run && <JournalClubPdfCrop workspaceId={workspaceId} runId={run.id} paper={crop.paper} linkedCandidate={crop.candidate} disabled={disabled} onClose={() => setCrop(undefined)} onSaved={(candidate, returnedRun) => void cropSaved(candidate, returnedRun)} onSavingChange={onSavingChange} />}
  </section>;
}
