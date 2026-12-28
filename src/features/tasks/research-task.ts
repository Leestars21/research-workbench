import type { Row } from "../../shared/api.ts";

export function roleTaskState(row: Row): string {
  return ({ running: "正在进行", waiting: "等待下一步", completed: "调研完成", partial: "部分完成", cancelled: "已取消", failed: "未完成", interrupted: "已中断" } as Record<string, string>)[row.state] || "状态待核对";
}

export function roleTaskStage(row: Row): string {
  const steps: Row[] = Array.isArray(row.steps) ? row.steps : [];
  const active = steps.find(step => step.status === "running");
  if (active) return active.label || active.title || "正在处理当前阶段";
  const pending = steps.find(step => step.status === "pending");
  return pending ? pending.label || pending.title || "等待下一阶段" : roleTaskState(row);
}

export function roleTaskVersion(row: Row): string {
  return JSON.stringify([row.runId, row.state, row.updatedAt, row.configVersion]);
}

export function roleTaskUnread(row: Row, viewed: Record<string, string>): boolean {
  return ["completed", "partial", "cancelled", "failed", "interrupted"].includes(row.state) && viewed[row.runId] !== roleTaskVersion(row);
}
