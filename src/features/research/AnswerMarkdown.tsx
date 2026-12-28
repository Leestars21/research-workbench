import ReactMarkdown from "react-markdown";
import remarkMath from "remark-math";
import remarkGfm from "remark-gfm";
import rehypeKatex from "rehype-katex";
import { remarkReadableEmphasis } from "../../shared/markdown-emphasis";
import { citeTarget } from "./library-qa.ts";

export type CiteState = "known" | "abstract" | "unlinked" | "unknown";

const CITE_TITLES: Record<CiteState, string> = {
  known: "查看这条依据",
  abstract: "这条依据只是摘要，不是全文",
  unlinked: "这条依据的页码未与当前 PDF 核验",
  unknown: "回答引用了没有提供给模型的依据，无法核对",
};

/**
 * A model answer as Markdown. Citations arrive as `rwb-cite:` links (see `renderAnswer`)
 * and become chips; every other link is handed to the caller, never followed directly.
 * Remote images are not loaded.
 */
export function AnswerMarkdown({
  text,
  onLink,
  onCite,
  citeState,
  activeLabel,
}: {
  text: string;
  onLink: (href: string) => void;
  onCite: (label: string) => void;
  citeState: (label: string) => CiteState;
  activeLabel?: string;
}) {
  return (
    <ReactMarkdown
      remarkPlugins={[remarkMath, remarkGfm, remarkReadableEmphasis]}
      rehypePlugins={[rehypeKatex]}
      urlTransform={(url) => (/^(rwb-cite:|rwb:\/\/|https?:\/\/|#)/.test(url) ? url : "")}
      components={{
        img: ({ alt }) => <span className="muted">[图片：{alt || "未加载"}]</span>,
        a: ({ href, children }) => {
          const label = href ? citeTarget(href) : undefined;
          if (label) {
            const state = citeState(label);
            return (
              <button
                type="button"
                className="cite-chip"
                data-state={state}
                aria-pressed={activeLabel === label}
                title={CITE_TITLES[state]}
                onClick={() => onCite(label)}
              >
                {label}
                {state === "unknown" ? " ?" : ""}
              </button>
            );
          }
          return (
            <a
              href={href}
              onClick={(event) => {
                event.preventDefault();
                if (href) onLink(href);
              }}
            >
              {children}
            </a>
          );
        },
      }}
    >
      {text}
    </ReactMarkdown>
  );
}
