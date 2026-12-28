import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { Button } from "../../shared/ui";
import type { SkillManagement } from "./skill-management";

function sameVersion(left: Row, right: Row) {
  return left.id === right.id && left.revision === right.revision && left.treeHash === right.treeHash;
}
function privateAdapter(skill: Row, upstreamId: string) {
  return skill.id !== upstreamId && skill.origin !== "builtin" && skill.origin !== "shared" &&
    skill.storage !== "builtin" && skill.storage !== "external-reference" &&
    (skill.storage === "workbench-private" || skill.origin === "imported" || skill.origin === "created");
}
function relationIdentity(relation: Row | undefined | null) {
  return relation ? JSON.stringify([relation.upstreamSkillId, relation.upstreamRevision, relation.upstreamTreeHash,
    relation.skillId, relation.revision, relation.treeHash, relation.note, relation.savedAt]) : "null";
}
function Version({ title, skill }: { title: string; skill: Row }) {
  return <div><strong>{title} · {skill.name || skill.id}</strong><dl className="settings-facts">
    <div><dt>Skill ID</dt><dd>{skill.id}</dd></div><div><dt>版本</dt><dd>v{skill.revision}</dd></div>
    <div><dt>树指纹</dt><dd><code>{skill.treeHash}</code></dd></div>
  </dl></div>;
}

export default function SkillAdapterEditor({ management, skill, disabled = false, onSaved }: {
  management: SkillManagement; skill: Row; disabled?: boolean; onSaved: (receipt: Row) => void | Promise<void>;
}) {
  const [upstream, setUpstream] = useState<Row>(), [candidates, setCandidates] = useState<Row[]>([]);
  const [selectedId, setSelectedId] = useState(""), [candidate, setCandidate] = useState<Row>();
  const [note, setNote] = useState(""), [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState(), [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [savedReceipt, setSavedReceipt] = useState<Row>(), [reload, setReload] = useState(0);
  const alive = useRef(false), sequence = useRef(0), busyRef = useRef(false);
  const identity = JSON.stringify([management.workspaceId, skill.id, skill.revision, skill.treeHash]);
  const latestIdentity = useRef(identity); latestIdentity.current = identity;
  const valid = (ticket: number) => alive.current && sequence.current === ticket && latestIdentity.current === identity &&
    management.workspaceId === getWorkspaceIdentity();
  function verifiedRead(result: Row, expected: Row) {
    if (result.workspaceId !== management.workspaceId || !result.skill || !sameVersion(result.skill, expected) ||
      !Number.isInteger(result.skill.revision) || !result.skill.treeHash ||
      result.readIdentity?.workspaceId !== management.workspaceId || !sameVersion(result.readIdentity, expected)) {
      throw Error("Skill 身份或版本已变化，请重新扫描并审核适配关系。");
    }
    return result.skill;
  }
  useEffect(() => {
    alive.current = true; const ticket = ++sequence.current;
    busyRef.current = true; setBusy("read"); setError(""); setNotice(""); setUpstream(undefined);
    setCandidate(undefined); setSelectedId(""); setCandidates([]); setNote(""); setConfirmed(false); setSavedReceipt(undefined);
    void Promise.all([
      management.call("skills.read", { workspaceId: management.workspaceId, id: skill.id }),
      management.call("skills.list", { workspaceId: management.workspaceId }),
    ]).then(([read, listed]) => {
      if (!valid(ticket)) return;
      setUpstream(verifiedRead(read, skill));
      setCandidates(entries(listed).filter(item => privateAdapter(item, skill.id)));
    }).catch(failure => { if (valid(ticket)) setError(errorText(failure)); })
      .finally(() => { if (valid(ticket)) { busyRef.current = false; setBusy(""); } });
    return () => { alive.current = false; sequence.current++; };
  }, [identity, reload]);

  async function select(id: string) {
    if (disabled || busyRef.current || savedReceipt) return;
    const listed = candidates.find(item => item.id === id), ticket = ++sequence.current;
    setSelectedId(id); setCandidate(undefined); setConfirmed(false); setError(""); setNotice("");
    if (!listed) return;
    busyRef.current = true; setBusy("candidate");
    try {
      const read = await management.call("skills.read", { workspaceId: management.workspaceId, id });
      if (!valid(ticket)) return;
      const selected = verifiedRead(read, listed);
      if (!privateAdapter(selected, skill.id)) throw Error("适配层必须是独立的 Workbench 私有 Skill。");
      setCandidate(selected);
    } catch (failure) { if (valid(ticket)) setError(errorText(failure)); }
    finally { if (valid(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function save() {
    if (disabled || busyRef.current || !upstream || !candidate || (!confirmed && !savedReceipt)) return;
    if (management.workspaceId !== getWorkspaceIdentity()) { setError("工作区已切换，请在当前工作区重新操作。"); return; }
    const ticket = ++sequence.current; busyRef.current = true; setBusy("save"); setError(""); setNotice("");
    management.onSavingChange?.(true);
    try {
      let saved = savedReceipt;
      if (!saved) {
        const [sourceRead, candidateRead] = await Promise.all([
          management.call("skills.read", { workspaceId: management.workspaceId, id: upstream.id }),
          management.call("skills.read", { workspaceId: management.workspaceId, id: candidate.id }),
        ]);
        if (!valid(ticket)) return;
        const source = verifiedRead(sourceRead, upstream), adapter = verifiedRead(candidateRead, candidate);
        if (!privateAdapter(adapter, source.id)) throw Error("适配层已不再是可关联的私有 Skill，请重新审核。");
        if (relationIdentity(source.adapter) !== relationIdentity(upstream.adapter)) throw Error("原适配关系已变化，请重新读取并审核。");
        saved = await management.call("skills.adapter.save", {
          workspaceId: management.workspaceId, id: source.id, expectedRevision: source.revision, expectedTreeHash: source.treeHash,
          expectedAdapter: source.adapter ?? null,
          adapter: { skillId: adapter.id, expectedRevision: adapter.revision, expectedTreeHash: adapter.treeHash, note }, confirmed: true,
        });
        if (!valid(ticket)) return;
        if (saved.localSaved === true) setSavedReceipt(saved);
      }
      const relation = saved.adapter;
      if (saved.localSaved !== true || saved.upstreamFilesModified !== false ||
        relation?.upstreamSkillId !== upstream.id || relation.upstreamRevision !== upstream.revision ||
        relation.upstreamTreeHash !== upstream.treeHash || relation.skillId !== candidate.id ||
        relation.revision !== candidate.revision || relation.treeHash !== candidate.treeHash || relation.note !== note ||
        typeof relation.savedAt !== "string" || !relation.savedAt.trim()) throw Error("保存回执与已审核的双方版本不一致，请重新核对已保存记录。");
      const readBack = await management.call("skills.read", { workspaceId: management.workspaceId, id: upstream.id });
      if (!valid(ticket)) return;
      const source = verifiedRead(readBack, upstream);
      if (relationIdentity(source.adapter) !== relationIdentity(relation)) throw Error("适配关系尚未完整读回，保留保存回执，请重试核对。");
      setConfirmed(false); setUpstream(source);
      await onSaved(saved);
      if (valid(ticket)) setNotice("适配关系已保存并读回核对。");
    } catch (failure) { if (valid(ticket)) setError(errorText(failure)); }
    finally { management.onSavingChange?.(false); if (valid(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  const locked = disabled || Boolean(busy), relation = upstream?.adapter;
  return <section aria-label="关联私有适配 Skill">
    <div className="toolbar"><h4>关联私有适配 Skill</h4><Button disabled={locked} onClick={() => setReload(value => value + 1)}>重新读取</Button></div>
    {upstream && <Version title="上游原包" skill={upstream} />}
    {upstream && <div aria-label="原适配关系">{relation ? <><p>当前关联：{relation.upstreamSkillId} v{relation.upstreamRevision} → {relation.skillId} v{relation.revision}</p>
      <details><summary>原关系指纹与说明</summary><p>上游树指纹：<code>{relation.upstreamTreeHash}</code></p><p>适配树指纹：<code>{relation.treeHash}</code></p><p>{relation.note || "未填写说明"}</p><p>{relation.savedAt}</p></details></> : <p>尚未登记独立适配关系。</p>}</div>}
    <label>私有适配包<select aria-label="选择私有适配 Skill" value={selectedId} disabled={locked || !upstream || Boolean(savedReceipt)} onChange={event => void select(event.target.value)}>
      <option value="">选择已安装的私有 Skill</option>{candidates.map(item => <option key={item.id} value={item.id}>{item.name || item.id} · v{item.revision}</option>)}
    </select></label>
    {upstream && !candidates.length && !busy && <p>当前没有可关联的私有 Skill。先导入或创建独立私有包，再重新读取。</p>}
    {candidate && <Version title="选中的私有适配包" skill={candidate} />}
    <label>关系说明<textarea aria-label="适配关系说明" value={note} disabled={locked || Boolean(savedReceipt)} onChange={event => { setNote(event.target.value); setConfirmed(false); }} /></label>
    <label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={locked || !candidate || Boolean(savedReceipt)} onChange={event => setConfirmed(event.target.checked)} />我已核对双方版本和原关系，确认保存关联</label>
    <Button disabled={locked || !candidate || (!confirmed && !savedReceipt)} onClick={() => void save()}>{savedReceipt ? "核对已保存关系并刷新" : "保存适配关系"}</Button>
    {busy && <p role="status">{busy === "save" ? "正在保存并核对适配关系…" : "正在读取 Skill…"}</p>}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
  </section>;
}
