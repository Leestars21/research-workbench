import { useState } from "react";
import { errorText } from "../../shared/api";
import { Button, Input, Select } from "../../shared/ui";
import type { Detail, Group, Library } from "./local-library-service";

function ancestors(group: Group, byId: Map<string, Group>) {
  const chain: Group[] = [];
  const seen = new Set<string>();
  let current: Group | undefined = group;
  while (current && !seen.has(current.id)) {
    chain.push(current);
    seen.add(current.id);
    current = current.parentId ? byId.get(current.parentId) : undefined;
  }
  return chain.reverse();
}
export function groupPaths(groups: Group[]) {
  const byId = new Map(groups.map(g => [g.id, g]));
  const paths = groups.map(group => ancestors(group, byId).map(g => g.name).join(" / "));
  const duplicates = new Set<string>(), seen = new Set<string>();
  for (const path of paths) {
    if (seen.has(path)) duplicates.add(path);
    seen.add(path);
  }
  return new Map(groups.map((group, i) => [group.id, paths[i] + (duplicates.has(paths[i]) ? " · " + group.id : "")]));
}

type EditorProps = {
  library: Library; paths: Map<string, string>; lock: (value: boolean) => void;
  refresh: (message?: string, keepRecord?: boolean) => void;
};

function useSave({ lock, refresh }: EditorProps, keepRecord: boolean) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function save(write: () => Promise<unknown>, message: string) {
    if (busy || error) return;
    lock(true);
    setBusy(true);
    try {
      await write();
      refresh(message, keepRecord);
    } catch (reason) {
      const conflict = errorText(reason).includes("REVISION_CONFLICT");
      setError(conflict ? "版本冲突，当前修改未写入。请重新读取后核对。" : "未确认保存结果，请重新读取后核对。" + errorText(reason));
      setBusy(false);
    }
  }
  const feedback = error ? <div role="alert">{error}
    <Button small onClick={() => refresh("", keepRecord)}>放弃草稿并重新读取</Button>
  </div> : busy ? <span role="status">正在保存…</span> : null;
  return { save, blocked: busy || !!error, feedback };
}

function toggle(items: string[], value: string) {
  return items.includes(value) ? items.filter(item => item !== value) : [...items, value];
}
const normalize = (name: string) => name.trim().replace(/\s+/gu, " ").toLowerCase();
const suggestions = ["BNN", "参数可辨识", "组会汇报"];

export function RecordEditor(props: EditorProps & { record: Detail; groups?: Group[] }) {
  const { record, groups, paths, library, lock } = props;
  const { metadata, origin } = record;
  const saved = record.userTags.map(tag => tag.name);
  const [tags, setTags] = useState(saved);
  const [draft, setDraft] = useState("");
  const [ids, setIds] = useState(record.groupIds);
  const [editing, setEditing] = useState<"tags" | "groups">();
  const { save, blocked, feedback } = useSave(props, true);
  function edit(kind: typeof editing) {
    setEditing(kind);
    lock(!!kind);
  }
  function discard() {
    setTags(saved);
    setDraft("");
    setIds(record.groupIds);
    edit(undefined);
  }
  const tagChoices = Array.from(new Map([...suggestions, ...saved, ...tags].map(t => [normalize(t), t])).values());
  const canAdd = !!draft.trim() && !tags.some(t => normalize(t) === normalize(draft)) && tags.length < 100;
  const canSave = !draft.trim() && (saved.length !== tags.length || saved.some(t => !tags.includes(t)));
  function addTag() {
    if (!canAdd) return;
    setTags([...tags, draft.trim()]);
    setDraft("");
    edit("tags");
  }
  const missing = ids.some(id => !paths.has(id));
  const changed = ids.length !== record.groupIds.length || ids.some(id => !record.groupIds.includes(id));
  return <>
    <strong>{metadata.title}</strong>
    <small>{origin.sourceId} · {origin.sourceItemKey} · {metadata.id}</small>
    <fieldset disabled={blocked || editing === "groups"}>
      <legend>我的标签</legend>
      <div className="ll-line">{tagChoices.map(name => <Button small key={name} aria-pressed={tags.includes(name)}
        disabled={tags.length >= 100 && !tags.includes(name)} onClick={() => { setTags(toggle(tags, name)); edit("tags"); }}>{name}</Button>)}</div>
      <div className="ll-line"><Input label="新标签" maxLength={128} placeholder="输入标签后按回车" value={draft}
        onChange={e => { setDraft(e.target.value); edit("tags"); }}
        onKeyDown={e => { if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); addTag(); } }} />
        <Button small disabled={!canAdd} onClick={addTag}>添加</Button></div>
      {editing === "tags" && <div className="ll-line">
        <Button small variant="primary" disabled={!canSave} onClick={() => save(() => library.setTags(record, tags), "标签已保存")}>保存标签</Button>
        <Button small onClick={discard}>取消修改</Button>
      </div>}
    </fieldset>
    <fieldset disabled={blocked || editing === "tags" || !groups || missing}>
      <legend>所属分组</legend>
      {groups && !groups.length && <small>先在“管理分组”中新建分组。</small>}
      {groups && missing && <small>分组目录有变化，请刷新后再编辑。</small>}
      <div className="ll-choices">{groups?.map(group => <label key={group.id}>
        <input type="checkbox" checked={ids.includes(group.id)} disabled={ids.length >= 100 && !ids.includes(group.id)}
          onChange={() => { setIds(toggle(ids, group.id)); edit("groups"); }} /> {paths.get(group.id)}
      </label>)}</div>
      {editing === "groups" && <div className="ll-line">
        <Button small variant="primary" disabled={!changed} onClick={() => save(() => library.setMemberships(record, ids), "所属分组已保存")}>保存分组</Button>
        <Button small onClick={discard}>取消修改</Button>
      </div>}
    </fieldset>
    {feedback}
  </>;
}

export function GroupEditor(props: EditorProps & { groups: Group[] }) {
  const { library, groups, paths } = props;
  const [target, setTarget] = useState("");
  const [name, setName] = useState("");
  const [parent, setParent] = useState("");
  const { save, blocked, feedback } = useSave(props, false);
  const byId = new Map(groups.map(group => [group.id, group]));
  const moving = byId.get(target);
  const parents = moving ? groups.filter(g => !ancestors(g, byId).some(a => a.id === target)) : groups;
  return <>
    <fieldset disabled={blocked}>
      <Select label="分组操作" value={target} onChange={e => {
        setTarget(e.target.value);
        setParent(byId.get(e.target.value)?.parentId ?? "");
      }}><option value="">新建分组</option>{groups.map(g => <option value={g.id} key={g.id}>移动 · {paths.get(g.id)}</option>)}</Select>
      {!moving && <Input label="分组名称" maxLength={128} value={name} onChange={e => setName(e.target.value)} />}
      <Select label="上级分组" value={parent} onChange={e => setParent(e.target.value)}>
        <option value="">顶层</option>{parents.map(g => <option value={g.id} key={g.id}>{paths.get(g.id)}</option>)}
      </Select>
      {moving ? <Button small variant="primary" disabled={(parent || null) === moving.parentId}
        onClick={() => save(() => library.move(moving, parent || null), "分组已移动")}>移动分组</Button>
        : <Button small variant="primary" disabled={!name.trim()}
          onClick={() => save(() => library.create(name, parent || null), "分组已创建")}>新建分组</Button>}
    </fieldset>
    {feedback}
  </>;
}
