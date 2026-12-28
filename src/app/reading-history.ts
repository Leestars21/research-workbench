import type { Row } from "../shared/api.ts";
import { aiHistoryForModel } from "../shared/source-facts.ts";
import { continuationNavigationText } from "./reading-continuation.ts";

/** A bounded, explicitly labelled history window. Complete records stay in SQLite. */
export function historyWindow(messages: Row[], maxCharacters = 24_000, continuation?: Row) {
  const navigation = continuationNavigationText(continuation);
  const navigationCharacters = Array.from(navigation).length;
  if (navigationCharacters > maxCharacters) throw Error(`续接摘要与来源定位共${navigationCharacters} Unicode字符，超过历史预算${maxCharacters}；请缩小摘要后发送。原记录保留。`);
  const historyLimit = Math.max(0, maxCharacters - navigationCharacters);
  const selected: Row[] = [];
  let characters = 0;
  for (const message of [...messages].reverse()) {
    if (!String(message.text || "").trim()) continue;
    if (message.role === "assistant" && message.status && message.status !== "completed") continue;
    const remaining = historyLimit - characters;
    if (remaining <= 0) break;
    const points = Array.from(message.role === "assistant" ? aiHistoryForModel(String(message.text)) : String(message.text));
    const kept = points.slice(-remaining);
    const text = kept.join("");
    selected.unshift({ id: message.id, role: message.role, text, attemptId: message.attemptId, excerpted: kept.length < points.length });
    characters += kept.length;
  }
  return {
    text: navigation + (selected.length ? "以下是本地历史问答窗口，仅用于延续对话。历史 AI 观点不等同于原文证据，引用必须核对相应来源版本。旧回答中的提取状态属于诊断，新回答不要沿用内部字段名或逐段分类标签，应按论文内容与当前来源事实组织。\n\n" + selected.map(message => `[历史消息 ${message.id || "旧记录"} · ${message.role === "user" ? "用户" : "AI"}${message.excerpted ? " · 节选" : ""}]\n${message.text}`).join("\n\n") + "\n\n本次用户问题：\n" : ""),
    range: { strategy: continuation ? "summary-and-tail-window" : "tail-window", messageIds: selected.map(message => message.id || null), attemptIds: selected.map(message => message.attemptId || null), included: selected.length, omitted: messages.length - selected.length, characters, maxCharacters,
      ...(continuation ? { summaryId: continuation.id, summaryVersion: continuation.version, navigationCharacters, navigationRole: "navigation-only" } : {}) },
  };
}
