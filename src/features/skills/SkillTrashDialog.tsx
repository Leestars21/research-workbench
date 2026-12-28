import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { Button, Dialog } from "../../shared/ui";
import type { SkillManagement } from "./skill-management";

export default function SkillTrashDialog({ management, skill, onClose }: { management: SkillManagement; skill?: Row; onClose: () => void }) {
  const [items, setItems] = useState<Row[]>([]), [preview, setPreview] = useState<Row>(), [restore, setRestore] = useState<Row>();
  const [confirmed, setConfirmed] = useState(false), [busy, setBusy] = useState(false), [error, setError, errorOrigin] = useFeedbackState(), [notice, setNotice, noticeOrigin] = useFeedbackState();
  const alive = useRef(false), epoch = useRef(0), pending = useRef(false);
  const current = (ticket: number) => alive.current && ticket === epoch.current && getWorkspaceIdentity() === management.workspaceId;
  async function operate(action: (ticket: number) => Promise<void>) {
    if (pending.current) return;
    const ticket = ++epoch.current; pending.current = true; setBusy(true); setError("");
    try { await action(ticket); } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { if (current(ticket)) { pending.current = false; setBusy(false); } }
  }
  async function refresh(ticket: number) { const listed = await management.call("skills.private.trash.list"); if (current(ticket)) setItems(entries(listed)); }
  useEffect(() => {
    alive.current = true;
    void operate(async ticket => {
      await refresh(ticket);
      if (!skill || !current(ticket)) return;
      const read = await management.call("skills.read", { id: skill.id });
      if (!current(ticket)) return;
      if (!read.skill || read.skill.id !== skill.id) throw Error("Skill 身份已变化，请重新读取。");
      const result = await management.call("skills.private.delete.preview", { id: skill.id, expectedRevision: read.skill.revision, expectedTreeHash: read.skill.treeHash });
      if (!current(ticket)) return;
      if (!result.preview || !result.previewFingerprint) throw Error("回收预览缺少审核指纹。");
      setPreview(result);
    });
    return () => { alive.current = false; epoch.current++; };
  }, [management.workspaceId, skill?.id]);
  async function confirmDelete(ticket: number) {
    if (!preview || !confirmed) return;
    management.onSavingChange?.(true);
    try {
      const result = await management.call("skills.private.delete.confirm", { preview: preview.preview, previewFingerprint: preview.previewFingerprint, confirmed: true });
      if (!current(ticket)) return;
      if (result.privateFilesRemoved !== true || result.recoverable !== true || !result.trashId) throw Error("回收回执尚未确认删除及恢复能力，请重新读取回收站核对。");
      setPreview(undefined); setConfirmed(false); setNotice("私有 Skill 与全部版本已移入可恢复回收站。");
      await management.onRegistryChanged(); await refresh(ticket);
    } finally { management.onSavingChange?.(false); }
  }
  async function confirmRestore(ticket: number) {
    if (!restore || !confirmed) return;
    management.onSavingChange?.(true);
    try {
      const result = await management.call("skills.private.restore", { trashId: restore.trashId, confirmed: true });
      if (!current(ticket)) return;
      const restored = result.skill;
      if (!restored?.id || restored.id !== restore.skillId) throw Error("恢复回执身份不完整，请重新读取已安装列表核对。");
      await management.onRegistryChanged(restored.id); await refresh(ticket);
      if (current(ticket)) { setRestore(undefined); setConfirmed(false); setNotice("Skill 已恢复，全部版本保留。"); }
    } finally { management.onSavingChange?.(false); }
  }
  return <Dialog title={preview ? "回收私有 Skill" : "Skill 回收站"} onClose={() => { if (!busy) onClose(); }}>
    {busy && <p role="status">正在核对 Skill 文件与回收记录…</p>}{error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    {preview ? <section><p>{skill?.name}</p><p>将回收 Workbench 管理的私有文件与全部版本。外部源文件保留。</p><ul>{(preview.files || []).map((file: Row, index: number) => <li key={file.path || index}>{file.path || file.relativeRoot || "私有版本目录"} · {file.manifest?.files?.length ?? "已核验"} 个文件</li>)}</ul>
      <label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={busy} onChange={event => setConfirmed(event.target.checked)} />我已核对文件范围，确认移入可恢复回收站</label>
      <div className="toolbar"><Button disabled={busy || !confirmed} onClick={() => void operate(confirmDelete)}>确认回收</Button><Button disabled={busy} onClick={() => { setPreview(undefined); setConfirmed(false); }}>取消</Button></div></section> : restore ? <section><p>恢复 {restore.name || restore.packageName} 的全部 {restore.versions?.length ?? restore.versions ?? "已保存"} 个版本。</p><label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={busy} onChange={event => setConfirmed(event.target.checked)} />确认恢复此 Skill</label><div className="toolbar"><Button disabled={busy || !confirmed} onClick={() => void operate(confirmRestore)}>确认恢复</Button><Button disabled={busy} onClick={() => { setRestore(undefined); setConfirmed(false); }}>取消</Button></div></section> : <ul className="skill-trash-records">{items.map(item => <li key={item.trashId}><span>{item.name || item.packageName}<span className="muted">{item.deletedAt ? new Date(item.deletedAt).toLocaleString("zh-CN") : ""}{item.error ? ` · ${item.error}` : ""}</span></span><Button disabled={busy || item.recoverable !== true} onClick={() => { setRestore(item); setConfirmed(false); }}>恢复</Button></li>)}{!items.length && !busy && <li>Skill 回收站为空。</li>}</ul>}
  </Dialog>;
}
