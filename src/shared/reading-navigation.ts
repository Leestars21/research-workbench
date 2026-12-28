import type { Row } from "./api.ts";
import type { ReadingMessageScope } from "./business-contracts.ts";

/** Only a saved matching summary supplies the local-message grant; prose is never parsed as permission. */
export function readingMessageScope(summary: Row | undefined, workspaceId: string, sessionId: string): ReadingMessageScope | undefined {
  if (!summary) return;
  if (summary.formatVersion !== 1 || summary.evidenceRole !== "navigation-only" || summary.workspaceId !== workspaceId
    || summary.sessionId !== sessionId || typeof summary.id !== "string" || !summary.id || summary.id.length > 128 || !Number.isSafeInteger(summary.version) || summary.version < 1
    || !/^[a-f0-9]{64}$/.test(summary.inputFingerprint || "") || !Array.isArray(summary.messageRefs) || summary.messageRefs.length > 128
    || summary.messageRefs.some((ref: Row) => typeof ref.messageId !== "string" || !ref.messageId || ref.messageId.length > 128 || !/^[a-f0-9]{64}$/.test(ref.contentSha256 || ""))
    || new Set(summary.messageRefs.map((ref: Row) => ref.messageId)).size !== summary.messageRefs.length)
    throw Error("续接摘要的工作区、会话或原消息版本不完整，请重新读取已保存摘要；尚未发送。");
  return { sessionId, summaryId: summary.id, summaryVersion: summary.version, inputFingerprint: summary.inputFingerprint,
    messageRefs: structuredClone(summary.messageRefs) };
}
