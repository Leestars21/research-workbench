import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { call, entries, errorText, type Row } from "../../shared/api";
import { Dialog } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import { HelpLink } from "../help/HelpLink";
import { PathField } from "./parts";

export default function OutputDirectoriesPanel({ onError, onNotice }: {
  onError(message: string): void;
  onNotice(message: string): void;
}) {
  const [items, setItems] = useState<Row[]>([]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [checks, setChecks] = useState<Record<string, Row>>({});
  const [busy, setBusy] = useState("");
  const [error, setError, errorOrigin] = useFeedbackState();
  const [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [create, setCreate] = useState<Row>();
  const alive = useRef(false);
  function loaded(result: Row) {
    if (!alive.current) return;
    const next = entries(result);
    setItems(next);
    setDrafts(Object.fromEntries(next.map(row => [row.key, row.configuredPath || ""])));
    setChecks({});
  }
  useEffect(() => {
    alive.current = true;
    void call("directories.outputs.get").then(loaded).catch(problem => { if (alive.current) setError(errorText(problem)); });
    return () => { alive.current = false; };
  }, []);
  async function operate(key: string, action: () => Promise<void>) {
    if (busy) return;
    setBusy(key);
    setError("");
    setNotice("");
    try { await action(); }
    catch (problem) { const message = errorText(problem); if (alive.current) setError(message); else onError(message); }
    finally { if (alive.current) setBusy(""); }
  }
  async function save(row: Row, path: string) {
    const result = await call("directories.outputs.set", { kind: row.key, path });
    loaded(result);
    const message = `${row.label}位置已保存，旧文件保留在原位置。`;
    if (alive.current) setNotice(message); else onNotice(message);
  }
  return <section className="output-directories">
    {notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    <HelpLink topic="legacy">旧调研来源与新报告位置帮助</HelpLink>
    <div className="directories-title"><h3>新文件输出位置</h3><span className="muted">可直接修改</span><HelpTip label="文件输出位置说明">修改后只影响新文件。AI 总结和调研报告留空时使用默认文件导出位置；保存对话框仍可选择其他位置。历史报告保留原路径。</HelpTip></div>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {items.map(row => <div className="output-directory" key={row.key}>
      <PathField label={row.label} optional disabled={Boolean(busy)} value={drafts[row.key] || ""} placeholder={`默认：${row.defaultPath}`} onChange={path => { setDrafts(current => ({ ...current, [row.key]: path })); setChecks(current => { const next = { ...current }; delete next[row.key]; return next; }); }} />
      <p className="source-line">当前生效：{row.path}</p>
      <div className="toolbar"><HelpTip label={`${row.label}用途`}>{row.purpose}</HelpTip>
        <button disabled={Boolean(busy)} onClick={() => void operate(row.key, async () => {
          const path = (drafts[row.key] || row.defaultPath).trim();
          const checked = await call("directories.check", { path, writable: true });
          if (alive.current) setChecks(current => ({ ...current, [row.key]: checked }));
        })}>检查路径</button>
        <button disabled={Boolean(busy)} onClick={() => void operate(row.key, async () => {
          const path = (drafts[row.key] || "").trim();
          if (path) {
            const checked = await call("directories.check", { path, writable: true });
            if (!checked.exists) { if (alive.current) setCreate({ ...row, selectedPath: path }); return; }
          }
          await save(row, path);
        })}>保存位置</button>
        <button disabled={Boolean(busy) || !row.configuredPath && !drafts[row.key]} onClick={() => void operate(row.key, () => save(row, ""))}>恢复默认</button>
      </div>
      {checks[row.key] && <p role="status">{checks[row.key].exists ? checks[row.key].writable ? "可读取和写入" : "无法写入" : "目录不存在"}{checks[row.key].error ? ` · ${checks[row.key].error}` : ""}</p>}
    </div>)}
    {create && <Dialog title="创建输出目录？" onClose={() => { if (!busy) setCreate(undefined); }}>
      <p>目标目录尚不存在：{create.selectedPath}</p>
      <div className="toolbar"><button disabled={Boolean(busy)} onClick={() => setCreate(undefined)}>取消</button><button disabled={Boolean(busy)} onClick={() => void operate(create.key, async () => {
        await call("directories.create", { path: create.selectedPath, confirmed: true });
        await save(create, create.selectedPath);
        if (alive.current) setCreate(undefined);
      })}>创建并保存</button></div>
    </Dialog>}
  </section>;
}
