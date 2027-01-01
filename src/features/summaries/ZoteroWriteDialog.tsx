import { useEffect, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { Button, Dialog } from "../../shared/ui";
import { SummaryMarkdown } from "./SummaryMarkdown";
import { formatTime, zoteroWriteBlocks, type Tone } from "./summary-format.ts";

const outcomes: Record<string, { title: string; tone: Tone }> = {
  written: { title: "已在 Zotero 中新建子笔记", tone: "ok" },
  duplicate: { title: "没有重复创建", tone: "muted" },
  denied: { title: "授权被拒绝，没有写入", tone: "warn" },
  "rate-limited": { title: "Zotero 提示请求过于频繁，没有写入", tone: "warn" },
  unsupported: { title: "当前 Zotero 不支持写入，没有尝试", tone: "warn" },
  failed: { title: "写入没有完成", tone: "danger" },
};

/**
 * Preview and explicit confirmation for saving one version of a summary as a new child
 * note in Zotero. Nothing is sent to Zotero's write interface before the user has ticked
 * the confirmation for the content shown here and pressed the button; the confirmation is
 * cleared after every attempt.
 */
export function ZoteroWriteDialog({
  host,
  summaryId,
  canWrite = () => true,
  onClose,
  onChanged,
}: {
  host: WorkbenchHost;
  summaryId: string;
  canWrite?: () => boolean;
  onClose: () => void;
  /** Called after a note was created, so the caller can reload the summary. */
  onChanged: () => void;
}) {
  const [preview, setPreview] = useState<Row | null>(null);
  const [error, setError] = useState("");
  const [confirmed, setConfirmed] = useState(false);
  const [writing, setWriting] = useState(false);
  const [outcome, setOutcome] = useState<Row | null>(null);
  const guard = useRef(latestOnly());

  /** Reads the target and its child notes again. `keep` leaves the shown preview in place meanwhile. */
  async function load(keep = false) {
    if (!canWrite()) return;
    const ticket = guard.current.next();
    if (!keep) setPreview(null);
    setError("");
    setConfirmed(false);
    try {
      const result = await call("summaries.zotero.preview", { id: summaryId });
      if (guard.current.isCurrent(ticket)) setPreview(result);
    } catch (problem) {
      if (guard.current.isCurrent(ticket)) setError(errorText(problem));
    }
  }
  useEffect(() => {
    const requests = guard.current;
    setOutcome(null);
    void load();
    return () => requests.cancel();
  }, [summaryId]);

  async function write() {
    if (!preview?.canWrite || !confirmed || writing || !canWrite()) return;
    setWriting(true);
    setOutcome(null);
    let result: Row;
    try {
      result = await call("summaries.zotero.write", {
        id: summaryId,
        confirmed: true,
        fingerprint: preview.fingerprint,
      });
    } catch (problem) {
      result = { status: "failed", message: errorText(problem), summaryKept: true };
    }
    setWriting(false);
    setConfirmed(false);
    setOutcome(result);
    if (result.status === "written") {
      host.notice("已在 Zotero 中新建子笔记");
      onChanged();
    }
    // The preview is read again: after a write it reports the note as already present.
    void load(true);
  }

  const target: Row = preview?.target || {};
  const existing: Row = preview?.existing || {};
  const shown = outcome ? outcomes[outcome.status] || outcomes.failed : undefined;
  return (
    <Dialog
      title="保存到 Zotero"
      onClose={() => {
        // The outcome of a pending write must be shown; the dialog stays until it arrives.
        if (!writing) onClose();
      }}
    >
      <div className="summary-zotero">
        {error && (
          <p className="summary-callout" data-tone="danger" role="alert">
            {error}
          </p>
        )}
        {!preview && !error && (
          <p className="muted" role="status">
            正在读取 Zotero 中的目标条目和现有子笔记…
          </p>
        )}
        {preview && (
          <>
            <section>
              <h4>目标主条目</h4>
              <p className="summary-zotero-target" title={target.title || ""}>
                {target.title || "（无标题）"}
              </p>
              <p className="muted">
                {(target.authors || []).slice(0, 3).join("、")}
                {target.year ? `（${target.year}）` : ""}
                {target.parentKey ? ` · Zotero 条目 ${target.parentKey}` : ""}
                {target.confirmedInZotero ? " · 已在 Zotero 中确认" : " · 尚未在 Zotero 中确认"}
              </p>
            </section>
            <section>
              <h4>将要新建的子笔记</h4>
              <p className="muted">
                {preview.notice} 新笔记带有标签“{preview.note?.tag}”。
              </p>
              <div className="summary-zotero-note" tabIndex={0} aria-label="将写入的内容">
                <SummaryMarkdown
                  text={preview.note?.markdown || ""}
                  onLink={(href) => host.openLink(href)}
                />
              </div>
            </section>
            <section>
              <h4>Zotero 中的现状</h4>
              {existing.checked ? (
                <p className="muted">
                  这个条目现有 {existing.childNotes} 条子笔记
                  {existing.truncated ? "（列表未读完）" : ""}，它们都不会被改动。
                </p>
              ) : (
                <p className="muted">尚未核对现有子笔记。</p>
              )}
              {preview.duplicate && (
                <p className="summary-callout" data-tone="muted">
                  相同内容已经写入过（笔记 {existing.duplicateNoteKey}），不会重复创建。
                </p>
              )}
              {(existing.previousWrites || []).map((written: Row) => (
                <p className="muted" key={written.noteKey}>
                  {formatTime(written.writtenAt)} 写入过笔记 {written.noteKey}
                  {written.sameContent ? "（内容相同）" : "（内容与现在不同）"}
                  {written.stillInZotero ? "" : "，该笔记已不在 Zotero 中"}
                </p>
              ))}
            </section>
            <section>
              <h4>授权</h4>
              <p className="muted">
                Zotero {preview.capability?.version || "版本未知"}。确认后，Zotero
                会弹出授权窗口，由你选择“允许”“始终允许”或“拒绝”
                {preview.authorizationStored ? "；本机已保存过“始终允许”的授权，这次不会再弹窗" : ""}。
              </p>
              {(preview.risks || []).map((risk: Row) => (
                <p className="summary-callout" data-tone="warn" key={risk.code}>
                  {risk.message}
                </p>
              ))}
            </section>
            {!outcome &&
              zoteroWriteBlocks(preview).map((reason) => (
                <p className="summary-callout" data-tone="warn" role="status" key={reason}>
                  {reason}
                </p>
              ))}
            {shown && outcome && (
              <div className="summary-callout" data-tone={shown.tone} role="status">
                <strong>{shown.title}</strong>
                <p>{outcome.message}</p>
                {outcome.noteKey && <p>Zotero 笔记：{outcome.noteKey}</p>}
                {outcome.status !== "written" && outcome.status !== "duplicate" && (
                  <p>工作站中的这份总结完整保留。</p>
                )}
              </div>
            )}
            {writing && (
              <p className="summary-callout" data-tone="warn" role="status">
                正在等待 Zotero。如果出现授权弹窗，请切换到 Zotero 窗口并用鼠标选择；最长等待 3 分钟。
              </p>
            )}
            <label className="summary-check">
              <input
                type="checkbox"
                checked={confirmed}
                disabled={!preview.canWrite || writing}
                onChange={(event) => setConfirmed(event.target.checked)}
              />
              我已核对目标条目和以上内容，确认在 Zotero 中新建这条子笔记
            </label>
            <div className="toolbar">
              <Button
                variant="primary"
                disabled={!preview.canWrite || !confirmed || writing}
                onClick={write}
              >
                {writing ? "等待 Zotero…" : "授权并写入"}
              </Button>
              <Button disabled={writing} onClick={() => void load()}>
                重新预览
              </Button>
              {!preview.enabled && (
                <Button
                  disabled={writing}
                  onClick={() => {
                    onClose();
                    host.openSettings("summaryTemplates");
                  }}
                >
                  打开设置
                </Button>
              )}
              <Button variant="ghost" disabled={writing} onClick={onClose}>
                关闭
              </Button>
            </div>
          </>
        )}
      </div>
    </Dialog>
  );
}
