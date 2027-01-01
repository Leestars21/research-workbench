import { Children, type ReactNode } from "react";
import { ActionFeedback } from "./ActionFeedback";

export function Notice({ children, onDismiss }: { children: ReactNode; onDismiss?: () => void }) {
  const parts = Children.toArray(children);
  const text = (part: ReactNode) => typeof part === "string" || typeof part === "number";
  const message = parts.filter(text).join("");
  return <ActionFeedback message={message || "需要处理的操作"} kind="attention" persistent={parts.some(part => !text(part))} onDismiss={onDismiss}>{parts.filter(part => !text(part))}</ActionFeedback>;
}
