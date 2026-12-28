import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { entries, errorText, type Row } from "../../shared/api";
import { agentObjectRunMatches } from "../agents/agent-object-model";
import { Markdown } from "../notes/Markdown";
import { Button, Dialog } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import SkillPackageRequirements from "./SkillPackageRequirements";
import SkillAdapterRelation from "./SkillAdapterRelation";
import SkillAdapterEditor from "./SkillAdapterEditor";
import { SkillFileDraftStore } from "./skill-file-drafts";
import {
  createSkillAgentTask, openSkillDirectory, readSkillPackage, skillFileDiff, skillFileStatus, skillPackageChanges,
  skillSourceLabel, skillValidationMessages,
  type SkillManagement, type SkillTaskMode,
} from "./skill-management";

function Validation({ value }: { value?: Row }) {
  const errors = skillValidationMessages(value, "errors"), warnings = skillValidationMessages(value, "warnings");
  return <>{errors.length > 0 && <div role="alert"><strong>文件包校验未通过</strong><ul>{errors.map((message, index) => <li key={index}>{message}</li>)}</ul></div>}
    {warnings.length > 0 && <ul className="muted">{warnings.map((message, index) => <li key={index}>{message}</li>)}</ul>}
    {value?.ok === false && !errors.length && <p role="alert">文件包未通过校验，请重新检查 SKILL.md 与完整文件清单。</p>}</>;
}

function Inventory({ files }: { files: Row[] }) {
  return <ul className="skill-inventory">{files.map(file => <li key={file.path}><code>{file.path}</code><span>{skillFileStatus(file)}{file.kind !== "directory" ? ` · ${file.bytes ?? "未知"} 字节` : ""}</span></li>)}</ul>;
}

function FileContent({ file, missing }: { file?: Row | null; missing: string }) {
  if (!file) return <p className="muted">{missing}</p>;
  if (typeof file.text === "string" && file.textStatus === "complete") return <pre className="skill-file-text">{file.text}</pre>;
  return <p>{file.textStatus === "unread" ? "正文尚未读取" : skillFileStatus(file)} · {file.bytes ?? "未知"} 字节{file.sha256 && <><br /><code>{file.sha256}</code></>}{file.error && <><br />{file.error}</>}</p>;
}

function FileDiff({ before, after }: { before: string; after: string }) {
  const groups: Array<{ kind: string; lines: string[] }> = [];
  for (const line of skillFileDiff(before, after)) {
    const prefix = line.kind === "added" ? "+ " : line.kind === "removed" ? "− " : "  ";
    const group = groups[groups.length - 1];
    if (group?.kind === line.kind) group.lines.push(prefix + line.text);
    else groups.push({ kind: line.kind, lines: [prefix + line.text] });
  }
  return <pre className="skill-file-text skill-line-diff">{groups.map((group, index) => <span key={index} data-kind={group.kind}>{group.lines.join("\n")}{"\n"}</span>)}</pre>;
}

function FileChanges({ changes }: { changes: Row[] }) {
  return <div className="skill-file-changes">{changes.length === 0 && <p>文件内容与目录结构一致。</p>}{changes.map(change => <article key={change.path} aria-label={`文件差异 ${change.path}`}>
    <h5><code>{change.path}</code> · {change.operation === "delete" ? "删除" : change.before ? "修改" : "新增"}</h5>
    <div className="skill-file-comparison"><details open><summary>修改前{change.before?.textStatus === "complete" ? "完整正文" : "文件记录"}</summary><FileContent file={change.before} missing="原版本没有此文件或目录。" /></details>
      <details open><summary>修改后{change.after?.textStatus === "complete" ? "完整正文" : "文件记录"}</summary><FileContent file={change.after} missing="此文件或目录将移除。" /></details></div>
    {(change.before?.textStatus === "complete" || change.after?.textStatus === "complete") && <details open><summary>逐行差异</summary><FileDiff before={change.before?.text || ""} after={change.after?.text || ""} /></details>}
  </article>)}</div>;
}

type PendingReview = { run: Row; preview: Row };
const licenseLabel = (license: unknown) => typeof license === "string" ? license : license && typeof license === "object" ? String((license as Row).spdx_id || (license as Row).name || "已声明，见包内许可文件") : "未记录";
type RestoreReview = { fromRevision: number; targetRevision: number; targetTreeHash: string; changes: Row[] };

export default function SkillManagerPanel({ management, skill, onLink, onSavingChange, view = "files", onNavigate, actionRequest }: {
  management: SkillManagement; skill?: Row; onLink: (href: string) => void; onSavingChange: (saving: boolean) => void;
  view?: string; onNavigate?: (view: string) => void;
  actionRequest?: { skillId: string; kind: "edit" | "update" | "remove"; serial: number };
}) {
  const [editing, setEditing] = useState(false), [fileDraft, setFileDraft] = useState("");
  const [editReview, setEditReview] = useState<Row>(), [updateReview, setUpdateReview] = useState<Row>(), [removeReview, setRemoveReview] = useState<Row>();
  const [updatePath, setUpdatePath] = useState(""), [updateFiles, setUpdateFiles] = useState<Record<string, Row>>({});
  const handledAction = useRef(0);
  const [detail, setDetail] = useState<Row>();
  const [path, setPath] = useState("SKILL.md");
  const [file, setFile] = useState<Row>();
  const [fileBusy, setFileBusy] = useState(false);
  const [adapterSaving, setAdapterSaving] = useState(false);
  const [result, setResult] = useState<Row>();
  const [review, setReview] = useState<PendingReview>();
  const [history, setHistory] = useState<Row[]>([]);
  const [pendingIds, setPendingIds] = useState<string[]>([]);
  const [versions, setVersions] = useState<Row[]>([]);
  const [fromRevision, setFromRevision] = useState("");
  const [restore, setRestore] = useState<RestoreReview>();
  const [discardDraft, setDiscardDraft] = useState(false);
  const localDrafts = useRef(new Map<string, { text: string; sourceText: string }>()).current;
  const drafts = management.fileDrafts || localDrafts;
  const draftStorageError = drafts instanceof SkillFileDraftStore ? drafts.storageError : "";
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState("");
  const [error, setError, errorOrigin] = useFeedbackState();
  const [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [reload, setReload] = useState(0);
  const alive = useRef(true), sequence = useRef(0), readSequence = useRef(0), metadataSequence = useRef(0), historySequence = useRef(0), detailIdentity = useRef("");
  const identity = JSON.stringify([management.workspaceId, management.projectId || "", skill?.id || "new", skill?.revision ?? "legacy", skill?.treeHash || ""]);
  const latestIdentity = useRef(identity); latestIdentity.current = identity;
  const current = (ticket: number) => alive.current && sequence.current === ticket && latestIdentity.current === identity;
  const draftKey = JSON.stringify([identity, path]);
  const dirty = Boolean(editing && file?.textStatus === "complete" && fileDraft !== file.text);
  const writing = adapterSaving || ["apply", "restore-save", "edit-save", "update-save", "remove-save"].includes(busy);
  const locked = adapterSaving || Boolean(busy);

  async function refreshHistory(ticket?: number) {
    const historyTicket = ++historySequence.current;
    const valid = () => alive.current && latestIdentity.current === identity && historyTicket === historySequence.current && (ticket === undefined || current(ticket));
    const listed = await management.call("model.runs.list", { workspaceId: management.workspaceId, module: "skills", limit: 30 });
    if (!valid()) return;
    const items = entries(listed).filter(item => item && typeof item.id === "string" && (agentObjectRunMatches(item, { workspaceId: management.workspaceId, module: "skills", objectId: skill?.id, kind: "skill" }) || agentObjectRunMatches(item, { workspaceId: management.workspaceId, module: "skills", kind: "skill" })));
    setHistory(items);
    if (management.models.pendingSaves) {
      const pending = await management.models.pendingSaves();
      if (valid()) setPendingIds(pending.filter(item => item.packet?.workspaceId === management.workspaceId && items.some(run => run.id === item.packet?.id)).map(item => item.packet.id));
    }
  }

  useEffect(() => {
    alive.current = true;
    sequence.current++;
    const ticket = ++metadataSequence.current;
    const valid = () => alive.current && latestIdentity.current === identity && metadataSequence.current === ticket;
    detailIdentity.current = "";
    setDetail(undefined); setFile(undefined); setPath("SKILL.md"); setResult(undefined); setReview(undefined); setRestore(undefined);
    setConfirmed(false); setBusy(""); setError(""); setVersions([]); setFromRevision("");
    setEditing(false); setEditReview(undefined); setUpdateReview(undefined); setRemoveReview(undefined);
    setHistory([]); setPendingIds([]);
    const reads = [
      refreshHistory(),
      ...(skill ? [management.call("skills.read", { workspaceId: management.workspaceId, id: skill.id }).then(value => { if (valid()) { detailIdentity.current = identity; setDetail(value); } }),
        management.call("skills.versions.list", { workspaceId: management.workspaceId, id: skill.id }).then(value => { if (valid()) setVersions(entries(value)); })] : []),
    ];
    void Promise.allSettled(reads).then(values => { if (valid()) { const failures = values.filter(value => value.status === "rejected"); if (failures.length) setError(failures.map(value => errorText((value as PromiseRejectedResult).reason)).join("；")); } });
    const changed = () => { void refreshHistory().catch(failure => { if (alive.current && latestIdentity.current === identity) setError(errorText(failure)); }); };
    window.addEventListener("rwb-model-save-changed", changed);
    return () => { alive.current = false; sequence.current++; readSequence.current++; metadataSequence.current++; historySequence.current++; window.removeEventListener("rwb-model-save-changed", changed); };
  }, [identity, reload]);
  useEffect(() => { setNotice(""); }, [identity]);

  useEffect(() => {
    const ticket = ++readSequence.current;
    setFile(undefined);
    if (!skill || !detail?.skill || !path || detailIdentity.current !== identity) { setFileBusy(false); return; }
    setFileBusy(true);
    void management.call("skills.read", { workspaceId: management.workspaceId, id: skill.id, revision: detail.skill.revision, path }).then(value => {
      if (!alive.current || ticket !== readSequence.current || latestIdentity.current !== identity) return;
      if (value.skill?.revision !== detail.skill.revision || value.skill?.treeHash !== detail.skill.treeHash || value.file?.path !== path) throw Error("文件版本已变化，请重新读取 Skill。");
      setFile(value.file);
    }).catch(failure => { if (alive.current && ticket === readSequence.current && latestIdentity.current === identity) setError(errorText(failure)); })
      .finally(() => { if (alive.current && ticket === readSequence.current && latestIdentity.current === identity) setFileBusy(false); });
  }, [identity, detail, path]);
  useEffect(() => {
    if (file?.textStatus !== "complete") return;
    const cached = drafts.get(draftKey);
    setFileDraft(cached?.text ?? file.text ?? ""); setEditing(Boolean(cached));
  }, [file, draftKey]);
  function changeDraft(text: string) {
    setFileDraft(text);
    if (text === file?.text) drafts.delete(draftKey);
    else drafts.set(draftKey, { text, sourceText: file?.text || "" });
  }
  function cancelEdit() {
    if (dirty) setDiscardDraft(true);
    else setEditing(false);
  }
  useEffect(() => {
    if (!actionRequest || actionRequest.serial === handledAction.current || actionRequest.skillId !== skill?.id) return;
    if (actionRequest.kind === "edit" && (!detail?.skill || detailIdentity.current !== identity)) return;
    handledAction.current = actionRequest.serial;
    if (actionRequest.kind === "edit") { onNavigate?.("files"); setEditing(true); }
    else void lifecyclePreview(actionRequest.kind);
  }, [actionRequest, identity, detail]);

  async function lifecyclePreview(kind: "update" | "remove" | "edit") {
    if (locked || !skill) return;
    if (kind === "edit" && (!detail?.skill || detailIdentity.current !== identity)) return;
    const selected = structuredClone(kind === "edit" ? detail!.skill : skill);
    const ticket = ++sequence.current; setBusy(kind + "-preview"); setError(""); setConfirmed(false);
    try {
      if (kind === "edit" && (selected.storage === "external-reference" || selected.origin === "shared")) throw Error("共享源由原工具管理。请从源目录导入私有副本后编辑。");
      const result = await management.call(kind === "update" ? "skills.upstream.check" : kind === "remove" ? "skills.registration.remove.preview" : "skills.files.edit.preview", {
        id: selected.id, expectedRevision: selected.revision, expectedTreeHash: selected.treeHash,
        ...(kind === "edit" ? { path, expectedFileHash: file?.sha256, content: fileDraft } : {}),
      });
      if (!current(ticket)) return;
      if (kind !== "edit") {
        const preview = kind === "update" ? result.updatePreview : result.preview;
        const fingerprint = kind === "update" ? result.updateFingerprint : result.previewFingerprint;
        if (!preview || !fingerprint || preview.workspaceId !== management.workspaceId || preview.id !== selected.id ||
          preview.expectedRevision !== selected.revision || preview.expectedTreeHash !== selected.treeHash)
          throw Error("生命周期预览与当前选中 Skill 版本不一致，请重新扫描后操作。");
      } else {
        const preview = result.editPreview, target = preview?.target, before = target?.before?.skill;
        if (!result.editFingerprint || preview?.workspaceId !== management.workspaceId || target?.kind !== "skill" || target.mode !== "update" ||
          target.id !== selected.id || before?.id !== selected.id || before.revision !== selected.revision || before.treeHash !== selected.treeHash ||
          target.before?.manifest?.treeHash !== selected.treeHash || !result.manifest?.treeHash)
          throw Error("文件修改预览与当前 Skill 的完整冻结版本不一致，请重新读取后操作。");
      }
      if (kind === "update") { setUpdateReview(result); setUpdatePath(result.diff?.[0]?.path || ""); setUpdateFiles({}); onNavigate?.("versions"); }
      else if (kind === "remove") setRemoveReview(result);
      else setEditReview(result);
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }
  async function lifecycleSave(kind: "update" | "remove" | "edit", resolution = "replace") {
    if (locked || !confirmed) return;
    const pending = kind === "update" ? updateReview : kind === "remove" ? removeReview : editReview;
    if (!pending) return;
    const ticket = ++sequence.current; setBusy(kind + "-save"); setError(""); onSavingChange(true); management.onSavingChange?.(true);
    try {
      const saved = await management.call(kind === "update" ? "skills.upstream.confirm" : kind === "remove" ? "skills.registration.remove.confirm" : "skills.files.edit.confirm", {
        confirmed: true, ...(kind === "update" ? { updatePreview: pending.updatePreview, updateFingerprint: pending.updateFingerprint, resolution } : kind === "remove" ? { preview: pending.preview, previewFingerprint: pending.previewFingerprint } : { editPreview: pending.editPreview, editFingerprint: pending.editFingerprint }),
      });
      if (!current(ticket)) return;
      if (kind === "edit") {
        const target = pending.editPreview?.target, before = target?.before?.skill, change = pending.editPreview?.proposal?.after?.files?.[0];
        if (saved.localSaved === true) { setEditReview(undefined); setConfirmed(false); }
        if (saved.localSaved !== true || saved.previousVersionRetained !== true || pending.editPreview?.workspaceId !== management.workspaceId ||
          target?.kind !== "skill" || target.mode !== "update" || !before || !Number.isSafeInteger(before.revision) || before.revision < 1 ||
          target.id !== before.id || target.before?.manifest?.treeHash !== before.treeHash || !change ||
          saved.skill?.id !== target.id || saved.skill?.revision !== before.revision + 1 ||
          !pending.manifest?.treeHash || saved.skill?.treeHash !== pending.manifest.treeHash) throw Error("文件保存回执与审核版本不匹配，草稿已保留。");
        const read = await management.call("skills.read", { workspaceId: management.workspaceId, id: saved.skill.id, revision: saved.skill.revision, path: change.path });
        if (!current(ticket)) return;
        if (read.skill?.id !== saved.skill.id || read.skill?.revision !== saved.skill.revision || read.skill?.treeHash !== saved.skill.treeHash ||
          read.file?.path !== change.path || read.file?.textStatus !== "complete" || read.file?.text !== change.content) throw Error("保存后的文件正文尚未核对成功，草稿已保留。请重新读取后核对。");
        drafts.delete(draftKey);
      }
      setEditReview(undefined); setUpdateReview(undefined); setRemoveReview(undefined); setEditing(false); setConfirmed(false);
      await management.onRegistryChanged(saved.skill?.id || saved.id); if (current(ticket)) { setReload(value => value + 1); setNotice(kind === "remove" ? "登记已移除，源文件及历史版本保留。" : "已保存，原版本可恢复。"); }
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { onSavingChange(false); management.onSavingChange?.(false); if (current(ticket)) setBusy(""); }
  }
  async function readUpdateFile() {
    if (locked || !updateReview?.updatePreview || !updatePath) return;
    const ticket = ++sequence.current; setBusy("update-read"); setError("");
    try {
      const result = await management.call("skills.upstream.read", { updatePreview: updateReview.updatePreview, updateFingerprint: updateReview.updateFingerprint, path: updatePath });
      if (!current(ticket)) return;
      if (result.readIdentity?.id !== skill?.id || result.readIdentity?.updateFingerprint !== updateReview.updateFingerprint) throw Error("更新文件与当前审核预览不匹配。");
      setUpdateFiles(previous => ({ ...previous, [updatePath]: result.comparison }));
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }

  function clearReview() { setReview(undefined); setRestore(undefined); setConfirmed(false); setResult(undefined); }
  async function reviewSuggestion(decision: "rejected" | "continue-requested") {
    if (locked || !review?.run.proposal || review.run.proposal.applied) return;
    const selected = review.run, ticket = ++sequence.current; setBusy("review"); setError(""); onSavingChange(true); management.onSavingChange?.(true);
    try {
      const value = await management.call("model.runs.proposal.review", { workspaceId: management.workspaceId, id: selected.id, expectedRevision: selected.revision, proposalFingerprint: selected.proposal.fingerprint || selected.proposalFingerprint, decision, confirmed: true });
      if (!current(ticket)) return;
      const saved = value.run || value;
      if (saved.id !== selected.id || saved.workspaceId !== management.workspaceId || saved.proposal?.reviewDecision !== decision) throw Error("审核回执与当前 Skill 建议不匹配。");
      clearReview(); await refreshHistory(ticket); setNotice(decision === "rejected" ? "建议已拒绝，任务与文件差异保留。" : "已记录继续修改，请在 Agent 中补充要求。");
      if (decision === "continue-requested" && current(ticket)) await management.openAgentTaskRun?.(saved.id);
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { onSavingChange(false); management.onSavingChange?.(false); if (current(ticket)) setBusy(""); }
  }

  async function previewRun(saved: Row, ticket: number, expectedId: string) {
    const run = saved.run || saved;
    if (!current(ticket)) return;
    if (!run || run.id !== expectedId || !(agentObjectRunMatches(run, { workspaceId: management.workspaceId, module: "skills", objectId: skill?.id, kind: "skill" }) || agentObjectRunMatches(run, { workspaceId: management.workspaceId, module: "skills", kind: "skill" }))) throw Error("任务记录与当前 Skill 工作区和对象不匹配，请重新读取任务记录。");
    const persistence = { status: "saved", workspaceId: management.workspaceId, revision: run.revision, durable: true };
    setResult(run.result ? { ...run.result, editing: Boolean(run.target || run.proposal), runId: run.id, persistence }
      : ["failed", "cancelled"].includes(run.state) ? { failed: true, text: run.error?.message || "原任务未完成，失败或取消记录已保存。", runId: run.id, persistence } : undefined);
    if (!run.proposal || run.proposal.applied || ["rejected", "continue-requested"].includes(run.proposal.reviewDecision) || run.proposalError) { setReview(undefined); if (run.proposalError) setError(run.proposalError); return; }
    const fingerprint = run.proposal.fingerprint || run.proposalFingerprint;
    const preview = await management.call("skills.proposals.preview", { workspaceId: management.workspaceId, runId: run.id, expectedRunRevision: run.revision, proposalFingerprint: fingerprint });
    if (!current(ticket)) return;
    if (preview.runId !== run.id || preview.runRevision !== run.revision || preview.proposalFingerprint !== fingerprint) throw Error("建议审核记录已变化，请重新读取任务记录。");
    setReview({ run, preview }); setConfirmed(false);
  }

  async function openAgent(mode: SkillTaskMode) {
    if (locked || (mode !== "create" && !skill)) return;
    const ticket = ++sequence.current;
    setBusy("open"); setError(""); setNotice("");
    try {
      if (!management.openAgentTask) throw Error("统一 Agent 入口尚未就绪，请检查应用连接。");
      const bundle = mode === "create" ? undefined : await readSkillPackage(management, String(skill!.id));
      if (!current(ticket)) return;
      if (bundle && (bundle.detail.skill.revision !== detail?.skill?.revision || bundle.detail.skill.treeHash !== detail?.skill?.treeHash)) throw Error("Skill 已变化，请重新读取后打开 Agent。");
      await management.openAgentTask(createSkillAgentTask({ workspaceId: management.workspaceId, projectId: management.projectId, skillId: skill?.id, mode, bundle }));
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }

  async function retrySave(id: string) {
    if (locked || !id || !management.models.retrySave) return;
    const ticket = ++sequence.current; setBusy("retry-save"); setError(""); setReview(undefined); setConfirmed(false);
    try {
      const saved = await management.models.retrySave(id);
      if (!current(ticket)) return;
      const persistence = saved.find(item => item.workspaceId === management.workspaceId && item.status === "saved");
      if (!persistence) throw Error(saved[0]?.error || "结果仍等待保存，本次没有重新请求模型。");
      await previewRun(await management.call("model.runs.get", { workspaceId: management.workspaceId, id }), ticket, id);
      await refreshHistory(ticket);
      if (current(ticket)) setNotice("原任务结果已保存，本次没有重新请求模型。");
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }

  async function openRun(id: string) {
    if (locked) return;
    const ticket = ++sequence.current; setBusy("history"); setError(""); clearReview();
    try { await previewRun(await management.call("model.runs.get", { workspaceId: management.workspaceId, id }), ticket, id); }
    catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }

  async function confirmedWrite(kind: "apply" | "restore-save") {
    if (locked || !confirmed) return;
    if (kind === "apply" && (!review || review.preview.validation?.ok === false)) return;
    if (kind === "restore-save" && !restore) return;
    const ticket = ++sequence.current;
    setBusy(kind); setError(""); onSavingChange(true); management.onSavingChange?.(true);
    try {
      const saved = kind === "apply" ? await management.call("model.runs.proposal.apply", { workspaceId: management.workspaceId, id: review!.run.id, expectedRevision: review!.preview.runRevision, proposalFingerprint: review!.preview.proposalFingerprint, confirmed: true })
          : await management.call("skills.versions.restore", { workspaceId: management.workspaceId, id: skill!.id, fromRevision: restore!.fromRevision, expectedRevision: restore!.targetRevision, expectedTreeHash: restore!.targetTreeHash, confirmed: true });
      if (!current(ticket)) return;
      if (kind === "apply" && (saved.run?.id !== review!.run.id || saved.run?.workspaceId !== management.workspaceId || saved.run?.origin?.module !== "skills" || saved.run?.target?.id !== review!.run.target?.id || saved.object?.id !== review!.run.target?.id || !saved.run.proposal?.applied)) throw Error("保存回执与已审核的 Skill 建议不匹配，请重新读取历史核对。");
      if (kind === "apply") window.dispatchEvent(new CustomEvent("rwb-agent-object-saved", { detail: { workspaceId: management.workspaceId, module: "skills", objectId: saved.object.id, runId: saved.run.id } }));
      clearReview();
      setNotice(kind === "apply" ? "已核对的 Skill 文件建议已保存，原版本可恢复。" : "Skill 版本已恢复，恢复前版本已保留。 ");
      await management.onRegistryChanged(saved.skill?.id || saved.object?.id || saved.id || skill?.id);
      if (current(ticket)) setReload(value => value + 1);
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { onSavingChange(false); management.onSavingChange?.(false); if (current(ticket)) setBusy(""); }
  }

  async function previewRestore() {
    if (locked || !skill || !fromRevision) return;
    const ticket = ++sequence.current; setBusy("restore-preview"); setError(""); clearReview();
    try {
      const [before, after] = await Promise.all([readSkillPackage(management, skill.id), readSkillPackage(management, skill.id, Number(fromRevision))]);
      if (!current(ticket)) return;
      if (before.detail.skill.revision !== detail?.skill?.revision || before.detail.skill.treeHash !== detail?.skill?.treeHash) throw Error("当前版本已变化，请重新读取后再预览恢复。");
      if (after.detail.skill.validation?.ok === false) throw Error("历史文件包未通过校验，无法确认恢复。历史文件仍保留。");
      setRestore({ fromRevision: Number(fromRevision), targetRevision: before.detail.skill.revision, targetTreeHash: before.detail.skill.treeHash, changes: skillPackageChanges(before, after) });
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }

  const inventory: Row[] = Array.isArray(detail?.inventory) ? detail.inventory : [];
  const packageRoot = typeof detail?.packageRoot === "string" ? detail.packageRoot : "";
  async function openDirectory() {
    if (locked || !skill) return;
    const ticket = ++sequence.current; setBusy("open-directory"); setError("");
    try {
      await openSkillDirectory(management, skill, () => current(ticket));
      if (current(ticket)) setNotice("已打开 Skill 所在目录。");
    } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (current(ticket)) setBusy(""); }
  }
  return <section className="skill-manager" aria-label="Skill 文件与管理">
    {skill && <div className="skill-object-toolbar"><span>{skillSourceLabel(detail?.skill || skill)}{detail?.skill && <> · 本地 v{detail.skill.revision}</>}</span><ActionMenu label="Skill 操作" iconOnly disabled={locked} actions={[
      { id: "explain", label: "使用 Agent 分析", icon: "agent", disabled: !detail || !management.openAgentTask, run: () => void openAgent("explain") },
      { id: "modify", label: "使用 Agent 修改", icon: "agent", disabled: !detail || !management.openAgentTask, run: () => void openAgent("update") },
      { id: "refresh", label: "重新读取", icon: "refresh", run: () => { clearReview(); setReload(value => value + 1); } },
      ...(packageRoot ? [{ id: "directory", label: "打开所在目录", icon: "folder" as const, run: () => void openDirectory() }] : []),
      { id: "upstream", label: "检查更新", icon: "refresh", run: () => void lifecyclePreview("update") },
      { id: "remove", label: "移除登记", icon: "trash", run: () => void lifecyclePreview("remove") },
    ]} /></div>}
    {skill && view === "overview" && <section className="skill-overview"><p>{skill.description}</p><dl className="settings-facts">
      <div><dt>来源</dt><dd>{skillSourceLabel(detail?.skill || skill)}</dd></div><div><dt>版本</dt><dd>{detail?.skill?.provenance?.upstreamRef || detail?.skill?.provenance?.upstreamCommit || "上游版本未记录"}</dd></div>
      <div><dt>文件</dt><dd>{inventory.length} 项</dd></div><div><dt>许可</dt><dd>{licenseLabel(detail?.skill?.provenance?.license)}</dd></div>
      <div><dt>原始来源</dt><dd>{detail?.skill?.provenance?.sourceUri || detail?.skill?.provenance?.sourcePath || "未记录"}</dd></div><div><dt>工作路径</dt><dd>{packageRoot ? <details><summary>查看工作路径</summary><code>{packageRoot}</code><Button disabled={locked} onClick={() => void navigator.clipboard.writeText(packageRoot).then(() => setNotice("工作路径已复制。"), failure => setError("复制工作路径：" + errorText(failure)))}>复制工作路径</Button></details> : detail?.skill?.storage === "builtin" ? "内置资源" : "未取得"}</dd></div></dl><Validation value={detail?.skill?.validation} /><SkillPackageRequirements dependencies={detail?.dependencies} permissions={detail?.permissions} /></section>}
    {detail && <section className="skill-package-reader" hidden={view !== "files"}><Validation value={detail.skill?.validation} />
      <div className="skill-file-workspace"><Inventory files={inventory} /><div className="skill-file-content">
      <label>查看文件<select aria-label="Skill 文件" value={path} disabled={writing} onChange={event => { setEditing(false); setPath(event.target.value); }}>{inventory.filter(entry => entry.kind !== "directory").map(entry => <option key={entry.path} value={entry.path}>{entry.path} · {skillFileStatus(entry)}</option>)}</select></label>
      {draftStorageError && <p role="alert">{draftStorageError}</p>}
      {fileBusy ? <p role="status">正在读取完整文件…</p> : editing && file?.textStatus === "complete" ? <>{dirty && <p role="status">此文件有未保存修改。{drafts instanceof SkillFileDraftStore && !draftStorageError ? "本机草稿已保存，切换文件、页面和重启程序后可恢复。" : "切换文件或页面会保留本次草稿。"}</p>}<textarea className="skill-file-editor" aria-label="编辑 Skill 文件" value={fileDraft} disabled={locked || detail.skill.storage === "external-reference"} onChange={event => changeDraft(event.target.value)} /><div className="toolbar"><Button disabled={locked || fileDraft === file.text || detail.skill.storage === "external-reference"} onClick={() => void lifecyclePreview("edit")}>预览修改</Button><Button disabled={locked} onClick={cancelEdit}>取消编辑</Button><Button disabled={locked} onClick={() => void navigator.clipboard.writeText(fileDraft).then(() => setNotice("草稿已复制。"), failure => setError("复制草稿：" + errorText(failure)))}>复制草稿</Button></div></> : <><FileContent file={file} missing="选择文件以读取完整内容。" />{file?.textStatus === "complete" && <Button disabled={locked || detail.skill.storage === "external-reference"} onClick={() => setEditing(true)}>编辑文件</Button>}</>}
      {file?.textStatus === "complete" && file.path?.endsWith(".md") && <details><summary>Markdown 阅读预览</summary><Markdown text={file.text} onLink={onLink} /></details>}
      </div></div>
    </section>}
    {skill && view === "adaptation" && <section className="skill-adaptation"><h4>来源与适配</h4><dl className="settings-facts"><div><dt>原始来源</dt><dd>{detail?.skill?.provenance?.sourceUri || detail?.skill?.provenance?.sourcePath || "未记录"}</dd></div><div><dt>上游 Commit</dt><dd>{detail?.skill?.provenance?.upstreamCommit || "未记录"}</dd></div><div><dt>包内适配来源</dt><dd>{detail?.skill?.provenance?.adaptedFrom || "未记录"}</dd></div><div><dt>本地修改</dt><dd>{detail?.skill?.provenance?.localModified === true ? "有修改" : detail?.skill?.provenance?.localModified === false ? "无修改" : "未记录"}</dd></div></dl><SkillAdapterRelation relation={detail?.skill?.adapter} />{!detail?.skill?.adapter && <p>无另行登记的适配关系。</p>}<Button disabled={locked || !management.openAgentTask} onClick={() => void openAgent("update")}>使用 Agent 分析适配</Button></section>}
    {detail?.skill && view === "adaptation" && <SkillAdapterEditor management={{ ...management, onSavingChange: saving => { setAdapterSaving(saving); onSavingChange(saving); management.onSavingChange?.(saving); } }} skill={detail.skill} disabled={Boolean(busy)} onSaved={async receipt => { await management.onRegistryChanged(receipt.adapter.upstreamSkillId); if (alive.current && latestIdentity.current === identity) setReload(value => value + 1); }} />}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    {result && <div className="skill-management-answer">
      <button disabled={locked || !management.openAgentTaskRun} onClick={() => void management.openAgentTaskRun?.(result.runId).catch(failure => { if (alive.current && latestIdentity.current === identity) setError(errorText(failure)); })}>在 Agent 中查看完整回答</button>
      {result.truncated && <p role="alert">回答未完整返回，不能确认应用文件修改。</p>}
      {result.proposalError && <p role="alert">建议无法审核：{result.proposalError}</p>}
      {result.failed && <p role="status">原任务失败或取消，记录已保留。</p>}
      {result.persistence?.status === "pending" && <p role="status">Agent 任务结果等待保存。<button disabled={locked || !result.runId || !management.models.retrySave} onClick={() => void retrySave(result.runId)}>只重试保存</button></p>}
    </div>}
    {review && <div className="skill-review" aria-label="Skill 文件建议审核"><h4>Skill 文件建议 · 待审核</h4><p>{review.run.proposal?.explanation}</p><p>任务记录版本 {review.preview.runRevision} · 原 Skill 版本 {review.preview.targetRevision ?? "新建"}</p><Validation value={review.preview.validation} /><FileChanges changes={review.preview.changes || []} />
      {(review.preview.unchanged || []).length > 0 && <details><summary>保持原内容的文件与目录</summary><Inventory files={review.preview.unchanged} /></details>}
      <label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={locked || review.preview.validation?.ok === false || result?.truncated} onChange={event => setConfirmed(event.target.checked)} />我已逐文件核对，确认保存此 Skill 建议</label><div className="toolbar"><button disabled={locked || !confirmed || review.preview.validation?.ok === false || result?.truncated} onClick={() => void confirmedWrite("apply")}>{busy === "apply" ? "正在保存…" : "确认 Skill 建议并保存"}</button><button disabled={locked} onClick={() => void reviewSuggestion("rejected")}>拒绝建议</button><button disabled={locked} onClick={() => void reviewSuggestion("continue-requested")}>继续修改</button></div>
    </div>}
    {skill && <section className="skill-versions" hidden={view !== "versions"}><div className="toolbar"><h4>版本历史 · {versions.length} 项</h4><Button disabled={locked} onClick={() => void lifecyclePreview("update")}>检查更新</Button></div><label>历史版本<select aria-label="Skill 历史版本" value={fromRevision} disabled={locked} onChange={event => { setFromRevision(event.target.value); setRestore(undefined); setConfirmed(false); }}><option value="">选择要恢复的版本</option>{versions.map(item => <option key={`${item.revision}-${item.treeHash}`} value={item.revision} disabled={item.current}>v{item.revision} · {({ baseline: "内置基线", import: "导入", create: "创建", edit: "修改", restore: "恢复", imported: "导入", created: "创建", edited: "修改", restored: "恢复" } as Record<string, string>)[item.action] || item.action}{item.current ? " · 当前" : ""}{item.createdAt ? ` · ${new Date(item.createdAt).toLocaleString("zh-CN")}` : ""}</option>)}</select></label><button disabled={locked || !fromRevision} onClick={() => void previewRestore()}>预览恢复差异</button></section>}
    {restore && <div className="skill-review" aria-label="Skill 版本恢复审核"><h4>恢复至 v{restore.fromRevision}</h4><p>当前 v{restore.targetRevision} 会先保留为可恢复的历史版本。</p><FileChanges changes={restore.changes} /><label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={locked} onChange={event => setConfirmed(event.target.checked)} />我已核对完整文件差异，确认恢复此版本</label><div className="toolbar"><button disabled={locked || !confirmed} onClick={() => void confirmedWrite("restore-save")}>{busy === "restore-save" ? "正在恢复…" : "确认恢复 Skill 版本"}</button><button disabled={locked} onClick={() => { setRestore(undefined); setConfirmed(false); }}>取消恢复</button></div></div>}
    {view === "review" && <section className="skill-task-history"><h4>管理任务 · {history.length} 项</h4><ul>{history.map(run => <li key={run.id}><button disabled={locked} onClick={() => void openRun(run.id)}>{run.purpose || "Skill 任务"} · {run.startedAt || run.createdAt ? new Date(run.startedAt || run.createdAt).toLocaleString("zh-CN") : run.state}</button>{pendingIds.includes(run.id) && <button disabled={locked || !management.models.retrySave} onClick={() => void retrySave(run.id)}>只重试保存 · {run.purpose || "原任务"}</button>}</li>)}</ul></section>}
    {editReview && <Dialog title="审核文件修改" onClose={() => { if (!locked) setEditReview(undefined); }}><Validation value={editReview.validation} /><FileChanges changes={editReview.changes || []} /><label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={locked} onChange={event => setConfirmed(event.target.checked)} />我已核对文件差异，确认保存</label><Button disabled={locked || !confirmed || editReview.validation?.ok === false} onClick={() => void lifecycleSave("edit")}>确认保存</Button></Dialog>}
    {discardDraft && <Dialog title="放弃文件草稿" onClose={() => setDiscardDraft(false)}><p>“{path}”尚未保存。确认后将放弃此文件的本次修改。</p><div className="toolbar"><Button onClick={() => { drafts.delete(draftKey); setFileDraft(file?.text || ""); setEditing(false); setDiscardDraft(false); }}>放弃草稿</Button><Button variant="primary" onClick={() => setDiscardDraft(false)}>继续编辑</Button></div></Dialog>}
    {removeReview && <Dialog title="移除 Skill 登记" onClose={() => { if (!locked) setRemoveReview(undefined); }}><p>从 Workbench 已安装列表移除“{skill?.name}”。私有历史文件和外部共享源均保留。</p><label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={locked} onChange={event => setConfirmed(event.target.checked)} />确认移除此登记</label><Button disabled={locked || !confirmed} onClick={() => void lifecycleSave("remove")}>移除登记</Button></Dialog>}
    {updateReview && <Dialog title="审核上游更新" onClose={() => { if (!locked) setUpdateReview(undefined); }}><p>{updateReview.candidate?.metadata?.name || skill?.name}</p><SkillPackageRequirements dependencies={updateReview.candidate?.dependencies} permissions={updateReview.candidate?.permissions} /><SkillAdapterRelation relation={updateReview.updatePreview?.adapter} />
      <ul className="skill-update-file-list">{(updateReview.diff || []).map((change: Row) => <li key={change.path}><button disabled={locked} aria-current={updatePath === change.path ? "true" : undefined} onClick={() => { setUpdatePath(change.path); setConfirmed(false); }}>{change.path}</button><span>{change.conflict ? "存在冲突" : change.change === "deleted" ? "删除" : "变更"}{updateFiles[change.path] ? " · 已读取" : " · 正文未读取"}</span></li>)}</ul>
      {updatePath && <><Button disabled={locked} onClick={() => void readUpdateFile()}>读取所选文件完整对比</Button><FileChanges changes={[{ ...(updateReview.diff || []).find((change: Row) => change.path === updatePath), ...(updateFiles[updatePath] || {}) }]} /></>}
      {(updateReview.conflicts || []).map((conflict: Row | string, index: number) => <p role="alert" key={index}>{typeof conflict === "string" ? conflict : conflict.message || conflict.path}</p>)}<label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={locked || !updateReview.updatePreview} onChange={event => setConfirmed(event.target.checked)} />我已核对变更、依赖与适配影响</label><div className="toolbar"><Button disabled={locked || !confirmed} onClick={() => void lifecycleSave("update", "replace")}>应用更新</Button><Button disabled={locked || !confirmed} onClick={() => void lifecycleSave("update", "keep-local")}>保留本地修改</Button><Button disabled={locked || !confirmed} onClick={() => void lifecycleSave("update", "create-copy")}>另存副本</Button></div></Dialog>}
  </section>;
}
