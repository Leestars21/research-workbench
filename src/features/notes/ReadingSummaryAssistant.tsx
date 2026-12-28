import { Button } from "../../shared/ui";
import {
  editReadingSummary,
  ensureReadingSummary,
  readReadingSummary,
} from "./reading-summary";

export type ReadingSummaryAssistantProps = {
  value: string;
  onChange(value: string): void;
  disabled?: boolean;
};

export function ReadingSummaryAssistant(props: ReadingSummaryAssistantProps) {
  const summary = readReadingSummary(props.value);
  const missing = summary.sections.filter((section) => !section.present);
  return (
    <details className="managed-note-summary-assistant">
      <summary>阅读小结</summary>
      <p className="muted">在人工补充中整理结论、判断和待办，沿用当前笔记的本地保存。</p>
      {summary.unclosedFence && <p className="managed-note-error" role="status">
        人工正文有未闭合的代码块，请先在下方正文中补齐，再整理小结。
      </p>}
      <Button
        small
        disabled={props.disabled || summary.unclosedFence || !missing.length}
        onClick={() => props.onChange(ensureReadingSummary(props.value))}
      >
        {missing.length ? "补齐小结标题" : "小结标题已齐全"}
      </Button>
      <div className="managed-note-summary-fields">
        {summary.sections.map((section) => (
          <label key={section.key}>
            <span>{section.title}</span>
            <textarea
              aria-label={"阅读小结：" + section.title}
              value={section.content}
              rows={2}
              disabled={props.disabled || summary.unclosedFence || section.ambiguous}
              placeholder="写下自己的理解…"
              onChange={(event) => props.onChange(
                editReadingSummary(props.value, section.key, event.target.value),
              )}
            />
            {section.ambiguous && <span className="managed-note-summary-warning">
              已有同名小节，请在人工补充正文中整理。
            </span>}
          </label>
        ))}
      </div>
    </details>
  );
}
