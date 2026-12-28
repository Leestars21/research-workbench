import type { Row } from "./api";
import {
  journalClubPlan,
  pageSourceFooter,
  sourceNotes,
  type JournalClubMetadata,
} from "./deck-plan.ts";
export { journalClubPlan } from "./deck-plan.ts";
export type { JournalClubMetadata, JournalClubSource } from "./deck-plan.ts";
export async function evidenceWorkbook(evidence: Row[]): Promise<Uint8Array> {
  const { default: writeExcelFile } = await import("write-excel-file/browser");
  const rows = [
    ["论文", "字段", "值", "原文", "页码", "来源", "核验"],
    ...evidence.map((e) => [
      e.paperId,
      e.field,
      e.value,
      e.quote,
      e.page,
      e.source,
      e.verification,
    ]),
  ].map((row) =>
    row.map((value) => ({ value: String(value ?? ""), type: String })),
  );
  const blob = await writeExcelFile(
    rows,
    {
      sheet: "证据矩阵",
      columns: Array.from({ length: 7 }, () => ({ width: 25 })),
    },
    { fontSize: 10 },
  ).toBlob();
  return new Uint8Array(await blob.arrayBuffer());
}
export async function journalClubDeck(
  content: string,
  titleText: string,
  doi = "",
  metadata: JournalClubMetadata = {},
): Promise<Uint8Array> {
  const pages = journalClubPlan(content, titleText);
  const { default: PptxGenJS } = await import("pptxgenjs");
  const ppt = new PptxGenJS();
  ppt.layout = "LAYOUT_WIDE";
  ppt.author = "Research Workbench";
  ppt.subject = "来源原文与工作站笔记导出；未替代科研内容核验";
  ppt.title = titleText;
  ppt.theme = {
    headFontFace: "Microsoft YaHei",
    bodyFontFace: "Microsoft YaHei",
  };
  const title = ppt.addSlide();
  title.addText(titleText, {
    x: 0.7,
    y: 1.1,
    w: 11.9,
    h: 2.8,
    fontSize: 28,
    color: "20252B",
    breakLine: false,
  });
  title.addText(metadata.description || "文献资料导出 · 请核验来源与原文", {
    x: 0.7,
    y: 4,
    w: 11,
    h: 1.1,
    fontSize: 16,
  });
  title.addNotes(
    `${titleText}\nDOI: ${doi}\n${metadata.description || "素材来源为工作站笔记或已审查提纲，尚未替代科研内容核验。"}\n\n${sourceNotes(metadata.sources || [])}\n\n原始 Markdown 全文：\n${content}`,
  );
  pages.forEach((page, i) => {
    const slide = ppt.addSlide();
    slide.addText(page.title, {
      x: 0.7,
      y: 0.38,
      w: 11.9,
      h: 0.9,
      fontSize: 24,
      bold: true,
      color: "20252B",
      margin: 0,
      valign: "middle",
    });
    slide.addText(page.body, {
      x: 0.7,
      y: 1.55,
      w: 11.9,
      h: 5.15,
      fontSize: 18,
      margin: 0,
      valign: "top",
      paraSpaceAfter: 8,
      lineSpacingMultiple: 1.12,
      color: "20252B",
    });
    slide.addNotes(
      `${titleText}\nDOI: ${doi}\n正文第 ${i + 1} / ${pages.length} 页。来源为工作站笔记/提纲，需对照原文核验。\n\n${page.links.map((link) => `${link.label}: ${link.href}`).join("\n")}\n\n${sourceNotes(metadata.sources || [])}\n\n本页原始 Markdown：\n${page.original}`,
    );
    slide.addText(pageSourceFooter(page, doi, metadata.sources), {
      x: 0.7,
      y: 7.02,
      w: 11.2,
      h: 0.25,
      fontSize: 9,
      color: "6B747D",
      margin: 0,
    });
    slide.addText(`${i + 1} / ${pages.length}`, {
      x: 12,
      y: 7.02,
      w: 0.6,
      h: 0.25,
      fontSize: 9,
      color: "6B747D",
      margin: 0,
      align: "right",
    });
  });
  return new Uint8Array(
    (await ppt.write({ outputType: "arraybuffer" })) as ArrayBuffer,
  );
}
