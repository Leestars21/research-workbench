export const navigationPreferencesKey = "navigationPreferences";
export const navigationItems = [
  { id: "library", label: "文献库", icon: "library" },
  { id: "summaries", label: "AI 总结", icon: "notes" },
  { id: "discovery", label: "文献发现", icon: "discover" },
  { id: "projects", label: "科研项目与笔记", icon: "folder" },
  { id: "graph", label: "科研分析", icon: "graph" },
  { id: "tasks", label: "任务中心", icon: "tasks" },
  { id: "skills", label: "科研 Skills", icon: "skills" },
] as const;
export type NavigationId = (typeof navigationItems)[number]["id"];
export type NavigationPreferences = { order: NavigationId[]; hidden: NavigationId[] };
export function parseNavigationPreferences(value: unknown): NavigationPreferences {
  const saved = value && typeof value === "object" ? value as Record<string, unknown> : {};
  const valid = (id: unknown): id is NavigationId => navigationItems.some(item => item.id === id);
  const order = [...new Set((Array.isArray(saved.order) ? saved.order : []).filter(valid))];
  for (const item of navigationItems) if (!order.includes(item.id)) order.push(item.id);
  const hidden = [...new Set((Array.isArray(saved.hidden) ? saved.hidden : []).filter(valid))].filter(id => id !== "library");
  return { order, hidden };
}
export function moveNavigationItem(value: unknown, id: NavigationId, direction: -1 | 1): NavigationPreferences {
  const preferences = parseNavigationPreferences(value);
  const from = preferences.order.indexOf(id), to = from + direction;
  if (from < 0 || to < 0 || to >= preferences.order.length) return preferences;
  [preferences.order[from], preferences.order[to]] = [preferences.order[to], preferences.order[from]];
  return preferences;
}
export function visibleNavigationItems(value: unknown) {
  const preferences = parseNavigationPreferences(value);
  return preferences.order.filter(id => !preferences.hidden.includes(id)).map(id => navigationItems.find(item => item.id === id)!);
}
