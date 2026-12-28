import type { Row } from "../../shared/api";
export function agentCompletionError(
  event: Row,
  text: string,
): string | undefined {
  const status =
    event.params?.turn?.status || event.params?.stopReason || event.status;
  if (!["completed", "end_turn"].includes(status))
    return `Agent 运行未完整结束（${status || "终态未知"}），保留已收到的内容。`;
  if (!text.trim()) return "Agent 未返回结果。";
}
export function coreSkillStatus(result: Row) {
  const state = result.state || result.status;
  if (["cancelled", "interrupted"].includes(state)) return "Cancelled";
  if (["failed", "error"].includes(state)) return "Failed";
  if (state === "partial" || result.partialCoverage || result.failures?.length)
    return "Partial";
  return "Completed";
}
