import { useState } from "react";
import type { AnnotationRecord } from "./reader-state";

/**
 * Annotations saved before attachments were tracked say which paper they belong to, not
 * which PDF. Nothing is attributed by guessing: the user looks at where they would lie on
 * the open attachment and confirms the ones that belong to it.
 */
export default function AnnotationOwnership({
  items,
  attachmentName,
  busy,
  onShow,
  onAssign,
  onClose,
}: {
  items: AnnotationRecord[];
  attachmentName: string;
  busy: boolean;
  /** Brings the page of an annotation into view; its outline is drawn on the page. */
  onShow: (item: AnnotationRecord) => void;
  onAssign: (ids: string[]) => void;
  onClose: () => void;
}) {
  const [excluded, setExcluded] = useState<Set<string>>(() => new Set());
  const ids = items.map((item) => String(item.id || "")).filter(Boolean);
  const chosen = ids.filter((id) => !excluded.has(id));
  const target = attachmentName ? `“${attachmentName}”` : "当前附件";
  return (
    <div
      className="reader-ownership"
      role="region"
      aria-label="确认旧批注的所属附件"
    >
      <div className="reader-ownership-heading">
        <strong>这些批注保存时没有记录所属附件</strong>
        <button onClick={onClose}>暂不处理</button>
      </div>
      <p>
        它们可能属于这篇文献的任何一个
        PDF，所以还没有显示。点击一条批注可在当前附件上查看它的位置（蓝色虚线框）；确认位置与文字对应后，把勾选的批注归入
        {target}。归入后它们只在这个附件上显示。
      </p>
      <ul>
        {items.map((item, index) => {
          const id = String(item.id || "");
          const text = String(item.text || item.quote || "").trim();
          return (
            <li key={id || index}>
              <input
                type="checkbox"
                aria-label={`归入当前附件：第 ${item.page} 页的批注`}
                checked={Boolean(id) && !excluded.has(id)}
                disabled={!id || busy}
                onChange={(event) =>
                  setExcluded((old) => {
                    const next = new Set(old);
                    if (event.target.checked) next.delete(id);
                    else next.add(id);
                    return next;
                  })
                }
              />
              <button
                className="reader-ownership-item"
                title="在当前附件上查看这条批注的位置"
                onClick={() => onShow(item)}
              >
                <span className="reader-ownership-page">第 {item.page} 页</span>
                <span className="reader-ownership-text" title={text}>
                  {text || "（没有保存文字）"}
                </span>
                {item.comment && (
                  <small title={String(item.comment)}>
                    批注：{String(item.comment)}
                  </small>
                )}
              </button>
            </li>
          );
        })}
      </ul>
      <div className="reader-notice-actions">
        <button
          className="btn-primary"
          disabled={busy || !chosen.length}
          onClick={() => onAssign(chosen)}
        >
          {busy ? "正在保存…" : `确认归入${target}（${chosen.length} 条）`}
        </button>
        <button
          disabled={busy || !ids.length}
          onClick={() =>
            setExcluded(chosen.length ? new Set(ids) : new Set<string>())
          }
        >
          {chosen.length ? "全部取消勾选" : "全部勾选"}
        </button>
      </div>
    </div>
  );
}
