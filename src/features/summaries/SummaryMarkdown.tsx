import "../../shared/reading-provenance.css";
import ReactMarkdown from "react-markdown";
import remarkMath from "remark-math";
import remarkGfm from "remark-gfm";
import rehypeKatex from "rehype-katex";
import { Children, type ReactNode } from "react";
import { remarkReadableEmphasis } from "../../shared/markdown-emphasis";
import { summaryReadingView, summaryReadingWarnings } from "./summary-reading-view.ts";

function SummaryParagraph({ children }: { children?: ReactNode }) {
  const parts = Children.toArray(children);
  const text = parts.every(part => typeof part === "string") ? parts.join("") : "";
  // Only a standalone source-number list folds. Conclusions and missing-evidence claims
  // remain in the reading text, and linked citations keep their original click targets.
  if (/^(?:来源|依据|证据)(?:编号|标记)?[：:]\s*(?:\[?E\d+\]?[\s、，,;；]*){3,}[。.]?$/u.test(text.trim()))
    return <details className="summary-inline-sources"><summary>原文中的来源编号</summary><p>{children}</p></details>;
  const first = typeof parts[0] === "string" ? parts[0] : "";
  const label = first.match(/^(〔(?:原文|综合|AI\s*建议|未找到)〕)\s*/u);
  if (!label) return <p>{children}</p>;
  return <p><span className="summary-source-label">{label[1]}</span>{first.slice(label[0].length)}{parts.slice(1)}</p>;
}

/**
 * Renders the Markdown of a summary. Raw HTML in the text is not interpreted, remote
 * images are not loaded, and links are handed to the shell instead of being followed.
 */
export function SummaryMarkdown({
  text,
  onLink,
}: {
  text: string;
  onLink?: (href: string) => void;
}) {
  const reading = summaryReadingView(text);
  return (
    <div className="summary-markdown">
      {summaryReadingWarnings(reading.metadata).map(warning => <p className="summary-reading-warning" role="note" key={warning}>{warning}</p>)}
      {reading.metadata && <details className="summary-provenance"><summary>来源与生成记录</summary><pre>{reading.metadata}</pre></details>}
      <ReactMarkdown
        remarkPlugins={[remarkMath, remarkGfm, remarkReadableEmphasis]}
        rehypePlugins={[rehypeKatex]}
        urlTransform={(url) => (/^(rwb:|https?:|#)/.test(url) ? url : "")}
        components={{
          p: ({ children }) => <SummaryParagraph>{children}</SummaryParagraph>,
          strong: ({ children }) => <strong className={/^(?:〔(?:原文|综合|AI\s*建议|未找到)〕)$/.test(Children.toArray(children).join("")) ? "summary-source-label" : undefined}>{children}</strong>,
          img: ({ alt }) => (
            <span className="muted">[图片未加载：{alt || "无说明"}]</span>
          ),
          a: ({ href, children }) => (
            <a
              href={href}
              onClick={(event) => {
                event.preventDefault();
                if (href) onLink?.(href);
              }}
            >
              {children}
            </a>
          ),
        }}
      >
        {reading.body}
      </ReactMarkdown>
    </div>
  );
}
