import { useMemo, useState } from "react";
import type { Row } from "../../shared/api";
import { Icon, SearchBox, Tabs, type MenuAction } from "../../shared/ui";
import { ActionMenu, ToggleRow } from "../../shared/ui/WorkbenchControls";
import { skillSourceLabel } from "./skill-management";

export default function SkillsSidebar({ skills, selectedId, disabled, locked, moduleView, onModuleView, onSelect, onToggle, actions }: {
  skills: Row[]; selectedId?: string; disabled: Record<string, boolean>; locked: boolean;
  moduleView: "installed" | "discovery"; onModuleView: (view: "installed" | "discovery") => void;
  onSelect: (id: string) => void; onToggle: (skill: Row) => void; actions: (skill: Row) => MenuAction[];
}) {
  const [query, setQuery] = useState("");
  const visible = useMemo(() => skills.filter(skill => [skill.name, skill.description, skill.author, skillSourceLabel(skill), skill.provenance?.repository]
    .filter(Boolean).join(" ").toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())), [skills, query]);
  return <div className="skills-sidebar">
    <Tabs label="Skills 工作区" items={[{ id: "installed", label: "已安装" }, { id: "discovery", label: "发现" }]} active={moduleView} onChange={view => onModuleView(view as "installed" | "discovery")} />
    <SearchBox label="搜索 Skills" placeholder="搜索 Skills…" value={query} onChange={event => setQuery(event.target.value)} onClear={() => setQuery("")} />
    <div className="skills-sidebar-list" role="list" aria-label="已安装 Skills">
      {visible.map(skill => {
        const version = skill.provenance?.upstreamRef || skill.provenance?.upstreamCommit?.slice(0, 7) || (Number.isFinite(skill.revision) ? `本地 v${skill.revision}` : "");
        const state = skill.sourceState || skill.registration?.state || skill.status;
        const stateLabel = ({ "source-changed": "源已变化", "source-missing": "路径失效", invalid: "文件无效", conflict: "存在冲突" } as Record<string, string>)[state];
        return <div key={skill.id} role="listitem" className={`skills-sidebar-row${moduleView === "installed" && selectedId === skill.id ? " selected" : ""}`}>
          <button className="skills-sidebar-select" title={skill.name} disabled={locked} onClick={() => onSelect(skill.id)} aria-current={moduleView === "installed" && selectedId === skill.id ? "true" : undefined}>
            <Icon name="skills" size={18} /><span><span className="skills-sidebar-name">{skill.name}</span>
              <span className="skills-sidebar-source">{skillSourceLabel(skill)}{version ? ` · ${version}` : ""}</span>
              {stateLabel && <span className="skills-sidebar-issue">{stateLabel}</span>}
            </span>
          </button>
          <ToggleRow label={`启用 ${skill.name}`} className="skills-sidebar-toggle" checked={!disabled[skill.id] && skill.enabled !== false} disabled={locked} onChange={() => onToggle(skill)} />
          <ActionMenu label={`${skill.name}更多操作`} iconOnly disabled={locked} actions={actions(skill)} />
        </div>;
      })}
      {!visible.length && <p className="sidebar-empty">{query ? "没有匹配的 Skill" : "尚无已安装 Skill"}</p>}
    </div>
  </div>;
}
