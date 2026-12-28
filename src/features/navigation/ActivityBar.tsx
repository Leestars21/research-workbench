import { Icon, Tooltip, type IconName } from "../../shared/ui";
import { visibleNavigationItems } from "./navigation-preferences";

export type ActivityBarProps = {
  active: string;
  preferences?: unknown;
  onSelect: (id: string) => void;
  onSettings: () => void;
  onHelp: () => void;
  onDiagnostics: () => void;
  taskActivity?: { runningCount: number; unreadCount: number };
  onRefreshLibrary?: () => void;
  onTrash?: () => void;
  libraryRefreshing?: boolean;
};

export default function ActivityBar({
  active,
  preferences,
  onSelect,
  onSettings,
  taskActivity,
  onRefreshLibrary,
  onTrash,
  libraryRefreshing,
}: ActivityBarProps) {
  function action(id: string, label: string, icon: IconName, run: () => void) {
    const running = id === "tasks" ? taskActivity?.runningCount || 0 : 0;
    const unread = id === "tasks" ? taskActivity?.unreadCount || 0 : 0;
    const description = [label, running ? `${running} 项进行中` : "", unread ? `${unread} 项待查看` : ""].filter(Boolean).join(" · ");
    return (
      <Tooltip label={description} key={id}>
        <button
          type="button"
          className={`activity-item${active === id ? " selected" : ""}`}
          aria-label={description}
          aria-current={active === id ? "page" : undefined}
          onClick={run}
        >
          <Icon name={icon} size={21} />
          {(running > 0 || unread > 0) && <span className={`activity-task-badge${running ? " running" : ""}`} aria-hidden="true">{running > 0 ? running > 9 ? "9+" : running : ""}</span>}
        </button>
      </Tooltip>
    );
  }
  return (
    <aside className="activity-bar" aria-label="全局功能">
      <nav className="activity-main" aria-label="科研工作区">
        {visibleNavigationItems(preferences).map((item) =>
          action(item.id, item.label, item.icon, () => onSelect(item.id)),
        )}
      </nav>
      <nav className="activity-bottom" aria-label="设置与帮助">
        {onTrash && action("trash", "回收站", "trash", onTrash)}
        {onRefreshLibrary && <Tooltip label={libraryRefreshing ? "正在刷新文献库…" : "刷新文献库"}>
          <button type="button" className="activity-item" aria-label="刷新文献库" disabled={libraryRefreshing} onClick={onRefreshLibrary}>
            <Icon name="refresh" size={21} />
          </button>
        </Tooltip>}
        {action("settings", "设置", "settings", onSettings)}
      </nav>
    </aside>
  );
}
