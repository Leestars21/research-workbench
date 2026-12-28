import { useEffect, useRef, useState } from "react";
import { callInWorkspace, getWorkspaceIdentity } from "../../shared/api";
import { Dialog } from "../../shared/ui";
import { candidateNumberLabel, candidatePageLabel, type JournalClubRun } from "./journal-club-model";
import { journalClubDeckFigure, journalClubDeckPageSource, journalClubDeckPlan, journalClubDeckTable, loadJournalClubDeckImages, saveJournalClubDeck, type JournalClubDeckImages, type JournalClubDeckPage, type JournalClubDeckPlan } from "./journal-club-deck";

export function JournalClubSlideView({ page, images, index, total, run }: { page: JournalClubDeckPage; images: JournalClubDeckImages; index: number; total: number; run: JournalClubRun }) {
  const image = page.figure && images[page.figure.assetId];
  const table = page.kind === "text" && journalClubDeckTable(page.body);
  return <article className={`journal-club-slide journal-club-slide-${page.kind}`} aria-label={`幻灯片 ${index + 1}`} data-page-id={page.id}>
    <h4>{page.title}</h4>{table ? <table className="journal-club-slide-table"><thead><tr>{table[0].map((cell, i) => <th key={i}>{cell}</th>)}</tr></thead><tbody>{table.slice(1).map((row, i) => <tr key={i}>{row.map((cell, j) => <td key={j}>{cell}</td>)}</tr>)}</tbody></table> : <p className="journal-club-slide-body">{page.body}</p>}
    {page.kind === "figure" && <div className="journal-club-slide-image">{image ? <img alt={page.caption || page.title} src={`data:${image.mime};base64,${image.base64}`} /> : <p>{page.imageSkipped ? "本页图片已明确跳过" : "原图等待核验"}</p>}</div>}
    {page.caption && <p className="journal-club-slide-caption">{page.caption}</p>}
    <p className="journal-club-slide-source">{journalClubDeckPageSource(page, run)}{/\$|\\(?:frac|begin|sum)/.test(page.body) && " · 公式保留LaTeX文本"}</p><span className="journal-club-slide-number">{index + 1} / {total}</span>
  </article>;
}
export default function JournalClubDeckEditor({ run, onClose, onSaved, onError, onSavingChange }: { run: JournalClubRun; onClose: () => void; onSaved: (run: JournalClubRun) => void; onError: (failure: unknown) => void; onSavingChange?: (saving: boolean) => void }) {
  const [draft, setDraft] = useState<JournalClubDeckPlan>(() => journalClubDeckPlan(run, run.deckPlan?.title || run.reviewedReport?.title || run.report?.title || "组会汇报"));
  const [index, setIndex] = useState(0), [saving, setSaving] = useState(false), [images, setImages] = useState<JournalClubDeckImages>({});
  const mounted = useRef(true), savingNow = useRef(false), identity = useRef(`${run.workspaceId}:${run.id}`);identity.current = `${run.workspaceId}:${run.id}`;
  const signature = JSON.stringify(draft.pages.map(page => page.figure));
  useEffect(() => { mounted.current = true;return () => { mounted.current = false; }; }, []);
  useEffect(() => {
    let active = true;const owner = identity.current;
    void loadJournalClubDeckImages(draft, run, (op, args) => callInWorkspace(run.workspaceId, op, args)).then(value => { if (active && identity.current === owner && getWorkspaceIdentity() === run.workspaceId) setImages(value); }).catch(failure => { if (active) onError(failure); });
    return () => { active = false; };
  }, [signature]);
  const page = draft.pages[Math.min(index, draft.pages.length - 1)];
  function update(change: Partial<JournalClubDeckPage>) { setDraft(previous => ({ ...previous, title: page.kind === "cover" && change.title !== undefined ? change.title : previous.title, pages: previous.pages.map(item => item.id === page.id ? { ...item, ...change } : item) })); }
  function move(offset: number) { const target = index + offset;if (index < 1 || target < 1 || target >= draft.pages.length) return;setDraft(previous => { const pages = [...previous.pages];[pages[index], pages[target]] = [pages[target], pages[index]];return { ...previous, pages }; });setIndex(target); }
  async function save() {
    if (savingNow.current || getWorkspaceIdentity() !== run.workspaceId) return;
    savingNow.current = true;setSaving(true);onSavingChange?.(true);const owner = identity.current;
    try { const saved = await saveJournalClubDeck((op, args) => callInWorkspace(run.workspaceId, op, args), run, draft);if (mounted.current && owner === identity.current && getWorkspaceIdentity() === run.workspaceId) onSaved(saved); }
    catch (failure) { if (mounted.current && owner === identity.current) onError(failure); }
    finally { savingNow.current = false;onSavingChange?.(false);if (mounted.current) setSaving(false); }
  }
  return <Dialog title="编辑与审核组会页计划" onClose={() => { if (!savingNow.current) onClose(); }}>
    <div className="toolbar"><label>当前页<select aria-label="当前幻灯片" value={page.id} disabled={saving} onChange={event => setIndex(draft.pages.findIndex(page => page.id === event.target.value))}>{draft.pages.map((page, i) => <option key={page.id} value={page.id}>{i + 1}. {page.title}</option>)}</select></label><button disabled={saving || index < 2} onClick={() => move(-1)}>上移本页</button><button disabled={saving || index < 1 || index === draft.pages.length - 1} onClick={() => move(1)}>下移本页</button><button disabled={saving || draft.pages.length >= 30} onClick={() => { const added: JournalClubDeckPage = { id: crypto.randomUUID(), kind: "text", title: "补充结论", body: "", caption: "", sourceReferences: [] };setDraft(previous => ({ ...previous, pages: [...previous.pages.slice(0, index + 1), added, ...previous.pages.slice(index + 1)] }));setIndex(index + 1); }}>新增文字页</button></div>
    <div className="journal-club-deck-edit-content">
      {run.deckPlan && run.deckPlan.baseRevision !== run.revision && <p role="status">资料或报告已变化，旧页计划和人工文字保留；核对后重新保存。</p>}
      <JournalClubSlideView page={page} images={images} index={index} total={draft.pages.length} run={run} />
      <div className="journal-club-deck-fields"><label>本页标题<input value={page.title} disabled={saving} onChange={event => update({ title: event.target.value })} /></label><label>结论与正文<textarea aria-label="本页结论与正文" rows={4} value={page.body} disabled={saving} onChange={event => update({ body: event.target.value })} /></label>
        {page.kind === "figure" && <><label>原图<select aria-label="本页原图" value={page.figure?.candidateId || (page.imageSkipped ? "__skip__" : "")} disabled={saving} onChange={event => { const candidate = run.figures.find(item => item.id === event.target.value);update({ figure: candidate ? journalClubDeckFigure(candidate) : null, imageSkipped: event.target.value === "__skip__", caption: candidate?.caption || page.caption }); }}><option value="">尚未选择或确认图片</option><option value="__skip__">明确跳过本页图片</option>{run.figures.filter(candidate => candidate.assetRef && candidate.availability === "available").map(candidate => <option key={candidate.id} value={candidate.id}>{candidate.paperTitle} · {candidateNumberLabel(candidate)} · {candidatePageLabel(candidate)}</option>)}</select></label><label>图注<textarea aria-label="本页图注" rows={2} value={page.caption} disabled={saving} onChange={event => update({ caption: event.target.value })} /></label></>}
      </div>
    </div>
    <p>公式保留 LaTeX 文字，未转换为 Office 公式对象。</p>
    <div className="toolbar"><button disabled={saving} onClick={onClose}>取消</button><button disabled={saving} onClick={() => void save()}>{saving ? "正在保存…" : "保存已审核页计划"}</button></div>
  </Dialog>;
}
