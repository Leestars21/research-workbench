import { useId } from "react";
import { Button } from "../../shared/ui";
import "./inline-reading-thought.css";

export type InlineReadingThoughtProps = {
  value: string;
  onChange(value: string): void;
  onSave(): void;
  onCancel(): void;
  saving: boolean;
  error?: string;
};

export function InlineReadingThought(props: InlineReadingThoughtProps) {
  const id = useId();
  const canSave = !props.saving && Boolean(props.value.trim());
  const save = () => {
    if (canSave) props.onSave();
  };
  return (
    <form className="inline-reading-thought" onSubmit={(event) => {
      event.preventDefault();
      save();
    }} aria-label="记录本轮阅读想法" aria-busy={props.saving}>
      <label htmlFor={id}>我的想法</label>
      <textarea
        id={id}
        value={props.value}
        rows={3}
        autoFocus
        disabled={props.saving}
        placeholder="写下你的理解、存疑点或下一步要核对的内容…"
        aria-describedby={id + (props.error ? "-error" : "-hint")}
        onChange={(event) => props.onChange(event.target.value)}
        onKeyDown={(event) => {
          if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
            event.preventDefault();
            save();
          } else if (event.key === "Escape" && !props.saving) {
            event.preventDefault();
            props.onCancel();
          }
        }}
      />
      {props.error
        ? <p id={id + "-error"} className="inline-thought-error" role="alert">{props.error}</p>
        : <p id={id + "-hint"} className="inline-thought-hint">保存到本会话的人工补充 · Ctrl+Enter 保存</p>}
      <div className="inline-thought-actions">
        <Button small variant="primary" type="submit" disabled={!canSave}>
          {props.saving ? "正在保存…" : "保存到人工补充"}
        </Button>
        <Button small onClick={props.onCancel} disabled={props.saving}>收起</Button>
      </div>
    </form>
  );
}
