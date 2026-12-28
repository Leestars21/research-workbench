import { parsePaperLink } from "../../shared/attachments.ts";
import type { ProjectContextBundle } from "../../shared/contracts.ts";
import type { Row } from "../../shared/api.ts";

export const projectCitationPrefix = "rwb://project-cite/";
export const repositoryFailure = (value: Row | string | undefined) => typeof value === "string" ? value : [value?.message, value?.nextAction].filter(Boolean).join("；");

export function projectFileLocation(locator: Row | undefined) {
  if (!locator?.relativePath) return "";
  const cell = locator.lineBasis === "notebook-cell" ? ` · 第 ${locator.cellIndex || "未知"} 个单元${locator.cellType ? ` (${locator.cellType})` : ""}` : "";
  const lines = locator.lineStart ? ` · ${cell ? "单元内" : "文件"}第 ${locator.lineStart}–${locator.lineEnd || locator.lineStart} 行` : "";
  return `文件：${locator.relativePath}${cell}${lines}`;
}

export function projectScopeMatches(actual: Row, expected: Row) {
  if (actual?.kind !== "project" || actual.projectId !== expected.projectId || actual.mode !== expected.mode) return false;
  if (expected.mode !== "selected") return true;
  return ["paperIds", "noteIds", "sessionIds", "messageIds", "fileIds"].every(key => Array.isArray(actual.selected?.[key]) && JSON.stringify([...actual.selected[key]].sort()) === JSON.stringify([...(expected.selected?.[key] || [])].sort()));
}

export function projectFileStatus(file: Row) {
  const files: Row[] = Array.isArray(file.files) ? file.files : [];
  const searchable = files.filter(item => item.searchable).length;
  return searchable ? `${searchable}/${files.length} 个文件可检索文字` : "原文件已保存，尚无可检索文字";
}

/** A legacy conclusion object remains in Core unless the user edits it into text. */
export function projectFormSaveArgs(form: Row) {
  const args: Row = { ...form, expectedUpdatedAt: form.updatedAt };
  if (typeof args.conclusions !== "string") delete args.conclusions;
  return args;
}

/** Only references and physical pages actually present in this answer's saved context link. */
export function annotateProjectAnswer(text: string, bundle?: ProjectContextBundle): string {
  if (!bundle) return text;
  const known = new Set(bundle.items.map(item => item.reference));
  return text.split(/(```[\s\S]*?(?:```|$)|`[^`\n]*`)/g).map((part, index) => {
    if (index % 2) return part;
    const pages = part.replace(/\[([^\]\n]*)\]\((rwb:\/\/paper\/[^)\s]+)\)/g, (whole, label: string, href: string) => {
      const link = parsePaperLink(href);
      if (!link?.page) return whole;
      const matches = bundle.items.filter(item => item.sourceKind === "paper" && item.paperId === link.paperId && item.pageLinkable === true && item.page === link.page);
      const match = matches.find(item => link.attachmentKey ? item.attachmentKey === link.attachmentKey : !item.attachmentKey || item.attachmentKey === "local");
      const unambiguous = !link.attachmentKey && new Set(matches.map(item => item.attachmentKey)).size === 1 && matches.length > 0;
      return match || unambiguous ? whole : `${label || `第 ${link.page} 页`}（页码未核对）`;
    });
    return pages.replace(/\[((?:P\d{1,4})(?:\s*[,，、;；]\s*P\d{1,4})*)\](?!\()/g, (whole, references: string) => {
      const marks = references.split(/\s*[,，、;；]\s*/);
      if (!marks.some(mark => known.has(mark))) return whole;
      return marks.map(mark => known.has(mark) ? `[${mark}](${projectCitationPrefix}${mark})` : `\\[${mark}\\]`).join(" ");
    });
  }).join("");
}
