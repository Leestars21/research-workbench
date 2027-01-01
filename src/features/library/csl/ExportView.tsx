import { createElement, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { callInWorkspace, getWorkspaceIdentity } from "../../../shared/api";
import { Button, Select } from "../../../shared/ui";
import type { Library, Page } from "../local-library-service";
import { catalog } from "./styles.mjs";
import { fileFor, type FileFormat } from "./preview.mjs";
import { exportFormats, failure, loadExport, rawNames, type ExportFormat, type Result } from "./export-preview";
import "./export.css";

export { exportFormats, type ExportFormat } from "./export-preview";
type Props = { workspaceId: string; library: Library; ids: string[]; rows: Page["items"]; format: ExportFormat };
type State = { status: "pending" | "cancelled" } | { status: "failed"; error: string } |
  { status: "ready"; result: Result; signal: AbortSignal };

export default function ExportView({ workspaceId, library, ids, rows, format }: Props) {
  const [style, setStyle] = useState("apa");
  const [locale, setLocale] = useState("");
  const [fileFormat, setFileFormat] = useState<FileFormat>("txt");
  const [state, setState] = useState<State>({ status: "pending" });
  const pending = useRef<AbortController | null>(null);
  const formatted = format === "bibliography" || format === "citation";
  const revision = JSON.stringify(ids.map(id => rows.find(row => row.id === id)?.revision));

  useLayoutEffect(() => {
    const task = new AbortController();
    const { signal } = task;
    const active = () => !signal.aborted && workspaceId === getWorkspaceIdentity();
    const invalidate = () => {
      task.abort();
      setState({ status: "cancelled" });
    };
    pending.current = task;
    window.addEventListener("rwb-feedback-workspace-changed", invalidate);
    setState({ status: "pending" });
    loadExport({ workspaceId, library, ids, format, style, locale }, signal).then(result => {
      if (active()) setState({ status: "ready", result, signal });
    }, reason => {
      if (active()) setState({ status: "failed", error: failure(reason, formatted) });
    });
    return () => {
      window.removeEventListener("rwb-feedback-workspace-changed", invalidate);
      task.abort();
      pending.current = null;
    };
  }, [workspaceId, library, ids, revision, format, formatted, style, locale]);

  return <>
    <details><summary>已选 {ids.length} 篇 · {exportFormats[format]}</summary>
      {ids.map(id => <p key={id}>{rows.find(row => row.id === id)?.title} · {id}</p>)}</details>
    {formatted && <div className="ll-csl-options">
      <Select label="引文样式" value={style} onChange={e => setStyle(e.target.value)}>
        {catalog.map(item => <option key={item.key} value={item.key} disabled={!item.available}>{item.label}</option>)}
      </Select>
      <Select label="术语语言" value={locale} onChange={e => setLocale(e.target.value)}>
        <option value="">样式默认</option><option value="zh-CN">简体中文</option>
        <option value="en-US">英语（美国）</option><option value="en-GB">英语（英国）</option>
      </Select>
      <Select label="文件格式" value={fileFormat} onChange={e => setFileFormat(e.target.value as FileFormat)}>
        <option value="txt">纯文本</option><option value="html">HTML</option><option value="rtf">RTF</option>
      </Select>
    </div>}
    {state.status === "pending" && <div className="ll-line"><span role="status">正在生成预览…</span>
      <Button small onClick={() => { pending.current?.abort(); setState({ status: "cancelled" }); }}>取消预览</Button></div>}
    {state.status === "failed" && <p role="alert">{state.error}</p>}
    {state.status === "cancelled" && <p role="status">已取消预览。可点击刷新预览重试。</p>}
    {state.status === "ready" ? <Content key={fileFormat} workspaceId={workspaceId} result={state.result}
      fileFormat={fileFormat} signal={state.signal} /> : <div className="ll-line">
      <Button small disabled>复制纯文本</Button><Button small disabled>另存新文件</Button></div>}
    {formatted && <small>citeproc-lua 0.3.0 · CSL 样式与语言包采用 CC BY-SA 3.0 许可</small>}
  </>;
}

// The writer validates nesting. Decode entities only in React text nodes.
function inline(html: string) {
  const stack: ReactNode[][] = [[]];
  for (const token of html.split(/(<\/?(?:i|em|b|sub|sup)>)/)) {
    const tag = /^<(\/?)(i|em|b|sub|sup)>$/.exec(token);
    const children = stack[stack.length - 1];
    if (!tag) children.push(token.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&"));
    else if (!tag[1]) stack.push([]);
    else {
      stack.pop();
      const parent = stack[stack.length - 1];
      parent.push(createElement(tag[2], { key: parent.length }, children));
    }
  }
  return stack[0];
}

function Content({ workspaceId, result, fileFormat, signal }: {
  workspaceId: string; result: Result; fileFormat: FileFormat; signal: AbortSignal;
}) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  const raw = "raw" in result ? result.raw : undefined;
  const formatted = "formatted" in result ? result.formatted : undefined;
  const entries = "formatted" in result ? result.formatted[result.kind] : [];
  const losses = raw?.losses ?? formatted?.losses ?? [];
  const notices = formatted?.notices ?? [];
  const current = () => mounted.current && !signal.aborted && getWorkspaceIdentity() === workspaceId;

  async function act(save: boolean) {
    if (!current() || busy) return;
    setBusy(true);
    setMessage("");
    try {
      if (!save) {
        await navigator.clipboard.writeText(raw?.content ?? entries.map(row => row.text).join("\n"));
        if (current()) setMessage("已复制纯文本。");
        return;
      }
      const file = "raw" in result ? { name: rawNames[result.raw.format], content: result.raw.content, sha256: result.raw.contentSha256 }
        : await fileFor(result.formatted, result.kind, fileFormat);
      if (!current()) return;
      const created = await callInWorkspace(workspaceId, "localLibrary.csl.saveNew", file);
      if (current()) setMessage(created === true ? "已新建 " + file.name : created === false ? "已取消保存。" : "未确认新建成功。");
    } catch (reason) {
      if (!current()) return;
      const code = reason instanceof Error ? reason.message : reason;
      setMessage(!save ? "复制失败，请手动选择预览文本。" : code === "EEXIST" ? "同名文件已存在，未覆盖。" : "未确认写入完成，请检查目标目录。");
    } finally {
      if (current()) setBusy(false);
    }
  }
  return <>
    {!!(losses.length + notices.length) && <details className="ll-losses">
      <summary>字段转换与损失（{losses.length + notices.length}）</summary>
      {losses.map((loss, i) => <p key={i}>{loss.itemId} · {loss.field} · {loss.code}</p>)}
      {notices.map((note, i) => <p key={"notice-" + i}>{note}</p>)}
    </details>}
    {raw && <><pre tabIndex={0} aria-label="原始导出内容">{raw.content}</pre><small>SHA-256 · {raw.contentSha256}</small></>}
    {formatted && <>
      <small>{formatted.style.label} · {formatted.style.updated.slice(0, 10)} · {formatted.locale} · {fileFormat === "txt" ? "纯文本不保留上下标和斜体" : fileFormat.toUpperCase()}</small>
      <div className="ll-csl-preview" role="region" tabIndex={0} aria-label="引文预览">
        {entries.map(row => <p key={row.id}>{fileFormat === "txt" ? row.text : inline(row.html)}</p>)}
      </div>
    </>}
    <div className="ll-line">
      <Button small disabled={busy} onClick={() => act(false)}>复制纯文本</Button>
      <Button small disabled={busy} title="选择目录，仅新建，不覆盖同名文件" onClick={() => act(true)}>另存新文件</Button>
    </div>
    {message && <p role="status">{message}</p>}
  </>;
}
