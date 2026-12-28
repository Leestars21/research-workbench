import { useState, type InputHTMLAttributes, type ReactNode } from "react";
import { Button, ContextMenu, Icon, type IconName, type MenuAction } from "./index";

/** Reuses the keyboard and dismissal behavior of the application menu. */
export function ActionMenu({ label, icon = "more", actions, disabled = false, primary = false, iconOnly = false }: {
  label: string; icon?: IconName; actions: MenuAction[]; disabled?: boolean; primary?: boolean; iconOnly?: boolean;
}) {
  const [position, setPosition] = useState<{ x: number; y: number }>();
  return <>
    <Button variant={primary ? "primary" : "ghost"} className={iconOnly ? "wb-action-menu icon-button" : "wb-action-menu"}
      aria-label={label} title={label} aria-haspopup="menu" aria-expanded={Boolean(position)} disabled={disabled}
      onClick={event => { const rect = event.currentTarget.getBoundingClientRect(); setPosition({ x: rect.left, y: rect.bottom + 4 }); }}>
      <Icon name={icon} size={16} />{!iconOnly && <span>{label}</span>}
    </Button>
    {position && <ContextMenu {...position} actions={actions} onClose={() => setPosition(undefined)} />}
  </>;
}

export function ToggleRow({ label, children, className = "", ...props }: Omit<InputHTMLAttributes<HTMLInputElement>, "type"> & { label: string; children?: ReactNode }) {
  return <label className={`wb-toggle-row ${className}`}>
    <span className="wb-toggle-label">{label}{children}</span>
    <span className="wb-switch"><input {...props} type="checkbox" role="switch" aria-label={props["aria-label"] || label} /><span aria-hidden="true" /></span>
  </label>;
}

export function StatusSummary({ items }: { items: { id: string; label: string; count: number; tone?: string }[] }) {
  return <dl className="wb-status-summary" aria-label="连接状态概览">{items.map(item => <div key={item.id} data-tone={item.tone}>
    <dt>{item.label}</dt><dd>{item.count}</dd>
  </div>)}</dl>;
}
