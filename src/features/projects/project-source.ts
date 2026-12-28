import type { Row } from "../../shared/api.ts";

export type ProjectFileTarget = { projectId: string; fileId: string; revision: number; treeHash: string; relativePath: string; lineStart: number; lineEnd: number };
const prefix = "rwb://project-file/";

export function projectFileTarget(item: Row): ProjectFileTarget | undefined {
  const version = item.version, locator = item.locator;
  const revision = typeof version?.revision === "string" && /^[1-9]\d*$/.test(version.revision) ? Number(version.revision) : version?.revision;
  if (item.sourceKind !== "user-file" || !item.projectId || !version?.fileId || version.fileId !== locator?.fileId
    || !Number.isInteger(revision) || revision < 1 || typeof version.treeHash !== "string" || !version.treeHash
    || typeof locator.relativePath !== "string" || !locator.relativePath || !Number.isInteger(locator.lineStart) || locator.lineStart < 1
    || !Number.isInteger(locator.lineEnd) || locator.lineEnd < locator.lineStart || locator.lineBasis === "notebook-cell") return;
  return { projectId: item.projectId, fileId: version.fileId, revision, treeHash: version.treeHash,
    relativePath: locator.relativePath, lineStart: locator.lineStart, lineEnd: locator.lineEnd };
}

export function projectFileLink(target: ProjectFileTarget): string {
  const params = new URLSearchParams({ fileId: target.fileId, revision: String(target.revision), treeHash: target.treeHash,
    path: target.relativePath, start: String(target.lineStart), end: String(target.lineEnd) });
  return `${prefix}${encodeURIComponent(target.projectId)}?${params}`;
}

export function parseProjectFileLink(href: string): ProjectFileTarget | undefined {
  if (!href.startsWith(prefix)) return;
  try {
    const url = new URL(href), query = url.searchParams;
    return projectFileTarget({ sourceKind: "user-file", projectId: decodeURIComponent(url.pathname.slice(1)),
      version: { fileId: query.get("fileId"), revision: Number(query.get("revision")), treeHash: query.get("treeHash") },
      locator: { fileId: query.get("fileId"), relativePath: query.get("path"), lineStart: Number(query.get("start")), lineEnd: Number(query.get("end")) } });
  } catch { return; }
}

export function projectFileLinkIsKnown(href: string, items: Row[]): boolean {
  const target = parseProjectFileLink(href);
  return Boolean(target && items.some(item => JSON.stringify(projectFileTarget(item)) === JSON.stringify(target)));
}

/** Read the existing managed version, then reject replacement before showing any new body. */
export async function readProjectFileTarget(call: (op: string, args: Row) => Promise<Row>, target: ProjectFileTarget): Promise<Row> {
  const result = await call("projects.knowledge.read", { projectId: target.projectId, id: target.fileId, path: target.relativePath, maxCharacters: 120_000 });
  if (result.file?.id !== target.fileId || Number(result.file.version) !== target.revision || result.file.treeHash !== target.treeHash
    || result.locator?.relativePath !== target.relativePath || typeof result.text !== "string")
    throw Error("代码来源已换版或定位尚未核实，保留原引用片段；没有打开当前同名文件。");
  if (target.lineEnd > result.text.split("\n").length) throw Error("原引用行段超出当前可核验文字范围，未推测行号。");
  return { ...result, target };
}
