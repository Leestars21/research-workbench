import { useId, useState } from "react";
import type { SettingsCategory } from "../../shared/contracts";
import { filterSettingsGroups } from "./settings-model";

export default function SettingsNavigation({ category, onSelect }: {
  category: string;
  onSelect(category: SettingsCategory): void;
}) {
  const searchId = useId();
  const [query, setQuery] = useState("");
  const groups = filterSettingsGroups(query);
  return <nav className="settings-navigation" aria-label="设置分类">
    <label className="settings-search" htmlFor={searchId}>搜索设置
      <input id={searchId} type="search" value={query} placeholder="目录、模型、备份…" onChange={event => setQuery(event.target.value)} />
    </label>
    {groups.map(group => <div className="settings-navigation-group" key={group.id}>
      <h3>{group.label}</h3>
      {group.items.map(([id, label]) => <button key={id} aria-current={id === category ? "page" : undefined} onClick={() => onSelect(id)}>{label}</button>)}
    </div>)}
    {!groups.length && <p role="status" className="muted">没有匹配的设置。</p>}
  </nav>;
}
