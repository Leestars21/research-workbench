import {
  cloneElement,
  useEffect,
  useId,
  useRef,
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type SelectHTMLAttributes,
  type ReactElement,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./Icon";
import { ActionFeedback } from "../ActionFeedback";
export { Icon, type IconName } from "./Icon";

export function Button({
  variant = "secondary",
  icon,
  small,
  className = "",
  children,
  type = "button",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  icon?: IconName;
  small?: boolean;
}) {
  return (
    <button
      type={type}
      className={`btn-${variant} ${small ? "btn-small" : ""} ${className}`}
      {...props}
    >
      {icon && <Icon name={icon} size={small ? 14 : 16} />}
      {children}
    </button>
  );
}

export function IconButton({
  label,
  icon,
  ...props
}: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children"> & {
  label: string;
  icon: IconName;
}) {
  return (
    <button
      type="button"
      {...props}
      className={`icon-button btn-ghost ${props.className || ""}`}
      title={label}
      aria-label={label}
    >
      <Icon name={icon} size={16} />
    </button>
  );
}

export function SearchBox({
  label,
  onClear,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & {
  label: string;
  onClear?: () => void;
}) {
  return (
    <div className="search-field">
      <Icon name="search" size={16} />
      <input type="search" {...props} aria-label={label} />
      {onClear && props.value && (
        <IconButton icon="close" label="清空搜索" onClick={onClear} />
      )}
    </div>
  );
}

export function Input({
  label,
  ...props
}: InputHTMLAttributes<HTMLInputElement> & { label: string }) {
  const id = useId();
  return (
    <label className="ui-field" htmlFor={props.id || id}>
      <span>{label}</span>
      <input {...props} id={props.id || id} />
    </label>
  );
}

export function Select({
  label,
  children,
  ...props
}: SelectHTMLAttributes<HTMLSelectElement> & { label: string }) {
  const id = useId();
  return (
    <label className="ui-field" htmlFor={props.id || id}>
      <span>{label}</span>
      <select {...props} id={props.id || id}>
        {children}
      </select>
    </label>
  );
}

export function EmptyState({
  title,
  description,
  icon = "file",
  action,
}: {
  title: string;
  description?: string;
  icon?: IconName;
  action?: ReactNode;
}) {
  return (
    <div className="empty-state">
      <div className="empty-icon">
        <Icon name={icon} size={22} />
      </div>
      <h3>{title}</h3>
      {description && <p>{description}</p>}
      {action}
    </div>
  );
}

export function ErrorState({
  title = "操作未完成",
  message,
  onRetry,
}: {
  title?: string;
  message: string;
  onRetry?: () => void;
}) {
  return (
    <div className="error-state" role="alert">
      <h3>
        <Icon name="warning" size={16} /> {title}
      </h3>
      <p>{message}</p>
      {onRetry && (
        <Button small icon="refresh" onClick={onRetry}>
          重试
        </Button>
      )}
    </div>
  );
}

export function StatusIndicator({
  status = "idle",
  label,
}: {
  status?: "idle" | "loading" | "success" | "warning" | "error";
  label: string;
}) {
  return (
    <span
      className="status-indicator"
      data-status={status}
      role={status === "loading" ? "status" : undefined}
    >
      <span className="status-dot" aria-hidden="true" />
      {label}
    </span>
  );
}

export function Progress({ label, value }: { label: string; value?: number }) {
  const percentage =
    value === undefined || !Number.isFinite(value)
      ? undefined
      : Math.min(100, Math.max(0, value));
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={percentage}
      className={`progress-track ${percentage === undefined ? "indeterminate" : ""}`}
    >
      <span
        style={
          percentage === undefined ? undefined : { width: `${percentage}%` }
        }
      />
    </div>
  );
}

export function Tooltip({
  label,
  children,
}: {
  label: string;
  children: ReactElement<{ "aria-describedby"?: string }>;
}) {
  const id = useId();
  return (
    <span className="tooltip-anchor">
      {cloneElement(children, {
        "aria-describedby": [children.props["aria-describedby"], id]
          .filter(Boolean)
          .join(" "),
      })}
      <span className="tooltip-text" id={id} role="tooltip">
        {label}
      </span>
    </span>
  );
}

export function Tabs({
  items,
  active,
  onChange,
  label,
}: {
  items: { id: string; label: string }[];
  active: string;
  onChange: (id: string) => void;
  label: string;
}) {
  const container = useRef<HTMLDivElement>(null);
  return (
    <div className="ui-tabs" role="tablist" aria-label={label} ref={container}>
      {items.map((item, index) => (
        <button
          key={item.id}
          type="button"
          role="tab"
          aria-selected={active === item.id}
          tabIndex={active === item.id ? 0 : -1}
          onClick={() => onChange(item.id)}
          onKeyDown={(event) => {
            if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key))
              return;
            event.preventDefault();
            const next =
              event.key === "Home"
                ? 0
                : event.key === "End"
                  ? items.length - 1
                  : (index +
                      (event.key === "ArrowRight" ? 1 : -1) +
                      items.length) %
                    items.length;
            onChange(items[next].id);
            container.current
              ?.querySelectorAll<HTMLButtonElement>("button")[next]?.focus();
          }}
        >
          {item.label}
        </button>
      ))}
    </div>
  );
}

export function Toast({
  message,
  onClose,
  duration = 3500,
}: {
  message: string;
  onClose: () => void;
  duration?: number;
}) {
  return <ActionFeedback message={message} kind={duration <= 0 ? "attention" : undefined} onDismiss={onClose} />;
}

export function Dialog({
  title,
  onClose,
  children,
  restoreFocusRef,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  restoreFocusRef?: { current: HTMLElement | null };
}) {
  const titleId = useId(),
    content = useRef<HTMLDivElement>(null),
    closeCallback = useRef(onClose);
  closeCallback.current = onClose;
  const selectOpen = useRef(false);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const dialog = content.current;
    if (!dialog) return;
    const controls = () =>
      Array.from(
        dialog.querySelectorAll<HTMLElement>(
          'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex="0"]',
        ),
      ).filter((element) => element.getClientRects().length > 0);
    (controls()[0] || dialog).focus();
    const pointer = (event: Event) => { if (event.target instanceof HTMLSelectElement) selectOpen.current = true; };
    const selected = (event: Event) => { if (event.target instanceof HTMLSelectElement) selectOpen.current = false; };
    const released = (event: KeyboardEvent) => { if (event.key === "Escape") selectOpen.current = false; };
    function key(event: KeyboardEvent) {
      if (event.target instanceof HTMLSelectElement && (event.key === " " || event.altKey && event.key === "ArrowDown")) selectOpen.current = true;
      if (event.key !== "Tab") return;
      const elements = controls(),
        first = elements[0],
        last = elements.at(-1);
      if (!first || !last) {
        event.preventDefault();
        dialog?.focus();
        return;
      }
      if (
        event.shiftKey &&
        (document.activeElement === first || document.activeElement === dialog)
      ) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
    dialog.addEventListener("keydown", key);
    dialog.addEventListener("keyup", released);
    dialog.addEventListener("pointerdown", pointer);
    dialog.addEventListener("change", selected);
    dialog.addEventListener("focusout", selected);
    return () => {
      dialog.removeEventListener("keydown", key);
      dialog.removeEventListener("keyup", released);
      dialog.removeEventListener("pointerdown", pointer);
      dialog.removeEventListener("change", selected);
      dialog.removeEventListener("focusout", selected);
      (restoreFocusRef?.current || previous)?.focus();
    };
  }, []);
  return createPortal(
    <div
      className="modal"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={content}
        className="ui-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={event => {
          if (event.key !== "Escape" || event.defaultPrevented || [...document.querySelectorAll('[role="dialog"][aria-modal="true"]')].at(-1) !== content.current) return;
          event.stopPropagation();
          if (selectOpen.current) { selectOpen.current = false; return; }
          event.preventDefault(); closeCallback.current();
        }}
      >
        <div className="ui-dialog-header">
          <h3 id={titleId}>{title}</h3>
          <IconButton label="关闭对话框" icon="close" onClick={onClose} />
        </div>
        <div className="ui-dialog-content">{children}</div>
      </div>
    </div>,
    document.body,
  );
}

export type MenuAction = {
  id: string;
  label: string;
  icon?: IconName;
  disabled?: boolean;
  run: () => void;
};
export function ContextMenu({
  x,
  y,
  actions,
  onClose,
}: {
  x: number;
  y: number;
  actions: MenuAction[];
  onClose: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null),
    closeCallback = useRef(onClose);
  closeCallback.current = onClose;
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    menu.current
      ?.querySelector<HTMLButtonElement>("button:not(:disabled)")
      ?.focus();
    function outside(event: PointerEvent) {
      if (!menu.current?.contains(event.target as Node))
        closeCallback.current();
    }
    document.addEventListener("pointerdown", outside);
    return () => {
      document.removeEventListener("pointerdown", outside);
      previous?.focus();
    };
  }, []);
  return createPortal(
    <div
      className="ui-menu"
      role="menu"
      ref={menu}
      style={{
        left: Math.max(8, Math.min(x, window.innerWidth - 228)),
        top: Math.max(
          8,
          Math.min(y, window.innerHeight - actions.length * 33 - 18),
        ),
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" || event.key === "Tab") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
          return;
        }
        if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key))
          return;
        event.preventDefault();
        const elements = Array.from(
          menu.current?.querySelectorAll<HTMLButtonElement>(
            "button:not(:disabled)",
          ) || [],
        );
        if (!elements.length) return;
        const index = elements.indexOf(
          document.activeElement as HTMLButtonElement,
        );
        const next =
          event.key === "Home"
            ? 0
            : event.key === "End"
              ? elements.length - 1
              : (index +
                  (event.key === "ArrowDown" ? 1 : -1) +
                  elements.length) %
                elements.length;
        elements[next].focus();
      }}
    >
      {actions.map((action) => (
        <button
          key={action.id}
          type="button"
          role="menuitem"
          disabled={action.disabled}
          onClick={() => {
            onClose();
            action.run();
          }}
        >
          {action.icon && <Icon name={action.icon} size={15} />}
          {action.label}
        </button>
      ))}
    </div>,
    document.body,
  );
}
