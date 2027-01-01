import { callInWorkspace, getWorkspaceIdentity } from "../../shared/api";
import { libraryPageSize } from "./table-model";
import { libraryAuthors } from "./table-model";

// Zotero file imports use CSL creator names. Other sources may still use plain strings or Zotero creators.
export function localAuthors(authors: unknown) {
  if (!Array.isArray(authors)) return "";
  return libraryAuthors({ authors: authors.filter(Boolean).map(author => {
    if (typeof author === "string") return author;
    return author.literal || [author.given, author.family].filter(Boolean).join(" ") || author;
  }) });
}

export type Filters = { query: string; tagId: string; groupId: string; includeDescendants: boolean; offset: number };
export type Tag = { id: string; name: string };
export type Group = Tag & { parentId: string | null; revision: number };
type Metadata = { id: string; title: string; year?: unknown; authors?: unknown; doi?: unknown };
export type Page = { items: (Metadata & { revision: number })[]; total: number; offset: number; limit: number };
export type Detail = { metadata: Metadata; revision: number; userTags: Tag[]; groupIds: string[]; origin: { sourceId: string; sourceItemKey: string } };
export type Format = "ris" | "bibtex" | "csl-json";
export type Preview = {
  contractVersion: 1; format: Format; selectedIds: string[]; content: string; contentSha256: string;
  losses: { itemId: string; field: string; code: string }[];
};

function check(ok: unknown): asserts ok {
  if (!ok) throw Error("本地库返回的数据与当前操作不匹配，请刷新后重试。");
}
function identifier(id: unknown): id is string {
  return typeof id === "string" && !!id.trim() && id.length <= 256;
}
function revision(value: number) {
  return Number.isSafeInteger(value) && value > 0;
}
function unique(ids: string[]) {
  return ids.every(identifier) && new Set(ids).size === ids.length;
}
function catalog(items: Tag[]) {
  return Array.isArray(items) && items.every(item => item && typeof item.name === "string" && item.name.trim()) && unique(items.map(item => item.id));
}

export function localLibrary(workspaceId: string) {
  async function request<T>(op: string, args: Record<string, unknown> = {}): Promise<T> {
    const value = await callInWorkspace(workspaceId, "localLibrary." + op, args);
    check(getWorkspaceIdentity() === workspaceId);
    return value;
  }
  async function update(record: Detail, change: { tags: string[] } | { groupIds: string[] }) {
    const paperId = record.metadata.id, expectedRevision = record.revision;
    check(identifier(paperId) && revision(expectedRevision));
    const result = await request<{ paperId: string; revision: number }>(
      "tags" in change ? "tags.set" : "memberships.set", { paperId, expectedRevision, ...change },
    );
    check(result.paperId === paperId && result.revision === expectedRevision + 1 && revision(result.revision));
    return result.revision;
  }
  return {
    async list({ query, tagId, groupId, includeDescendants, offset }: Filters) {
      const limit = libraryPageSize;
      const page = await request<Page>("records.list", { query, tagId, groupId, includeDescendants, offset, limit });
      check(page.offset === offset && page.limit === limit && Number.isSafeInteger(page.total) && page.total >= 0);
      check(Array.isArray(page.items) && page.items.length <= limit && unique(page.items.map(row => row.id)));
      check(page.items.every(row => typeof row.title === "string" && revision(row.revision)));
      return page;
    },
    async get(paperId: string) {
      check(identifier(paperId));
      const record = await request<Detail>("record.get", { paperId });
      check(record.metadata?.id === paperId && typeof record.metadata.title === "string" && revision(record.revision));
      check(catalog(record.userTags) && Array.isArray(record.groupIds) && unique(record.groupIds));
      check(typeof record.origin?.sourceId === "string" && typeof record.origin.sourceItemKey === "string");
      return record;
    },
    async tags() {
      const { items } = await request<{ items: Tag[] }>("tags.list");
      check(catalog(items));
      return items;
    },
    async groups() {
      const { items } = await request<{ items: Group[] }>("groups.list");
      check(catalog(items) && items.every(g => revision(g.revision) && (g.parentId === null || identifier(g.parentId))));
      return items;
    },
    setTags: (record: Detail, tags: string[]) => update(record, { tags }),
    setMemberships: (record: Detail, groupIds: string[]) => update(record, { groupIds }),
    async create(name: string, parentId: string | null) {
      const group = await request<Group>("groups.create", { name: name.trim(), parentId });
      check(identifier(group.id) && group.name === name.trim() && group.parentId === parentId && group.revision === 1);
    },
    async move(group: Group, parentId: string | null) {
      const result = await request<{ id: string; revision: number }>("groups.move", {
        groupId: group.id, parentId, expectedRevision: group.revision,
      });
      check(result.id === group.id && result.revision === group.revision + 1 && revision(result.revision));
    },
    async preview(format: Format, selectedIds: string[]) {
      check(selectedIds.length && unique(selectedIds));
      const result = await request<Preview>("export.preview", { contractVersion: 1, format, selectedIds });
      check(result.contractVersion === 1 && result.format === format && Array.isArray(result.selectedIds));
      check(result.selectedIds.length === selectedIds.length && result.selectedIds.every((id, i) => id === selectedIds[i]));
      check(typeof result.content === "string" && /^[a-f0-9]{64}$/i.test(result.contentSha256));
      check(Array.isArray(result.losses) && result.losses.every(loss => selectedIds.includes(loss.itemId) &&
        typeof loss.field === "string" && typeof loss.code === "string"));
      return result;
    },
  };
}
export type Library = ReturnType<typeof localLibrary>;
