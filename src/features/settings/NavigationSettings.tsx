import { useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import HelpTip from "../../shared/ui/HelpTip";
import { moveNavigationItem, navigationItems, navigationPreferencesKey, parseNavigationPreferences, type NavigationPreferences } from "../navigation/navigation-preferences";

export default function NavigationSettings({ settings, onSaved, onError }: { settings: Row; onSaved: (settings: Row) => void; onError: (error: string) => void }) {
  const preferences = parseNavigationPreferences(settings[navigationPreferencesKey]);
  const [saving, setSaving] = useState(false);
  async function save(next: NavigationPreferences) {
    setSaving(true);
    try { await call("settings.set", { key: navigationPreferencesKey, value: next }); onSaved({ ...settings, [navigationPreferencesKey]: next }); }
    catch (error) { onError(errorText(error)); }
    finally { setSaving(false); }
  }
  return <section aria-label="导航与菜单设置">
    <h3>导航与菜单 <HelpTip label="导航与菜单">调整左侧菜单顺序和可见性。隐藏的功能仍可通过命令搜索打开；设置和帮助始终保留。</HelpTip></h3>
    <ol className="navigation-settings-list">
      {preferences.order.map((id, index) => {
        const item = navigationItems.find(item => item.id === id)!;
        return <li key={id}><label className="checkbox-label"><input type="checkbox" checked={!preferences.hidden.includes(id)} disabled={saving || id === "library"} onChange={event => void save({ ...preferences, hidden: event.target.checked ? preferences.hidden.filter(hidden => hidden !== id) : [...preferences.hidden, id] })} />{item.label}</label>
          <div className="toolbar"><button aria-label={`上移${item.label}`} disabled={saving || index === 0} onClick={() => void save(moveNavigationItem(preferences, id, -1))}>上移</button><button aria-label={`下移${item.label}`} disabled={saving || index === preferences.order.length - 1} onClick={() => void save(moveNavigationItem(preferences, id, 1))}>下移</button></div>
        </li>;
      })}
    </ol>
    <button disabled={saving} onClick={() => void save(parseNavigationPreferences(undefined))}>恢复默认排序与显示</button>
    {saving && <p role="status">正在保存…</p>}
  </section>;
}
