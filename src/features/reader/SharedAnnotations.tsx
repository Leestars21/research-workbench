import type { Row } from "../../shared/api";

export default function SharedAnnotations({ items, busy, source, message, paused, canShow, canReanchor, onRead, onPlan, onPause, onShow, onReanchor, onClose }: {
  items: Row[];
  busy: boolean;
  source: string;
  message: string;
  paused?: boolean | null;
  canShow(item: Row): boolean;
  canReanchor(item: Row): boolean;
  onRead(): void;
  onPlan(): void;
  onPause(paused: boolean): void;
  onShow(item: Row): void;
  onReanchor(item: Row): void;
  onClose(): void;
}) {
  const pending = items.filter(item => !canShow(item)).length;
  return <section className="reader-shared-annotations" aria-label="批注共享">
    <div className="reader-shared-heading">
      <strong>当前附件的批注 · {items.length} 条</strong>
      <span>{source === "zotero-local-api" ? "已读取 Zotero" : source === "unavailable" ? "Zotero 暂不可用" : "已保存的本地记录"}</span>
      <button disabled={busy} onClick={onRead}>{busy ? "处理中…" : "读取 Zotero 批注"}</button>
      <button disabled={busy} onClick={onPlan}>整理本地共享计划</button>
      {typeof paused === "boolean" && <button disabled={busy} onClick={() => onPause(!paused)}>{paused ? "恢复共享计划" : "暂停共享计划"}</button>}
      <button onClick={onClose}>收起批注</button>
    </div>
    <p className="reader-shared-status" role="status">{message || "批注保存在工作站。Zotero 持续写入尚未启用。"}</p>
    {pending > 0 && <p className="reader-shared-status">{pending} 条批注的位置待核验，已保留原文和评论。可在当前 PDF 单页选中对应原文，再明确确认定位。</p>}
    <div className="reader-shared-list">
      {items.map((item, index) => <article key={item.id || index} data-annotation-id={item.id}
        style={{ borderLeftColor: /^#[0-9a-f]{6}$/i.test(String(item.color)) ? item.color : "var(--border)" }}>
        <div className="reader-shared-item-heading">
          <strong>{item.origin === "zotero" ? "Zotero" : "工作站"}</strong>
          <span>{canShow(item) ? `已核验 · 物理页 ${item.page}` : item.pageLabel ? `Zotero 页标签 ${item.pageLabel} · 位置待核验` : "位置待核验"}</span>
          {canShow(item) && <button disabled={busy} onClick={() => onShow(item)}>查看此页</button>}
          <button disabled={busy || !canReanchor(item)} onMouseDown={event => event.preventDefault()} onClick={() => onReanchor(item)}>按当前选区定位</button>
        </div>
        {Boolean(item.text || item.quote) && <blockquote>{item.text || item.quote}</blockquote>}
        {item.comment && <p>{item.comment}</p>}
        {item.conflicts?.length > 0 && <p className="reader-shared-status">本地与 Zotero 有不同修订，双方内容已保留，共享计划暂停。</p>}
      </article>)}
      {!items.length && <p className="reader-shared-status">尚无已保存批注。可以读取 Zotero，或在 PDF 中选文并添加高亮。</p>}
    </div>
  </section>;
}
