import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { errorText, type Row } from "../../shared/api";
import { Button } from "../../shared/ui";
import { impactFactorText, journalDate } from "./journal-info";
import JournalCandidates from "./JournalCandidates";
import { applyJournalRecords, journalFailureText, sameJournal } from "./journal-refresh";

export default function JournalFacts({ record, call, openLink, onSettings }: {
  record?: Row; call(op: string, args?: Row): Promise<any>;
  openLink(href: string): void; onSettings?(): void;
}) {
  const [current, setCurrent] = useState(record);
  const [busy, setBusy] = useState(false);
  const [candidates, setCandidates] = useState<Row[]>(record?.candidates || []);
  const [message, setMessage, messageOrigin] = useFeedbackState();
  const [messageKind, setMessageKind] = useState<"success" | "error" | "attention">("success");
  const revision = useRef(0);
  const latestCurrent = useRef(current);
  latestCurrent.current = current;
  useEffect(() => {
    const previous = latestCurrent.current;
    const next = previous && record && sameJournal(previous, record) ? applyJournalRecords({ journal: previous }, [record]).journal : record;
    revision.current++; setCurrent(next); setCandidates(next?.candidates || []); setMessage(""); setBusy(false);
    return () => { revision.current++; };
  }, [record]);
  if (!current?.name) return <span className="lit-hint">当前文献没有期刊名称。</span>;
  async function update(selectedUrl?: string) {
    const expected = revision.current;
    setBusy(true); setMessage("");
    try { const result = await call("journal.update", {...current, selectedUrl}); if (expected !== revision.current) return; setCurrent(result.record); if (result.status === "updated") setCandidates([]); else if (result.status === "needs-selection") setCandidates(result.candidates || []); setMessageKind(result.status === "failed" ? "error" : ["disabled","needs-selection"].includes(result.status) ? "attention" : "success"); setMessage(result.message || "已核对期刊信息"); }
    catch (failure) { if (expected === revision.current) { setMessageKind("error"); setMessage(errorText(failure)); } }
    finally { if (expected === revision.current) setBusy(false); }
  }
  return <div className="journal-facts">
    <span>影响因子（JIF） <strong>{impactFactorText(current)}</strong></span>
    {current.impactFactor?.sourceUrl && <span className="journal-source">
      {current.impactFactor.userEntered ? "用户填写 · " : ""}
      <button className="lit-link" onClick={() => openLink(current.impactFactor.sourceUrl)}>{current.impactFactor.sourceLabel || "指标来源"}</button>
      {` · 更新于 ${journalDate(current.updatedAt)}`}
    </span>}
    <span className="journal-checked">上次核对：{journalDate(current.checkedAt)}{current.updateError ? " · 未完成，保留上次可靠指标" : ""}</span>
    <div className="toolbar">
      {current.officialUrl ? <button className="lit-link" onClick={() => openLink(current.officialUrl)}>期刊官方网站</button> : <span className="lit-hint">官网尚未确认</span>}
      {current.ablesciUrl && <button className="lit-link" onClick={() => openLink(current.ablesciUrl)}>{current.ablesciLinkKind === "exact" ? "科研通期刊页" : "科研通期刊搜索"}</button>}
      <Button small variant="ghost" disabled={busy} onClick={() => void update()}>{busy ? "正在核对…" : "更新期刊信息"}</Button>
      {onSettings && <Button small variant="ghost" onClick={onSettings}>编辑期刊信息</Button>}
    </div>
    {message && <ActionFeedback message={message} kind={messageKind} origin={messageOrigin} />}
    <JournalCandidates candidates={candidates} busy={busy} onSelect={url => void update(url)} />
    {current.updateError && !message && <p className="error" role="alert">上次更新未完成：{journalFailureText(current.updateError)}</p>}
  </div>;
}
