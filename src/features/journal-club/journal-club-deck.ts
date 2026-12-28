import type { Row } from "../../shared/api.ts";
import { journalClubPlan, sourceNotes, textWidth, type JournalClubMetadata } from "../../shared/deck-plan.ts";
import type { CoreCall } from "../research/types.ts";
import { candidateNumberLabel, candidatePageLabel, reportText, type JournalClubCandidate, type JournalClubRun } from "./journal-club-model.ts";
import { verifiedImageBytes } from "./journal-club-images.ts";

export type JournalClubDeckFigure = {
  candidateId: string; assetId: string; sha256: string; width: number; height: number; mime: string;
  paperId: string; attachmentKey: string; sourceSha256: string | null; page: number | null; figureNumber: string | null; crop: Row | null;
};
export type JournalClubDeckPage = {
  id: string; kind: "cover" | "text" | "figure"; title: string; body: string; caption: string;
  sourceReferences: string[]; figure?: JournalClubDeckFigure | null; imageSkipped?: boolean;
};
export type JournalClubDeckPlan = {
  formatVersion: 1; runId: string; workspaceId: string; baseRevision: number; title: string;
  pages: JournalClubDeckPage[]; reviewedAt?: string;
};
export type JournalClubDeckImages = Record<string, { base64: string; mime: string; sha256: string; width: number; height: number }>;
export function journalClubDeckEqual(left: unknown, right: unknown) {
  const canonical = (value: unknown): unknown => Array.isArray(value) ? value.map(canonical) : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => a.localeCompare(b)).map(([key, item]) => [key, canonical(item)])) : value;
  return JSON.stringify(canonical(left)) === JSON.stringify(canonical(right));
}

export function journalClubDeckFigure(candidate: JournalClubCandidate): JournalClubDeckFigure | undefined {
  const asset = candidate.assetRef;
  if (!asset || candidate.availability !== "available") return;
  return { candidateId: candidate.id, assetId: asset.id, sha256: asset.sha256, width: asset.width, height: asset.height, mime: asset.mime,
    paperId: candidate.paperId, attachmentKey: candidate.attachmentKey, sourceSha256: candidate.sourceSha256 ?? null,
    page: candidate.page ?? null, figureNumber: candidate.figureNumber ?? null, crop: candidate.crop ?? null };
}
export function journalClubInitialDeck(run: JournalClubRun, title: string): JournalClubDeckPlan {
  const report = run.reviewedReport || run.report;
  const sections: Row[] = report?.sections || [], selected: Row[] = (run.selections || []).filter((item: Row) => item.selected);
  const pages: JournalClubDeckPage[] = [{ id: "cover", kind: "cover", title, body: "多文献组会汇报", caption: "", sourceReferences: [] }];
  const used = new Set<string>();
  for (const [index, page] of journalClubPlan(reportText(run), title).entries()) {
    const section = sections.find(section => page.title === section.title || page.title.startsWith(`${section.title}（续`));
    pages.push({ id: `text-${index + 1}`, kind: "text", title: page.title, body: page.body, caption: "", sourceReferences: [...(section?.sourceReferences || [])] });
    for (const selection of selected.filter(item => !used.has(item.candidateId) && (item.reportSectionIds?.includes(section?.id) || !item.reportSectionIds?.length && section?.id === "results"))) {
      const candidate = run.figures.find(candidate => candidate.id === selection.candidateId);
      if (!candidate) throw Error("已选图片不属于当前汇报，请重新核对图片选择。");
      used.add(candidate.id);
      const figure = journalClubDeckFigure(candidate);
      pages.push({ id: `figure-${candidate.id}`, kind: "figure", title: `${candidateNumberLabel(candidate)} · 原图`, body: selection.usageNote || "请填写本页主要结论或展示用途。",
        caption: candidate.caption || "原图图注未提供", sourceReferences: [...(section?.sourceReferences || [])], figure, imageSkipped: false });
    }
  }
  for (const selection of selected.filter(item => !used.has(item.candidateId))) {
    const candidate = run.figures.find(candidate => candidate.id === selection.candidateId);
    if (!candidate) throw Error("已选图片不属于当前汇报，请重新核对图片选择。");
    const figure = journalClubDeckFigure(candidate);
    pages.push({ id: `figure-${candidate.id}`, kind: "figure", title: `${candidateNumberLabel(candidate)} · 原图`, body: selection.usageNote || "请填写本页主要结论或展示用途。", caption: candidate.caption || "原图图注未提供", sourceReferences: [], figure, imageSkipped: false });
  }
  return { formatVersion: 1, runId: run.id, workspaceId: run.workspaceId, baseRevision: run.revision, title, pages };
}
export function journalClubDeckPlan(run: JournalClubRun, title: string): JournalClubDeckPlan {
  return structuredClone(run.deckPlan || journalClubInitialDeck(run, title));
}
const lines = (text: string, width: number) => text.split("\n").reduce((sum, line) => sum + Math.max(1, Math.ceil(textWidth(line) / width)), 0);
export function journalClubDeckTable(body: string): string[][] | undefined {
  const lines = body.trim().split("\n").map(line => line.trim());
  if (lines.length < 3 || lines.some(line => !line.startsWith("|") || !line.endsWith("|"))) return;
  const rows = lines.map(line => line.slice(1, -1).split("|").map(cell => cell.trim())), width = rows[0].length;
  if (width < 2 || width > 4 || rows.some(row => row.length !== width) || rows.length > 9 || !rows[1].every(cell => /^:?-{3,}:?$/.test(cell))) return;
  return [rows[0], ...rows.slice(2)];
}
export function validateJournalClubDeck(plan: JournalClubDeckPlan, run?: JournalClubRun) {
  if (plan.formatVersion !== 1 || !plan.pages.length || plan.pages.length > 30 || plan.pages[0].kind !== "cover" || !plan.title.trim()) throw Error("页计划需要封面和1至30张页面。");
  if (run && (plan.runId !== run.id || plan.workspaceId !== run.workspaceId)) throw Error("页计划不属于当前组会或工作区。");
  const ids = new Set<string>();
  for (const [index, page] of plan.pages.entries()) {
    if (!page.id || ids.has(page.id) || index > 0 && page.kind === "cover" || !page.title.trim()) throw Error("页计划有重复标识、空标题或重复封面。");
    ids.add(page.id);
    if (textWidth(page.title) > (page.kind === "cover" ? 100 : 65)) throw Error(`第${index + 1}页标题过长，请保留完整短标题。`);
    if (lines(page.body, page.kind === "figure" ? 16 : 42) > (page.kind === "cover" ? 5 : 13)) throw Error(`第${index + 1}页正文或公式过长，请拆页或调整完整段落后保存。`);
    if (lines(page.caption, 60) > 2) throw Error(`第${index + 1}页图注超过两行，请将长来源放入备注。`);
    if (page.kind === "figure" && !page.figure && page.imageSkipped !== true) throw Error(`第${index + 1}页缺少图片，请明确跳过或替换。`);
    if (page.figure && run) {
      const candidate = run.figures.find(candidate => candidate.id === page.figure?.candidateId), actual = candidate && journalClubDeckFigure(candidate);
      if (!actual || !journalClubDeckEqual(actual, page.figure)) throw Error(`第${index + 1}页图资产、附件版本或物理页已变化，请重新选择。`);
    }
  }
}
export async function loadJournalClubDeckImages(plan: JournalClubDeckPlan, run: JournalClubRun, call: CoreCall): Promise<JournalClubDeckImages> {
  validateJournalClubDeck(plan, run);
  const images: JournalClubDeckImages = {}; let total = 0;
  for (const page of plan.pages) {
    const figure = page.figure;
    if (!figure || images[figure.assetId]) continue;
    const asset = await call("journal-club.asset.read", { workspaceId: run.workspaceId, runId: run.id, assetId: figure.assetId });
    const bytes = await verifiedImageBytes(asset, figure.sha256);
    if (!["image/png", "image/jpeg"].includes(asset.mime) || asset.mime !== figure.mime || asset.width !== figure.width || asset.height !== figure.height) throw Error("图片格式或尺寸与审核页计划不同，请重新裁剪或选择 PNG/JPEG。");
    total += bytes.byteLength;if (total > 64 * 1024 * 1024) throw Error("本次图片超过64 MiB，请拆成多份汇报；原计划保留。");
    images[figure.assetId] = { base64: asset.base64, mime: asset.mime, sha256: asset.sha256, width: asset.width, height: asset.height };
  }
  return images;
}
export async function saveJournalClubDeck(call: CoreCall, run: JournalClubRun, plan: JournalClubDeckPlan): Promise<JournalClubRun> {
  validateJournalClubDeck(plan, run);
  const confirmed = (result: JournalClubRun) => result.id === run.id && result.workspaceId === run.workspaceId
    && Boolean(result.deckPlan?.reviewedAt) && result.deckPlan?.baseRevision === result.revision
    && result.deckPlan?.title === plan.title && journalClubDeckEqual(result.deckPlan?.pages, plan.pages);
  try {
    const saved = await call("journal-club.deck.save", { workspaceId: run.workspaceId, runId: run.id, expectedRevision: run.revision, expectedUpdatedAt: run.updatedAt, confirmed: true, plan });
    const result = saved.run || saved;
    if (!confirmed(result)) throw Error("页计划保存回执与当前修订不一致。");
    validateJournalClubDeck(result.deckPlan, result);
    return result as JournalClubRun;
  } catch (failure) {
    try {
      const saved = await call("journal-club.run.get", { workspaceId: run.workspaceId, id: run.id }), result = saved.run || saved;
      if (confirmed(result)) { validateJournalClubDeck(result.deckPlan, result);return result as JournalClubRun; }
    } catch { /* Preserve the original save failure when readback cannot confirm it. */ }
    throw failure;
  }
}
export function journalClubDeckPageSource(page: JournalClubDeckPage, run?: JournalClubRun) {
  if (page.figure) {
    return `${page.figure.figureNumber || "原图号未核验"} · ${page.figure.page ? `PDF物理第${page.figure.page}页` : "物理页未核验"} · 论文及版本见备注`;
  }
  return page.sourceReferences.length ? `来源：${page.sourceReferences.length}条实际片段；完整来源见备注` : "来源与阅读范围见备注";
}
export function containJournalClubImage(width: number, height: number) {
  const box = { x: 5.5, y: 1.55, w: 7.1, h: 4.65 }, scale = Math.min(box.w / width, box.h / height), w = width * scale, h = height * scale;
  return { x: box.x + (box.w - w) / 2, y: box.y + (box.h - h) / 2, w, h };
}
export async function journalClubDeckFromPlan(plan: JournalClubDeckPlan, images: JournalClubDeckImages, metadata: JournalClubMetadata = {}): Promise<Uint8Array> {
  validateJournalClubDeck(plan);
  const { default: PptxGenJS } = await import("pptxgenjs"), ppt = new PptxGenJS();
  ppt.layout = "LAYOUT_WIDE";ppt.title = plan.title;ppt.author = "Research Workbench";ppt.subject = "已审核组会页计划；原图与可编辑文字";
  ppt.theme = { headFontFace: "Microsoft YaHei", bodyFontFace: "Microsoft YaHei" };
  for (const [index, page] of plan.pages.entries()) {
    const slide = ppt.addSlide();slide.background = { color: "FFFFFF" };
    slide.addText(page.title, { x: 0.7, y: page.kind === "cover" ? 1.3 : 0.4, w: 11.9, h: page.kind === "cover" ? 2.3 : 0.9, fontSize: page.kind === "cover" ? 30 : 24, bold: true, color: "111111", margin: 0, valign: "middle" });
    const table = page.kind === "text" && journalClubDeckTable(page.body);
    if (table) slide.addTable(table.map((row, i) => row.map(text => ({ text, options: { bold: i === 0, fill: { color: i === 0 ? "F1F1F1" : "FFFFFF" } } }))), { x: 0.7, y: 1.55, w: 11.9, h: 4.65, rowH: 0.65, fontSize: 18, color: "111111", border: { pt: 0.5, color: "777777" }, margin: 0.12, autoPage: false });
    else slide.addText(page.body, { x: 0.7, y: page.kind === "cover" ? 4.1 : 1.55, w: page.kind === "figure" ? 4.5 : 11.9, h: page.kind === "cover" ? 1.6 : 4.65, fontSize: 20, color: "111111", margin: 0, valign: "top", breakLine: false, paraSpaceAfter: 8, lineSpacingMultiple: 1.12 });
    if (page.figure) {
      const image = images[page.figure.assetId];
      if (!image || image.sha256 !== page.figure.sha256 || image.width !== page.figure.width || image.height !== page.figure.height || image.mime !== page.figure.mime) throw Error(`第${index + 1}页没有对应的已核验图片，未导出。`);
      const bytes = Uint8Array.from(atob(image.base64), char => char.charCodeAt(0)), digest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), value => value.toString(16).padStart(2, "0")).join("");
      if (digest !== page.figure.sha256) throw Error("导出图片字节与审核计划不同，未导出。");
      slide.addImage({ data: `data:${image.mime};base64,${image.base64}`, ...containJournalClubImage(image.width, image.height) });
    } else if (page.kind === "figure") slide.addText("本页图片已明确跳过", { x: 5.5, y: 3.1, w: 7.1, h: 0.6, fontSize: 18, color: "444444", margin: 0 });
    if (page.caption) slide.addText(page.caption, { x: 0.7, y: 6.45, w: 11.9, h: 0.55, fontSize: 14, color: "222222", margin: 0 });
    const source = page.figure ? `${page.figure.figureNumber || "原图号未核验"} · ${page.figure.page ? `PDF物理第${page.figure.page}页` : "物理页未核验"} · 论文及版本见备注` : journalClubDeckPageSource(page);
    slide.addText(source + (/\$|\\(?:frac|begin|sum)/.test(page.body) ? " · 公式保留LaTeX文本" : ""), { x: 0.7, y: 7.12, w: 11.2, h: 0.22, fontSize: 11, color: "555555", margin: 0 });
    slide.addText(`${index + 1} / ${plan.pages.length}`, { x: 12, y: 7.12, w: 0.6, h: 0.22, fontSize: 11, color: "555555", margin: 0, align: "right" });
    const binding = page.figure ? `candidateId: ${page.figure.candidateId}\nassetId: ${page.figure.assetId}\npaperId: ${page.figure.paperId}\nattachmentKey: ${page.figure.attachmentKey}\nPDF SHA256: ${page.figure.sourceSha256 || "未知"}\n图片 SHA256: ${page.figure.sha256}\n物理页: ${page.figure.page ?? "未知"}\n原图号: ${page.figure.figureNumber || "未核验"}\n裁剪: ${JSON.stringify(page.figure.crop?.pdfRect || null)}` : "本页没有嵌入原图。";
    const pageSources = (metadata.sources || []).filter(source => source.reference && page.sourceReferences.includes(source.reference));
    slide.addNotes(`${plan.title}\n页ID: ${page.id}\n页计划版本: ${plan.baseRevision}\n${binding}\n本页原文引用: ${page.sourceReferences.join("、") || "无"}\n本页原文来源：\n${sourceNotes(pageSources)}\n\n本页正文与图注：\n${page.body}\n${page.caption}\n\n${metadata.description || ""}\n\n完整来源：\n${sourceNotes(metadata.sources || [])}\n\n公式为可编辑LaTeX文字，未转换为Office公式对象。`);
  }
  return new Uint8Array((await ppt.write({ outputType: "arraybuffer" })) as ArrayBuffer);
}
