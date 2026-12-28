import type { ReactNode } from "react";
import { IconButton } from "../../shared/ui";

export default function ContextSidebar({
  title,
  subtitle,
  onClose,
  actions,
  children,
}: {
  title: string;
  subtitle?: string;
  onClose: () => void;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <aside className="context-sidebar" aria-label={`${title}侧栏`}>
      <div className="context-sidebar-heading">
        <div>
          <h2>{title}</h2>
          {subtitle && <p>{subtitle}</p>}
        </div>
        <div className="context-sidebar-actions">{actions}<IconButton label="收起上下文侧栏" icon="panel" onClick={onClose} /></div>
      </div>
      <div className="context-sidebar-content">{children}</div>
    </aside>
  );
}
