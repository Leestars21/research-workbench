import type { Row } from "../../shared/api.ts";
import { readingStates } from "../../shared/workspace.ts";

export const libraryDisplayModeKey = "libraryDisplayMode";
export const libraryTablePreferencesKey = "libraryTablePreferences";
export const libraryPageSize = 50;
export const libraryColumns = [
  { id: "title", label: "标题", width: 380, sortable: true },
  { id: "authors", label: "作者", width: 200, sortable: true },
  { id: "year", label: "年份", width: 84, sortable: true },
  { id: "venue", label: "期刊或会议", width: 220, sortable: false },
  { id: "dateAdded", label: "添加时间", width: 154, sortable: true },
  { id: "dateModified", label: "修改时间", width: 154, sortable: true },
  { id: "status", label: "阅读状态", width: 110, sortable: false },
  { id: "impactFactor", label: "影响因子", width: 110, sortable: false },
  { id: "citationCount", label: "引用数量", width: 110, sortable: false },
] as const;
export type LibraryColumnId = (typeof libraryColumns)[number]["id"];
export type LibrarySortField = "title" | "authors" | "year" | "dateAdded" | "dateModified";
export type LibraryTablePreferences = {
  columns: LibraryColumnId[];
  hidden: LibraryColumnId[];
  widths: Partial<Record<LibraryColumnId, number>>;
  sortField: LibrarySortField;
  sortDirection: "asc" | "desc";
};
const defaultVisible: LibraryColumnId[] = ["title", "authors", "year", "venue", "status"];
export function libraryDisplayMode(value: unknown): "detail" | "table" {
  return value === "table" ? "table" : "detail";
}
export function libraryColumnWidth(id: LibraryColumnId, value: unknown): number {
  const column = libraryColumns.find(column => column.id === id)!;
  return typeof value === "number" && Number.isFinite(value)
    ? Math.round(Math.max(id === "title" ? 180 : 72, Math.min(1000, value)))
    : column.width;
}
export function libraryTablePreferences(value?: unknown): LibraryTablePreferences {
  const raw: Row = value && typeof value === "object" && !Array.isArray(value) ? value as Row : {};
  const known = libraryColumns.map(column => column.id);
  const columns: LibraryColumnId[] = Array.isArray(raw.columns)
    ? [...new Set((raw.columns as unknown[]).filter((id): id is LibraryColumnId => known.includes(id as LibraryColumnId)))]
    : [...known];
  for (const id of known) if (!columns.includes(id)) columns.push(id);
  const hidden = Array.isArray(raw.hidden)
    ? [...new Set((raw.hidden as unknown[]).filter((id): id is LibraryColumnId => id !== "title" && known.includes(id as LibraryColumnId)))]
    : known.filter(id => !defaultVisible.includes(id));
  const widths: Partial<Record<LibraryColumnId, number>> = {};
  for (const id of known) widths[id] = libraryColumnWidth(id, raw.widths?.[id]);
  const sortField = libraryColumns.find(column => column.id === raw.sortField && column.sortable)?.id as LibrarySortField | undefined;
  return { columns, hidden, widths, sortField: sortField || "dateModified", sortDirection: raw.sortDirection === "asc" ? "asc" : "desc" };
}
export function visibleLibraryColumns(preferences: LibraryTablePreferences) {
  return preferences.columns.filter(id => !preferences.hidden.includes(id)).map(id => libraryColumns.find(column => column.id === id)!);
}
export function moveLibraryColumn(preferences: LibraryTablePreferences, id: LibraryColumnId, direction: -1 | 1): LibraryTablePreferences {
  const columns = [...preferences.columns], index = columns.indexOf(id), next = index + direction;
  if (index < 0 || next < 0 || next >= columns.length) return preferences;
  [columns[index], columns[next]] = [columns[next], columns[index]];
  return { ...preferences, columns };
}
export function libraryAuthors(paper: Row): string {
  return Array.isArray(paper.authors) ? paper.authors.map((author: string | Row) => typeof author === "string" ? author : author.name || [author.firstName, author.lastName].filter(Boolean).join(" ")).filter(Boolean).join(", ") : "";
}
export function libraryDate(value: unknown): string {
  if (typeof value !== "string" || !value.trim()) return "—";
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return "—";
  return new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hour12: false }).format(date);
}
/** Match the count to its recorded lookup rather than the latest title metadata source. */
export function libraryCitationSource(paper: Row): string {
  if (typeof paper.citationSource === "string" && paper.citationSource.trim()) return paper.citationSource.trim();
  const snapshots = paper.sourceMetadata;
  const sources = snapshots && typeof snapshots === "object" && !Array.isArray(snapshots)
    ? Object.entries(snapshots).filter(([name, snapshot]) => {
        const data = snapshot as Row | null;
        return name !== "zotero-local-api" && data && data.citationCount === paper.citationCount && (paper.citationUpdatedAt == null || data.citationUpdatedAt === paper.citationUpdatedAt);
      }).map(([name]) => name).sort()
    : [];
  if (!sources.length && snapshots == null && typeof paper.source === "string" && paper.source && paper.source !== "zotero-local-api") sources.push(paper.source);
  return sources.join(" / ") || "来源未记录";
}
export function libraryCell(paper: Row, id: LibraryColumnId): string {
  if (id === "authors") return libraryAuthors(paper) || "—";
  if (id === "dateAdded" || id === "dateModified") return libraryDate(paper[id]);
  if (id === "status") return readingStates[paper.status] || "收件箱";
  if (id === "citationCount") return typeof paper.citationCount === "number" && Number.isFinite(paper.citationCount) && paper.citationCount >= 0 && paper.citationStatus === "fetched" ? String(paper.citationCount) : "—";
  if (id === "impactFactor") return "—";
  const value = paper[id];
  return typeof value === "string" && value.trim() ? value : typeof value === "number" && Number.isFinite(value) ? String(value) : "—";
}
