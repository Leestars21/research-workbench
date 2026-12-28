import type { Row } from "./api.ts";
import { paperTabId, pdfTabId } from "./attachments.ts";
import type { NoteReaderTarget } from "./contracts.ts";
import { noteTabId, noteTabTarget } from "./note-tabs.ts";
export type WorkspaceTab = {
  id: string;
  /** `paper`: detail page of a paper. `pdf`: one attachment of a paper. `note`: a workbench note. */
  kind: string;
  title: string;
  paper?: Row;
  source?: Row;
  page?: number;
  noteTarget?: NoteReaderTarget;
  noteMode?: "read" | "edit";
  reloadToken?: number;
};
export const readingStates: Record<string, string> = {
  Inbox: "收件箱",
  "To Read": "待阅读",
  Reading: "阅读中",
  Important: "重点文献",
  Reviewed: "已阅读",
  Rubbish: "暂存回收",
};
export function collectionTree(rows: Row[]) {
  const result: (Row & { depth: number; path: string })[] = [];
  const seen = new Set<string>();
  function visit(parent: string, depth: number, trail: string[]) {
    for (const row of rows.filter(
      (r) => String(r.parentKey || r.parentCollection || "") === parent,
    )) {
      const key = String(row.key || row.id);
      if (seen.has(key)) continue;
      seen.add(key);
      const path = [...trail, row.name || row.title || key];
      result.push({ ...row, depth, path: path.join(" / ") });
      visit(key, depth + 1, path);
    }
  }
  visit("", 0, []);
  for (const row of rows)
    if (!seen.has(String(row.key || row.id)))
      result.push({ ...row, depth: 0, path: row.name || row.key });
  return result;
}
/**
 * Tabs saved in the workspace snapshot, brought to the current model.
 *
 * - `paper` tabs show the detail page of a paper; `pdf` tabs show one attachment of it.
 * - 0.1.3 saved one `pdf-<paperId>` tab per paper. When the saved tab names its attachment
 *   (or a local file) it keeps reading that attachment under the new per-attachment id.
 *   When it does not, the attachment cannot be known: the tab becomes the paper's detail
 *   page so the user chooses, instead of the first PDF being opened on their behalf.
 */
export function restoredTabs(value: unknown): WorkspaceTab[] {
  return restoredWorkspace(value, "").tabs;
}
export function restoredWorkspace(
  value: unknown,
  active: unknown,
): { tabs: WorkspaceTab[]; active: string; unresolved: number } {
  if (!Array.isArray(value)) return { tabs: [], active: "", unresolved: 0 };
  const seen = new Set<string>();
  const renamed = new Map<string, string>();
  const tabs: WorkspaceTab[] = [];
  let unresolved = 0;
  for (const raw of value) {
    if (
      !raw ||
      typeof raw.id !== "string" ||
      typeof raw.title !== "string" ||
      !["pdf", "note", "paper"].includes(raw.kind)
    )
      continue;
    let tab: WorkspaceTab = { ...raw, page: Math.max(1, Number(raw.page) || 1) };
    const paperId = typeof raw.paper?.id === "string" ? raw.paper.id : "";
    if (tab.kind === "paper") {
      if (!paperId) continue;
      tab = { ...tab, id: paperTabId(paperId), source: undefined, page: 1 };
    } else if (tab.kind === "pdf") {
      if (!raw.paper || !raw.source) continue;
      const key =
        typeof raw.source.attachmentKey === "string"
          ? raw.source.attachmentKey
          : "";
      const local = typeof raw.source.path === "string" && raw.source.path;
      if (key && key !== "local" && paperId) {
        tab = { ...tab, id: pdfTabId(paperId, key) };
      } else if (!local) {
        if (!paperId) continue;
        // The attachment is unknown: ask on the detail page rather than guess.
        tab = {
          id: paperTabId(paperId),
          kind: "paper",
          title: tab.title,
          paper: raw.paper,
          page: 1,
        };
        unresolved += 1;
      }
    } else if (tab.kind === "note" && raw.noteTarget !== undefined) {
      const target = noteTabTarget(raw.noteTarget);
      if (!target) continue;
      tab = { ...tab, id: noteTabId(target), noteTarget: target, noteMode: target.source === "workbench" && raw.noteMode === "edit" ? "edit" : "read", page: 1 };
    }
    if (tab.id !== raw.id) renamed.set(raw.id, tab.id);
    if (seen.has(tab.id)) continue;
    seen.add(tab.id);
    tabs.push(tab);
  }
  const wanted = typeof active === "string" ? active : "";
  const target = renamed.get(wanted) || wanted;
  return {
    tabs,
    active: seen.has(target) ? target : tabs[0]?.id || "",
    unresolved,
  };
}
export function appendUniqueExcerpt(content: string, excerpt: string) {
  const text = excerpt.trim();
  if (!text || content.includes(text)) return content;
  return content.trimEnd() + (content.trim() ? "\n\n" : "") + text;
}
