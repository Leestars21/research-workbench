import { type ReactNode } from "react";
import { Icon, type IconName } from "../../shared/ui";
import type { Tone } from "./detail-model";

/** A short state label. The text always says what the colour means. */
export function Badge({
  tone = "muted",
  title,
  children,
}: {
  tone?: Tone | "accent" | "danger";
  title?: string;
  children: ReactNode;
}) {
  return (
    <span className="lit-badge" data-tone={tone} title={title}>
      {children}
    </span>
  );
}

/** A state the reader has to know about: cached data, a missing preference, a failure. */
export function Banner({
  tone,
  icon,
  alert,
  children,
}: {
  tone: Tone | "danger";
  icon?: IconName;
  /** Announced immediately by assistive technology; otherwise it is a plain note. */
  alert?: boolean;
  children: ReactNode;
}) {
  return (
    <div
      className="lit-banner"
      data-tone={tone}
      role={alert ? "alert" : "note"}
    >
      <Icon
        name={
          icon ||
          (tone === "ok" ? "check" : tone === "muted" ? "info" : "warning")
        }
        size={15}
      />
      <div>{children}</div>
    </div>
  );
}

/** A directly visible section inside the selected paper workspace page. */
export function Section({
  anchor,
  title,
  count,
  actions,
  headingHidden = false,
  children,
}: {
  /** Element id the section navigation scrolls to. */
  anchor: string;
  title: string;
  /** Shown next to the title, e.g. "3 个". */
  count?: string;
  /** Controls on the right of the heading; they stay visible while the block is folded. */
  actions?: ReactNode;
  headingHidden?: boolean;
  /** Kept for existing callers; selected workspace pages are always expanded. */
  expandToken?: number;
  children: ReactNode;
}) {
  return (
    <section
      className="lit-section"
      id={anchor}
      aria-labelledby={anchor + "-title"}
    >
      <div className="lit-section-head">
        <h3 className={headingHidden ? "sr-only" : undefined} id={anchor + "-title"}>
          <span>{title}</span>
          {count && <small>{count}</small>}
        </h3>
        {actions && <div className="lit-section-actions">{actions}</div>}
      </div>
      <div className="lit-section-body">
        {children}
      </div>
    </section>
  );
}

/** Puts text on the clipboard; rejects with a readable reason when the system refuses. */
export async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    /* Older WebView builds only allow the selection-based copy below. */
  }
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.appendChild(area);
  area.select();
  const copied = document.execCommand("copy");
  area.remove();
  if (!copied) throw new Error("系统拒绝了剪贴板写入");
}
