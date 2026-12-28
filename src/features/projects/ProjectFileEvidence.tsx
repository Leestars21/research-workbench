import type { Row } from "../../shared/api";
import { useEffect, useRef } from "react";
import "./projects.css";

export default function ProjectFileEvidence({ value }: { value: Row }) {
  const target = value.target;
  const lines = String(value.text || "").split("\n");
  const element = useRef<HTMLElement>(null);
  useEffect(() => { element.current?.querySelector(`[data-source-line="${target.lineStart}"]`)?.scrollIntoView({ block: "center" }); }, [target.lineStart]);
  return <section ref={element} className="project-file-evidence" aria-label="已核验代码来源">
    <p>{target.relativePath} · 资料 {target.fileId} · v{target.revision}</p>
    <p className="muted">仓库快照：{target.treeHash} · 原文件 SHA256：{value.contentFingerprint}</p>
    <pre tabIndex={0} aria-label={`代码第 ${target.lineStart}–${target.lineEnd} 行`}><code>{lines.map((line, index) => <span key={index} data-source-line={index + 1} data-selected={index + 1 >= target.lineStart && index + 1 <= target.lineEnd || undefined} style={{ display: "block", background: index + 1 >= target.lineStart && index + 1 <= target.lineEnd ? "var(--accent-soft)" : undefined }}>{String(index + 1).padStart(4)}  {line}</span>)}</code></pre>
  </section>;
}
