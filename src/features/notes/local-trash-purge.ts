import type { Row } from "../../shared/api.ts";

export type TrashPurgePreview = {
  version: number;
  workspaceId: string;
  trashIds: string[];
  fingerprint: string;
  objects: Row[];
  counts: { objects: number; relations: number; versions: number; managedFiles: number };
  relations: Row[];
  versions: Row[];
  managedFiles: Row[];
  retainedExternal: Row[];
  warnings: string[];
};

export type TrashPurgeOperation = Omit<TrashPurgePreview, "managedFiles" | "relations" | "versions"> & {
  operationId: string;
  status: "completed" | "partial";
  databaseDeleted: boolean;
  files: Row[];
  pendingFiles: number;
  localSaved: boolean;
  zoteroModified: boolean;
  providerConversationDeleted: boolean;
};

function uniqueIds(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(id => typeof id === "string" && Boolean(id.trim())) && new Set(value).size === value.length;
}

export function sameTrashIds(left: unknown, right: unknown): boolean {
  return uniqueIds(left) && uniqueIds(right) && left.length === right.length && left.every(id => right.includes(id));
}

/** Clearing uses the Core's complete list, never the currently filtered rows. */
export function completeTrashIds(result: Row, workspaceId: string): string[] {
  if (!result || !Array.isArray(result.items) || result.nextCursor || typeof result.total === "number" && result.total !== result.items.length)
    throw Error("回收站未返回完整列表，尚未准备清空。请重新读取。");
  if (result.items.some((item: Row) => item.workspaceId && item.workspaceId !== workspaceId))
    throw Error("回收记录的工作区不一致，尚未准备清空。");
  const ids = result.items.map((item: Row) => item.id);
  if (!uniqueIds(ids)) throw Error("回收记录的标识不完整，尚未准备清空。");
  return ids.sort();
}

export function validatePurgePreview(value: Row, workspaceId: string, trashIds: string[]): TrashPurgePreview {
  if (!value || value.version !== 1 || value.workspaceId !== workspaceId || !uniqueIds(trashIds) || !trashIds.length || !sameTrashIds(value.trashIds, trashIds) ||
      typeof value.fingerprint !== "string" || !value.fingerprint || !Array.isArray(value.objects) ||
      !sameTrashIds(value.objects.map((object: Row) => object?.trashId), trashIds) ||
      value.objects.some((object: Row) => !["note", "session", "project"].includes(object.kind) || typeof object.objectId !== "string" || !object.objectId) ||
      value.counts?.objects !== trashIds.length || ["relations", "versions", "managedFiles"].some(key => !Number.isInteger(value.counts?.[key]) || value.counts[key] < 0) ||
      ["relations", "versions", "managedFiles", "retainedExternal", "warnings"].some(key => !Array.isArray(value[key])))
    throw Error("永久删除预览的工作区、选择或影响范围未核对。请重新预览。");
  return structuredClone(value) as TrashPurgePreview;
}

export function operationPreview(value: TrashPurgeOperation): TrashPurgePreview {
  return { ...value, relations: [], versions: [], managedFiles: value.files };
}

export function purgeIsPartial(value: Pick<TrashPurgeOperation, "status" | "pendingFiles" | "files">): boolean {
  return value.status === "partial" || value.pendingFiles > 0 || value.files.some(file => file.status === "pending");
}

export function validatePurgeOperation(value: Row, workspaceId: string, operationId: string, preview?: TrashPurgePreview): TrashPurgeOperation {
  if (!value || value.workspaceId !== workspaceId || value.operationId !== operationId || !["completed", "partial"].includes(value.status) ||
      value.databaseDeleted !== true || value.localSaved !== true || !Number.isInteger(value.pendingFiles) || value.pendingFiles < 0 || !Array.isArray(value.files))
    throw Error("永久删除执行回执的身份或保存状态未核对，请核对本次操作结果。");
  const candidate = validatePurgePreview({ relations: [], versions: [], ...value, managedFiles: value.files }, workspaceId, preview?.trashIds || value.trashIds);
  if (preview && candidate.fingerprint !== preview.fingerprint)
    throw Error("执行回执与已确认的预览不一致，请核对本次操作结果。");
  if (value.zoteroModified !== false || value.providerConversationDeleted !== false)
    throw Error("执行回执的外部资料保留范围未核对，请核对本次操作结果。");
  return { ...structuredClone(value), ...(purgeIsPartial(value as TrashPurgeOperation) ? { status: "partial" } : {}) } as TrashPurgeOperation;
}

export const trashKindLabel = (kind: unknown): string => kind === "project" ? "科研项目" : kind === "session" ? "阅读会话" : "工作站笔记";
