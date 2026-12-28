import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Dialog } from "../../shared/ui/index.tsx";
import { composerCompositionActive } from "./command-parser.ts";
import "./palette.css";

export type CommandPaletteItem = {
  id: string;
  label: string;
  description?: string;
  disabled?: boolean;
  reason?: string;
  action: () => void | Promise<void>;
};
export type CommandPaletteProps = {
  query: string;
  onQuery: (query: string) => void;
  items: CommandPaletteItem[];
  onClose: () => void;
  headerActions?: CommandPaletteItem[];
};

/** The host supplies registry/search results and actions; this view owns no command registry. */
export default function CommandPalette({ query, onQuery, items, onClose, headerActions = [] }: CommandPaletteProps) {
  const input = useRef<HTMLInputElement>(null), results = useRef<HTMLDivElement>(null);
  const composition = useRef({ active: false, endedAt: Number.NEGATIVE_INFINITY });
  const alive = useRef(true), executing = useRef(false);
  const all = [...headerActions, ...items], id = useId();
  const [selection, setSelection] = useState<{ query: string; id?: string }>({ query, id: all[0]?.id });
  const [error, setError] = useState<{ query: string; message: string }>(), [busy, setBusy] = useState(false);
  const index = selection.query === query ? Math.max(0, all.findIndex(item => item.id === selection.id)) : 0;
  const activeId = all[index]?.id;
  useEffect(() => {
    alive.current = true;
    const dialog = input.current?.closest(".ui-dialog");
    // Result rows use arrow selection; Tab stays between search and the close control.
    const tab = (event: Event) => {
      const key = event as KeyboardEvent;
      if (key.key !== "Tab") return;
      key.preventDefault(); key.stopPropagation();
      const close = dialog?.querySelector<HTMLButtonElement>(".ui-dialog-header button");
      if (document.activeElement === input.current || input.current?.disabled) close?.focus();
      else input.current?.focus();
    };
    dialog?.addEventListener("keydown", tab, true);
    // Dialog restores the previous focus; focus its search input after Dialog's initial control selection.
    const frame = requestAnimationFrame(() => input.current?.focus());
    return () => { alive.current = false; cancelAnimationFrame(frame); dialog?.removeEventListener("keydown", tab, true); };
  }, []);
  useLayoutEffect(() => {
    const list = results.current, option = list?.querySelector<HTMLElement>(`[data-palette-index="${index}"]`);
    if (!list || !option) return;
    if (option.offsetTop < list.scrollTop) list.scrollTop = option.offsetTop;
    else if (option.offsetTop + option.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = option.offsetTop + option.offsetHeight - list.clientHeight;
  }, [activeId, index, query]);
  function select(next: number) { if (all[next]) setSelection({ query, id: all[next].id }); }
  async function execute(item: CommandPaletteItem) {
    if (executing.current || composition.current.active) return;
    if (item.disabled) { setError({ query, message: item.reason || "当前条件下不可用。" }); input.current?.focus(); return; }
    executing.current = true; setBusy(true); setError(undefined);
    try {
      await item.action();
      if (alive.current) onClose();
    } catch (problem) {
      if (alive.current) { setError({ query, message: problem instanceof Error ? problem.message : String(problem) }); input.current?.focus(); }
    } finally { executing.current = false; if (alive.current) setBusy(false); }
  }
  return <Dialog title="搜索与命令" onClose={onClose}>
    <div className="rwb-command-palette" onKeyDownCapture={event => {
      const key = { key: event.key, shiftKey: event.shiftKey, altKey: event.altKey, metaKey: event.metaKey, isComposing: event.nativeEvent.isComposing, keyCode: event.nativeEvent.keyCode };
      if (composerCompositionActive(key, composition.current, performance.now())) { event.stopPropagation(); return; }
      if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); onClose(); return; }
      if (event.target !== input.current || event.shiftKey || event.altKey || event.metaKey || event.ctrlKey) return;
      if (["ArrowUp", "ArrowDown", "Home", "End", "Enter"].includes(event.key)) {
        event.preventDefault(); event.stopPropagation();
        if (!all.length || busy) return;
        if (event.key === "Enter") { void execute(all[index]); return; }
        select(event.key === "Home" ? 0 : event.key === "End" ? all.length - 1 : (index + (event.key === "ArrowUp" ? -1 : 1) + all.length) % all.length);
      }
    }}>
      <input ref={input} aria-label="搜索论文、项目、笔记或命令" role="combobox" aria-autocomplete="list" aria-expanded={Boolean(all.length)} aria-controls={`${id}-results`} aria-activedescendant={activeId ? `${id}-${index}` : undefined}
        placeholder="搜索论文、项目、笔记或命令…" value={query} disabled={busy}
        onChange={event => { setError(undefined); onQuery(event.target.value); }}
        onCompositionStart={() => { composition.current.active = true; }}
        onCompositionEnd={() => { composition.current = { active: false, endedAt: performance.now() }; }} />
      <div ref={results} className="rwb-palette-results" id={`${id}-results`} role="listbox" aria-label="搜索与命令结果" aria-busy={busy}>
        {all.map((item, at) => <button type="button" key={item.id} role="option" id={`${id}-${at}`} data-palette-index={at} aria-selected={at === index} aria-disabled={item.disabled || busy || undefined} tabIndex={-1}
          className="rwb-palette-item" onPointerDown={event => event.preventDefault()} onMouseEnter={() => select(at)} onClick={() => void execute(item)}>
          <strong>{item.label}</strong>{item.description && <span>{item.description}</span>}{item.disabled && <small>{item.reason || "当前条件下不可用。"}</small>}
        </button>)}
        {!all.length && <p className="rwb-palette-empty">没有匹配项</p>}
      </div>
      {error?.query === query && <p className="rwb-palette-error" role="alert">{error.message}</p>}
      <div className="rwb-palette-footer" role={busy ? "status" : undefined}>{busy ? "正在执行所选操作…" : "↑ ↓ 选择 · Enter 执行 · Esc 关闭"}</div>
    </div>
  </Dialog>;
}
