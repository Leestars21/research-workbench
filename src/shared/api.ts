import { invoke } from "@tauri-apps/api/core";
export type Row = Record<string, any>;
let workspaceIdentity: string | undefined;
export function setWorkspaceIdentity(id?: string) {
  const changed = workspaceIdentity !== id;
  workspaceIdentity = id;
  if (changed && typeof window !== "undefined") window.dispatchEvent(new Event("rwb-feedback-workspace-changed"));
}
export function getWorkspaceIdentity() {
  return workspaceIdentity;
}
export async function call(op: string, args: Row = {}): Promise<any> {
  return invoke("execute", { op, args, workspaceId: workspaceIdentity });
}
export async function callInWorkspace(id: string, op: string, args: Row = {}): Promise<any> {
  if (!id || workspaceIdentity !== id) throw new Error("工作区已切换，请在当前工作区重新操作。");
  return invoke("execute", { op, args, workspaceId: id });
}
export function entries(result: any): Row[] {
  return Array.isArray(result)
    ? result
    : (result?.items ??
        result?.papers ??
        result?.collections ??
        result?.notes ??
        result?.tasks ??
        result?.evidence ??
        []);
}
export function errorText(e: unknown) {
  function reason(value: unknown, depth = 0): string | undefined {
    if (depth > 4) return;
    if (value instanceof Error) return value.message;
    if (typeof value === "string") {
      const text = value.trim();
      if (text.startsWith("{") && text.endsWith("}")) {
        try { return reason(JSON.parse(text), depth + 1); } catch { /* A normal error message may contain braces. */ }
      }
      return value;
    }
    if (value && typeof value === "object" && !Array.isArray(value)) {
      const fields = value as Record<string, unknown>;
      for (const key of ["message", "reason", "description", "error_description", "error", "detail"]) {
        const found = reason(fields[key], depth + 1);
        if (found?.trim()) return found;
      }
    }
  }
  return reason(e) || "操作未完成，尚未取得可读的失败原因。需要进一步排查时可复制诊断记录。";
}
export function paperTitle(p: Row) {
  return p.title || p.data?.title || p.name || p.id || p.key;
}
export function paperId(p: Row) {
  return p.id || p.paperId || p.key;
}
