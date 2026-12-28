import type { ReactNode } from "react";

/** The same composer shell hosts normal and object-bound research conversations. */
export default function UnifiedAgentComposer({ input, toolbar }: { input: ReactNode; toolbar: ReactNode }) {
  return <div className="unified-agent-composer">
    <div className="unified-agent-input">{input}</div>
    <div className="unified-agent-toolbar" aria-label="Agent 输入工具栏">{toolbar}</div>
  </div>;
}
