import { cloneElement, useId, type ReactElement, type ReactNode } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorText } from "../../shared/api";
import { Button, Dialog, Icon, type IconName } from "../../shared/ui";
import type { Tone } from "./provider-model";

const toneIcons: Record<Tone, IconName> = {
  success: "check",
  warning: "warning",
  error: "close",
  idle: "info",
};

/** A state in words, with an icon and a colour that repeat what the words say. */
export function StatusBadge({ tone, label }: { tone: Tone; label: string }) {
  return (
    <span className="settings-badge" data-tone={tone}>
      <Icon name={toneIcons[tone]} size={13} />
      {label}
    </span>
  );
}

/**
 * A labelled control with an optional hint and error. The label names the control and
 * nothing else: hint and error are attached as its description, so that a screen reader
 * announces the name first and the explanation after it.
 */
export function Field({
  label,
  hint,
  error,
  children,
}: {
  label: string;
  hint?: ReactNode;
  error?: string;
  children: ReactElement<{
    id?: string;
    "aria-describedby"?: string;
    "aria-invalid"?: boolean;
  }>;
}) {
  const id = useId();
  const described =
    [hint ? `${id}-hint` : "", error ? `${id}-error` : ""]
      .filter(Boolean)
      .join(" ") || undefined;
  return (
    <div className="settings-field">
      <label htmlFor={id}>{label}</label>
      {cloneElement(children, {
        id,
        "aria-describedby": described,
        "aria-invalid": error ? true : undefined,
      })}
      {hint && <small id={`${id}-hint`}>{hint}</small>}
      {error && (
        <span className="field-error" id={`${id}-error`} role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

export function PathField({
  label,
  value,
  onChange,
  optional = false,
  placeholder,
  disabled = false,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  optional?: boolean;
  placeholder?: string;
  disabled?: boolean;
}) {
  const id = useId();
  return (
    <div className="settings-field">
      <label htmlFor={id}>{label}</label>
      <div className="path-field">
        <input
          id={id}
          value={value}
          disabled={disabled}
          placeholder={
            placeholder || (optional ? "留空使用工作区默认目录" : "选择文件夹")
          }
          onChange={(e) => onChange(e.target.value)}
        />
        <button
          type="button"
          disabled={disabled}
          aria-label={`选择文件夹：${label}`}
          onClick={() =>
            void open({
              directory: true,
              multiple: false,
              defaultPath: value || undefined,
            })
              .then((path) => {
                if (typeof path === "string") onChange(path);
              })
              .catch((failure) =>
                window.dispatchEvent(
                  new CustomEvent("workbench-error", {
                    detail: errorText(failure),
                  }),
                ),
              )
          }
        >
          选择文件夹
        </button>
      </div>
    </div>
  );
}

/** Asks before something that spends quota, changes an assignment or cannot be undone. */
export function ConfirmDialog({
  title,
  children,
  confirmLabel,
  danger = false,
  busy = false,
  confirmDisabled = false,
  onConfirm,
  onCancel,
}: {
  title: string;
  children: ReactNode;
  confirmLabel: string;
  danger?: boolean;
  busy?: boolean;
  /** The action cannot be taken right now; the dialog says why and can only be closed. */
  confirmDisabled?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  return (
    <Dialog title={title} onClose={onCancel}>
      <div className="settings-confirm">
        {children}
        <div className="toolbar">
          <Button onClick={onCancel} disabled={busy}>
            取消
          </Button>
          <Button
            variant={danger ? "danger" : "primary"}
            onClick={onConfirm}
            disabled={busy || confirmDisabled}
          >
            {confirmLabel}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

/** Label and value pairs; long values wrap and can be selected. */
export function FactList({
  rows,
}: {
  rows: { label: string; value: string; note?: string }[];
}) {
  if (!rows.length) return null;
  return (
    <dl className="settings-facts">
      {rows.map((row) => (
        <div key={row.label}>
          <dt>{row.label}</dt>
          <dd>
            {row.value}
            {row.note && <small>{row.note}</small>}
          </dd>
        </div>
      ))}
    </dl>
  );
}
