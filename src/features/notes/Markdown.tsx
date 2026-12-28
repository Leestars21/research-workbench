import "../../shared/reading-provenance.css";
import ReactMarkdown from "react-markdown";
import remarkMath from "remark-math";
import remarkGfm from "remark-gfm";
import rehypeKatex from "rehype-katex";
import { remarkReadableEmphasis } from "../../shared/markdown-emphasis";
import { summaryReadingView, summaryReadingWarnings } from "../../shared/summary-reading.ts";
import {
  imageDecision,
  transformUrl,
  type NoteImages,
} from "./markdown-policy";

/**
 * Renders Markdown with GFM tables and KaTeX formulas. Raw HTML in the text is shown as
 * text, never interpreted. Links are passed to `onLink`; the view itself does not navigate.
 * Remote images are not loaded. `images` supplies the pictures of a Zotero note for the
 * `zotero-image:` / `zotero-inline:` references in its Markdown (see `ZoteroNoteBody`).
 */
export function Markdown({
  text,
  onLink,
  images,
  raw = false,
}: {
  text: string;
  onLink?: (href: string) => void;
  images?: NoteImages;
  raw?: boolean;
}) {
  const reading = raw ? { body: text, metadata: "" } : summaryReadingView(text);
  return (
    <>
    {summaryReadingWarnings(reading.metadata).map(warning => <p className="summary-reading-warning" role="note" key={warning}>{warning}</p>)}
    {reading.metadata && <details className="summary-provenance"><summary>来源与生成记录</summary><pre>{reading.metadata}</pre></details>}
    <ReactMarkdown
      remarkPlugins={[remarkMath, remarkGfm, remarkReadableEmphasis]}
      rehypePlugins={[rehypeKatex]}
      urlTransform={(url, key, node) => transformUrl(url, key, node.tagName)}
      components={{
        img: ({ src, alt }) => {
          const decision = imageDecision(
            typeof src === "string" ? src : undefined,
            alt,
            images,
          );
          return decision.kind === "show" ? (
            <img src={decision.src} alt={alt} style={{ maxWidth: "100%" }} />
          ) : (
            <span
              className={
                decision.tone === "warn" ? "muted note-image-missing" : "muted"
              }
            >
              {decision.text}
            </span>
          );
        },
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
    </>
  );
}
