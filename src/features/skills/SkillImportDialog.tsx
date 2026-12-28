import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { Button, Dialog } from "../../shared/ui";
import { ToggleRow } from "../../shared/ui/WorkbenchControls";
import { skillValidationMessages, type SkillManagement } from "./skill-management";
import SkillPackageRequirements from "./SkillPackageRequirements";

export type SkillImportKind = "directory" | "zip" | "github" | "codex";
const labels: Record<SkillImportKind, string> = { directory: "本地目录", zip: "ZIP 文件", github: "GitHub", codex: "Codex" };
// Core canonicalizes Windows sources with an extended-length prefix.
const sourcePath = (value: unknown) => typeof value === "string" ? value.replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "") : undefined;

export default function SkillImportDialog({ management, kind, initialSource, onClose, onSaved }: {
  management: SkillManagement; kind: SkillImportKind; initialSource?: Row; onClose: () => void; onSaved: (saved: Row) => void | Promise<void>;
}) {
  const [path, setPath] = useState(initialSource?.path || "");
  const [repository, setRepository] = useState(initialSource?.repository || "");
  const [subdirectory, setSubdirectory] = useState(initialSource?.subdirectory || initialSource?.skillPath || "");
  const [revision, setRevision] = useState(initialSource?.revision || "");
  const [shared, setShared] = useState(kind === "codex");
  const [candidates, setCandidates] = useState<Row[]>([]);
  const [selectedPaths, setSelectedPaths] = useState<string[]>([]);
  const [queue, setQueue] = useState<string[]>([]), [queueIndex, setQueueIndex] = useState(0);
  const [queueShared, setQueueShared] = useState(false), [receipts, setReceipts] = useState<Row[]>([]);
  const [preview, setPreview] = useState<Row>();
  const [resolution, setResolution] = useState("");
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const [savedReceipt, setSavedReceipt] = useState<Row>();
  const alive = useRef(true), ticket = useRef(0), operating = useRef(false);
  useEffect(() => { alive.current = true; return () => { alive.current = false; ticket.current++; }; }, []);
  const valid = (serial: number) => alive.current && serial === ticket.current && management.workspaceId === getWorkspaceIdentity();
  const batch = queue.length > 0;
  const source = { kind, ...(kind === "github" ? { repository: repository.trim(), subdirectory: subdirectory.trim(), revision: revision.trim() || undefined } : { path: path.trim() }), mode: shared ? "shared" : "managed" };
  const currentSource: Row = batch ? { kind: "codex", path: queue[queueIndex], mode: queueShared ? "shared" : "managed" } : source;
  function clear() { ticket.current++; setPreview(undefined); setConfirmed(false); setResolution(""); setError(""); setSavedReceipt(undefined); }
  function changePath(value: string) { setPath(value); setCandidates([]); setSelectedPaths([]); clear(); }
  function begin() {
    if (operating.current || management.workspaceId !== getWorkspaceIdentity()) return;
    operating.current = true; setBusy(true); setError(""); return ++ticket.current;
  }
  function finish() { operating.current = false; if (alive.current) setBusy(false); }
  async function browse() {
    const serial = begin(); if (serial === undefined) return;
    try {
      const selected = kind === "zip" ? await management.pickFile?.() : await management.pickDirectory();
      if (selected && valid(serial)) changePath(selected);
    } catch (failure) { if (valid(serial)) setError(errorText(failure)); }
    finally { finish(); }
  }
  async function loadPreview(serial: number, requestedSource: Row) {
    setPreview(undefined); setConfirmed(false); setResolution("");
    const result = await management.call("skills.import.preview", { source: requestedSource });
    if (!valid(serial)) return;
    if (!result.preview || result.preview.workspaceId !== management.workspaceId || typeof result.previewFingerprint !== "string" || !result.previewFingerprint)
      throw Error("导入预览身份或指纹不完整，请重新读取。");
    if (requestedSource.kind === "codex" && (result.preview.source?.kind !== "codex" || sourcePath(result.preview.source?.path) !== sourcePath(requestedSource.path) || result.preview.source?.mode !== requestedSource.mode))
      throw Error("Codex 导入预览与所选来源路径或处理方式不一致，请重新读取。");
    setPreview(result); setResolution(requestedSource.mode === "shared" ? "register-shared" : result.duplicates?.length ? "" : "create-copy");
  }
  async function read(scan = false) {
    const serial = begin(); if (serial === undefined) return;
    try {
      setSavedReceipt(undefined);
      if (scan) {
        setPreview(undefined); setConfirmed(false); setCandidates([]); setSelectedPaths([]);
        const result = await management.call("skills.sources.codex.list", { sourceDirs: [path.trim()] });
        if (valid(serial)) setCandidates(entries(result));
      } else await loadPreview(serial, currentSource);
    } catch (failure) { if (valid(serial)) setError(errorText(failure)); }
    finally { finish(); }
  }
  async function previewSelected() {
    const paths = [...new Set(selectedPaths)].filter(selected => candidates.some(candidate => candidate.path === selected && candidate.selectable === true));
    if (!paths.length) return;
    const serial = begin(); if (serial === undefined) return;
    setQueue(paths); setQueueIndex(0); setQueueShared(shared); setReceipts([]); setSavedReceipt(undefined);
    try { await loadPreview(serial, { kind: "codex", path: paths[0], mode: shared ? "shared" : "managed" }); }
    catch (failure) { if (valid(serial)) setError(errorText(failure)); }
    finally { finish(); }
  }
  async function skipCurrent() {
    if (savedReceipt) return;
    const serial = begin(); if (serial === undefined) return;
    try {
      const next = queueIndex + 1;
      if (next < queue.length) { setQueueIndex(next); await loadPreview(serial, { kind: "codex", path: queue[next], mode: queueShared ? "shared" : "managed" }); }
      else if (receipts.length) await onSaved({ ...receipts.at(-1), importReceipts: receipts, selectedSourcePaths: queue });
      else onClose();
    } catch (failure) { if (valid(serial)) setError(errorText(failure)); }
    finally { finish(); }
  }
  async function save() {
    if (!confirmed || !preview || !resolution || preview.validation?.ok === false) return;
    const serial = begin(); if (serial === undefined) return;
    management.onSavingChange?.(true);
    try {
      const [targetId, choice] = resolution.split("|");
      const duplicate = (preview.duplicates || []).find((item: Row) => item.id === targetId);
      const selected = choice && duplicate ? { kind: choice, targetId, expectedRevision: duplicate.revision, expectedTreeHash: duplicate.treeHash } : { kind: resolution };
      const saved = savedReceipt || await management.call("skills.import.confirm", { preview: preview.preview, previewFingerprint: preview.previewFingerprint, resolution: selected, confirmed: true });
      if (!valid(serial)) return;
      if (!saved.skill?.id) throw Error("导入回执缺少真实已安装 Skill 身份，请重新扫描核对。");
      setSavedReceipt(saved);
      await management.onRegistryChanged(saved.skill?.id || saved.id);
      if (!valid(serial)) return;
      if (batch && queueIndex + 1 < queue.length) {
        const next = queueIndex + 1;
        setReceipts([...receipts, saved]); setQueueIndex(next); setSavedReceipt(undefined);
        await loadPreview(serial, { kind: "codex", path: queue[next], mode: queueShared ? "shared" : "managed" });
      } else await onSaved(batch ? { ...saved, importReceipts: [...receipts, saved], selectedSourcePaths: queue } : saved);
    } catch (failure) { if (valid(serial)) setError(errorText(failure)); }
    finally { management.onSavingChange?.(false); finish(); }
  }
  return <Dialog title={`从${labels[kind]}导入 Skill`} onClose={() => { if (!busy) onClose(); }}>
    <div className="skill-import-dialog">
      {kind === "github" ? <><label>仓库<input value={repository} placeholder="owner/repo" onChange={event => { setRepository(event.target.value); clear(); }} disabled={busy || Boolean(savedReceipt)} /></label>
        <label>Skill 子目录<input value={subdirectory} placeholder="skills/deep-research" onChange={event => { setSubdirectory(event.target.value); clear(); }} disabled={busy || Boolean(savedReceipt)} /></label>
        <label>版本<input value={revision} placeholder="Tag 或 Commit，留空使用默认分支" onChange={event => { setRevision(event.target.value); clear(); }} disabled={busy || Boolean(savedReceipt)} /></label></> :
        <label>{kind === "zip" ? "文件" : "目录"}<div className="skill-import-path"><input aria-label={kind === "zip" ? "Skill 导入文件" : "Skill 导入目录"} value={path} disabled={busy || batch || Boolean(savedReceipt)} onChange={event => changePath(event.target.value)} /><Button disabled={busy || batch || Boolean(savedReceipt)} icon="folder" onClick={() => void browse()}>选择</Button></div></label>}
      {(kind === "directory" || kind === "codex") && <ToggleRow label="共享源目录" checked={shared} disabled={busy || batch || Boolean(savedReceipt)} onChange={event => { setShared(event.target.checked); clear(); }} />}
      {kind === "codex" && <><Button disabled={busy || batch || Boolean(savedReceipt) || !path.trim()} onClick={() => void read(true)}>扫描所选目录</Button>
        {candidates.length > 0 && <><p>可选择一个或多个 Skill。扫描只列出候选，导入仍需逐项预览与确认。</p><ul className="skill-source-candidates">{candidates.map((candidate, index) => <li key={candidate.path || candidate.id || index}><label className="skill-confirm"><input type="checkbox" aria-label={`选择 ${candidate.metadata?.name || candidate.name || candidate.path}`} disabled={busy || batch || Boolean(savedReceipt) || candidate.selectable !== true || !candidate.path} checked={selectedPaths.includes(candidate.path)} onChange={event => { const checked = event.target.checked; setSelectedPaths(previous => checked ? [...previous, candidate.path] : previous.filter(value => value !== candidate.path)); clear(); }} /><span className="skill-file-content">{candidate.metadata?.name || candidate.name || candidate.path}{candidate.selectable !== true && " · 不可选择"}<small style={{ display: "block", overflowWrap: "anywhere" }}>{candidate.path}</small></span></label></li>)}</ul>
          <Button variant="primary" disabled={busy || batch || Boolean(savedReceipt) || !selectedPaths.length} onClick={() => void previewSelected()}>预览已选 Skills（{selectedPaths.length}）</Button></>}
        {batch && <section aria-label="Codex Skills 导入进度"><p>第 {queueIndex + 1} / {queue.length} 项 · 已完成 {receipts.length} 项</p><code style={{ overflowWrap: "anywhere" }}>{queue[queueIndex]}</code><div className="toolbar"><Button disabled={busy || Boolean(savedReceipt)} onClick={() => void skipCurrent()}>跳过当前 Skill</Button><Button disabled={busy} onClick={onClose}>结束本次选择</Button></div></section>}</>}
      {(kind !== "codex" || !candidates.length || batch) && <Button variant="primary" disabled={busy || Boolean(savedReceipt) || (kind === "github" ? !repository.trim() : !currentSource.path)} onClick={() => void read()}>{busy ? "正在读取…" : batch ? "重新预览当前 Skill" : "预览导入"}</Button>}
      {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
      {savedReceipt && <p role="status">本项已完成导入。确认按钮只重试刷新登记或保存本次审核记录。</p>}
      {preview && <section className="skill-import-review" aria-label="Skill 导入预览">
        <h4>{preview.metadata?.name || "Skill 文件包"}</h4>{preview.metadata?.description && <p>{preview.metadata.description}</p>}
        {currentSource.mode === "shared" && <p>只登记共享路径，源文件继续由原工具管理。移除登记会保留源文件。</p>}
        {skillValidationMessages(preview.validation, "errors").map((message, index) => <p role="alert" key={index}>{message}</p>)}
        {skillValidationMessages(preview.validation, "warnings").map((message, index) => <p key={index}>{message}</p>)}
        <ul className="skill-inventory">{(preview.inventory || []).map((file: Row) => <li key={file.path}><code>{file.path}</code><span>{file.kind === "directory" ? "目录" : `${file.bytes ?? "—"} 字节`}</span></li>)}</ul>
        <SkillPackageRequirements dependencies={preview.dependencies} permissions={preview.permissions} />
        <label>处理方式<select aria-label="Skill 导入处理方式" value={resolution} disabled={busy || Boolean(savedReceipt)} onChange={event => { setResolution(event.target.value); setConfirmed(false); }}>
          <option value="">选择处理方式</option>{currentSource.mode === "shared" ? <option value="register-shared">登记共享源</option> : <option value="create-copy">另存私有副本</option>}
          {(preview.duplicates || []).flatMap((item: Row) => (item.resolutions || []).filter((choice: string) => choice !== "create-copy").map((choice: string) => <option key={`${item.id}|${choice}`} value={`${item.id}|${choice}`}>{({ "reuse-existing": "复用现有", "replace-user": "替换并保留历史", "create-user-override": "创建私有覆盖" } as Record<string, string>)[choice] || choice} · {item.name}</option>))}
        </select></label>
        <label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={busy || Boolean(savedReceipt) || preview.validation?.ok === false} onChange={event => setConfirmed(event.target.checked)} />我已核对完整文件、依赖权限及处理范围</label>
        <div className="toolbar"><Button disabled={busy || !confirmed || !resolution || preview.validation?.ok === false} variant="primary" onClick={() => void save()}>{savedReceipt ? "只重试完成登记" : "确认导入"}</Button><Button disabled={busy} onClick={onClose}>取消</Button></div>
      </section>}
    </div>
  </Dialog>;
}
