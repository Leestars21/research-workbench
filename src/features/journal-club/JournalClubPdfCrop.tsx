import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { callInWorkspace, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { SourceSnapshot } from "../../shared/contracts";
import { Dialog } from "../../shared/ui";
import { cropRectangle, pdfCropRectangle, viewportCropRectangle, type CropPoint, type CropRectangle } from "./journal-club-images";
import type { JournalClubCandidate, PdfCropPacket } from "./journal-club-model";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

export default function JournalClubPdfCrop({ workspaceId, runId, paper, linkedCandidate, disabled = false, onClose, onSaved, onSavingChange }: {
  workspaceId: string; runId: string; paper: Row; linkedCandidate?: JournalClubCandidate;
  disabled?: boolean; onClose: () => void; onSaved: (candidate: JournalClubCandidate, run?: Row) => void; onSavingChange?: (saving: boolean) => void;
}) {
  const [page, setPage] = useState(linkedCandidate?.page || 1), [pages, setPages] = useState(0), [width, setWidth] = useState(600);
  const [rect, setRect] = useState<CropRectangle | null>(null), [preview, setPreview] = useState(""), [confirmed, setConfirmed] = useState(false);
  const [caption, setCaption] = useState(""), [usageNote, setUsageNote] = useState(""), [busy, setBusy] = useState("读取 PDF"), [error, setError, errorOrigin] = useFeedbackState();
  const container = useRef<HTMLDivElement>(null), canvas = useRef<HTMLCanvasElement>(null), start = useRef<CropPoint | null>(null);
  const proxy = useRef<pdfjs.PDFDocumentProxy | undefined>(undefined), viewport = useRef<ReturnType<pdfjs.PDFPageProxy["getViewport"]> | undefined>(undefined);
  const source = useRef<{ sha256: string; snapshot: SourceSnapshot; pageBox: number[]; rotation: number; renderScale: number } | undefined>(undefined);
  const live = useRef(false), sequence = useRef(0), saving = useRef(false), renderTask = useRef<pdfjs.RenderTask | undefined>(undefined);
  const latestDisabled = useRef(disabled); latestDisabled.current = disabled;
  const sameWorkspace = () => getWorkspaceIdentity() === workspaceId;

  useEffect(() => {
    if (disabled) { start.current = null; setRect(null); setPreview(""); setConfirmed(false); }
  }, [disabled]);

  useEffect(() => {
    live.current = true; const value = ++sequence.current; let loading: pdfjs.PDFDocumentLoadingTask | undefined;
    const observer = new ResizeObserver(() => { if (saving.current) return; const measured = container.current?.clientWidth || 600; setWidth(Math.max(180, Math.min(900, measured))); });
    if (container.current) observer.observe(container.current);
    void (async () => {
      try {
        const read = await callInWorkspace(workspaceId, "reader.load", { paperId: paper.paperId, attachmentKey: paper.attachmentKey });
        if (!live.current || sequence.current !== value || !sameWorkspace()) return;
        if (!read.sourceSnapshot || !/^[a-f0-9]{64}$/i.test(read.sha256 || "")) throw Error("PDF 没有返回可核验的来源身份。");
        source.current = { sha256: read.sha256, snapshot: read.sourceSnapshot, pageBox: [], rotation: 0, renderScale: 1 };
        const bytes = Uint8Array.from(atob(read.base64), character => character.charCodeAt(0));
        loading = pdfjs.getDocument({ data: bytes, disableAutoFetch: true });
        const document = await loading.promise;
        if (!live.current || sequence.current !== value || !sameWorkspace()) { await loading.destroy(); return; }
        proxy.current = document; setPages(document.numPages); setPage(current => Math.max(1, Math.min(current, document.numPages))); setBusy("");
      } catch (failure) { if (live.current && sequence.current === value) { setError(errorText(failure)); setBusy(""); } }
    })();
    return () => { live.current = false; sequence.current++; observer.disconnect(); renderTask.current?.cancel(); void loading?.destroy(); };
  }, [workspaceId, paper.paperId, paper.attachmentKey]);

  useEffect(() => {
    if (!pages || !proxy.current || !canvas.current) return;
    let alive = true; start.current = null; viewport.current = undefined; setRect(null); setPreview(""); setConfirmed(false); setBusy("绘制物理页"); setError("");
    renderTask.current?.cancel();
    void (async () => {
      try {
        const pdfPage = await proxy.current!.getPage(page);
        if (!alive || !live.current || !sameWorkspace() || !canvas.current) return;
        const native = pdfPage.getViewport({ scale: 1, rotation: pdfPage.rotate });
        const view = pdfPage.getViewport({ scale: width / native.width, rotation: pdfPage.rotate }), density = Math.max(1, Math.min(2, devicePixelRatio || 1));
        const target = canvas.current; target.width = Math.ceil(view.width * density); target.height = Math.ceil(view.height * density); target.style.width = `${view.width}px`; target.style.height = "auto";
        const context = target.getContext("2d"); if (!context) throw Error("当前窗口没有可用的 PDF 绘图画布。");
        const task = pdfPage.render({ canvas: target, canvasContext: context, viewport: view, transform: [density, 0, 0, density, 0, 0] }); renderTask.current = task;
        await task.promise;
        if (!alive || !live.current) return;
        const pageBox = [...pdfPage.view], rotated = [90, 270].includes(pdfPage.rotate), pointWidth = rotated ? pageBox[3] - pageBox[1] : pageBox[2] - pageBox[0];
        source.current = { ...source.current!, pageBox, rotation: pdfPage.rotate, renderScale: target.width / pointWidth };
        viewport.current = view;
        setBusy("");
      } catch (failure) { if (alive && live.current && !(failure instanceof pdfjs.RenderingCancelledException)) { setError(errorText(failure)); setBusy(""); } }
    })();
    return () => { alive = false; renderTask.current?.cancel(); };
  }, [page, pages, width]);

  const pointer = (event: React.PointerEvent<HTMLDivElement>): CropPoint => { const box = canvas.current!.getBoundingClientRect(); return { x: event.clientX - box.left, y: event.clientY - box.top }; };
  function choosePage(next: number) {
    const selectedPage = Math.max(1, Math.min(Number.isFinite(next) ? Math.trunc(next) : 1, pages || 1));
    if (selectedPage === page) return;
    start.current = null; viewport.current = undefined; setRect(null); setPreview(""); setConfirmed(false);
    setBusy("绘制物理页"); setPage(selectedPage);
  }
  function finishSelection(event: React.PointerEvent<HTMLDivElement>) {
    if (!start.current || !canvas.current || busy || disabled) return;
    const box = canvas.current.getBoundingClientRect(), selected = cropRectangle(start.current, pointer(event), box); start.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId); setRect(selected); setConfirmed(false);
    if (!selected) { setPreview(""); return; }
    const cropped = document.createElement("canvas"), scaleX = canvas.current.width / box.width, scaleY = canvas.current.height / box.height;
    cropped.width = Math.max(1, Math.ceil(selected.width * scaleX)); cropped.height = Math.max(1, Math.ceil(selected.height * scaleY));
    cropped.getContext("2d")!.drawImage(canvas.current, selected.x * scaleX, selected.y * scaleY, selected.width * scaleX, selected.height * scaleY, 0, 0, cropped.width, cropped.height);
    setPreview(cropped.toDataURL("image/png"));
  }
  async function save() {
    if (!confirmed || !rect || !preview || !viewport.current || !source.current || !canvas.current || !sameWorkspace() || saving.current || latestDisabled.current || busy) return;
    saving.current = true; onSavingChange?.(true); setBusy("保存裁剪"); setError("");
    try {
      const view = viewport.current, selected = viewportCropRectangle(rect, canvas.current.getBoundingClientRect(), view);
      const packet: PdfCropPacket = { paperId: paper.paperId, attachmentKey: paper.attachmentKey, sourceSha256: source.current.sha256, sourceSnapshot: source.current.snapshot, page, pageCount: pages, pageBox: source.current.pageBox, rotation: source.current.rotation, pdfRect: pdfCropRectangle(selected, (x, y) => view.convertToPdfPoint(x, y)), renderScale: source.current.renderScale, pngBase64: preview.split(",")[1], confirmed: true, ...(caption.trim() ? { caption: caption.trim() } : {}), ...(usageNote.trim() ? { usageNote: usageNote.trim() } : {}), ...(linkedCandidate ? { linkedCandidateId: linkedCandidate.id } : {}) };
      const response = await callInWorkspace(workspaceId, "journal-club.crop.save", { workspaceId, runId, ...packet });
      if (live.current && sameWorkspace()) { if (!response.candidate?.id || response.candidate.paperId !== paper.paperId || response.candidate.page !== page) throw Error("裁剪保存回执没有返回本篇文献的实际物理页。"); onSaved(response.candidate, response.run); }
    } catch (failure) { if (live.current) setError(errorText(failure)); }
    finally { saving.current = false; onSavingChange?.(false); if (live.current) setBusy(""); }
  }

  return <Dialog title={`从 PDF 裁剪 · ${paper.title || paper.paperTitle || paper.paperId}`} onClose={() => { if (!saving.current) onClose(); }}>
    <div className="journal-club-crop" aria-label="PDF 原文图片裁剪">
      <p>在实际 PDF 页面拖动选择图片区域。裁剪保存为本汇报的本地副本，页码来自当前 PDF 物理页。</p>
      {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
      <div className="toolbar"><button disabled={disabled || Boolean(busy) || page <= 1} onClick={() => choosePage(page - 1)}>上一页</button><label>PDF 物理页<input type="number" min={1} max={pages || 1} value={page} disabled={disabled || Boolean(busy) || !pages} onChange={event => choosePage(Number(event.target.value))} /></label><span>/ {pages || "读取中"}</span><button disabled={disabled || Boolean(busy) || page >= pages} onClick={() => choosePage(page + 1)}>下一页</button></div>
      <div ref={container} className="journal-club-crop-page" onPointerDown={event => { if (disabled || busy || !pages || !canvas.current || !viewport.current) return; event.preventDefault(); event.currentTarget.setPointerCapture(event.pointerId); start.current = pointer(event); setRect(null); setPreview(""); setConfirmed(false); }} onPointerMove={event => { if (!disabled && !busy && start.current && canvas.current) setRect(cropRectangle(start.current, pointer(event), canvas.current.getBoundingClientRect())); }} onPointerUp={finishSelection} onPointerCancel={() => { start.current = null; setRect(null); setPreview(""); setConfirmed(false); }}><canvas ref={canvas} aria-label={`PDF 物理第 ${page} 页`} />{rect && <div className="journal-club-crop-rectangle" style={{ left: rect.x, top: rect.y, width: rect.width, height: rect.height }} />}</div>
      {preview && <div aria-label="裁剪保存预览"><h4>物理第 {page} 页裁剪预览</h4><img src={preview} alt={`所选文献物理第 ${page} 页的实际裁剪`} /><label>裁剪说明<input value={caption} disabled={disabled || Boolean(busy)} onChange={event => setCaption(event.target.value)} /></label><label>汇报用途<input value={usageNote} disabled={disabled || Boolean(busy)} onChange={event => setUsageNote(event.target.value)} /></label><label><input type="checkbox" checked={confirmed} disabled={disabled || Boolean(busy)} onChange={event => setConfirmed(event.target.checked)} />我已核对原文页面、选区和预览，确认保存此裁剪</label><button disabled={disabled || Boolean(busy) || !confirmed} onClick={() => void save()}>确认保存裁剪</button></div>}
      {busy && <p role="status">{busy}…</p>}
    </div>
  </Dialog>;
}
