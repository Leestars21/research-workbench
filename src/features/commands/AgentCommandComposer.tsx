import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { shouldSendQuestion } from "../agents/composer-keyboard.ts";
import { composerCompositionActive, commandKeyIntent, parseCommandInput, parseSlashToken, type SlashToken } from "./command-parser.ts";
import { commandCategoryLabels, createCommandInvocation, filterCommands, prepareCommandPlan, type CommandContext, type CommandDefinition, type CommandInvocation, type CommandPlan } from "./command-registry.ts";
import "./commands.css";

export type AgentCommandComposerProps = {
  value: string; onChange: (value: string) => void; commands: CommandDefinition[]; context: CommandContext;
  onPrepare: (plan: CommandPlan, invocation: CommandInvocation, remainingText: string, command: CommandDefinition) => void | string | Promise<void | string>;
  usage?: unknown; disabled?: boolean; canSend: boolean; onSend: () => void; onEscape?: () => void;
  prepareRequest?: number;
  placeholder?: string; rows?: number; inputRef?: RefObject<HTMLTextAreaElement | null>;
};
/** Emits preparation plans. The host alone owns model dispatch and persisted task state. */
export default function AgentCommandComposer({ value, onChange, commands, context, onPrepare, usage, disabled = false, canSend, onSend, onEscape, prepareRequest, placeholder = "描述研究任务，输入 / 选择命令…", rows = 3, inputRef }: AgentCommandComposerProps) {
  const input = useRef<HTMLTextAreaElement | null>(null), menu = useRef<HTMLDivElement>(null);
  const composition = useRef({ active: false, endedAt: Number.NEGATIVE_INFINITY });
  const alive = useRef(true), preparing = useRef(false), latestValue = useRef(value); latestValue.current = value;
  const previousPrepareRequest = useRef(prepareRequest), prepareRequestedInput = useRef<() => void>(() => {});
  const [composing, setComposing] = useState(false), [caret, setCaret] = useState(value.length), [selectionEnd, setSelectionEnd] = useState(value.length);
  const [closed, setClosed] = useState(false), [selected, setSelected] = useState(0), [error, setError, errorOrigin] = useFeedbackState(), [busy, setBusy] = useState(false), [height, setHeight] = useState(320);
  const [menuBelow, setMenuBelow] = useState(false);
  const [parameterCommand, setParameterCommand] = useState<{ command: CommandDefinition; token: SlashToken }>();
  const [parameterValues, setParameterValues] = useState<Record<string, string>>({});
  const id = useId();
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const token = parseSlashToken(value, caret, selectionEnd, composing);
  const hits = token && !closed ? filterCommands(commands, token.query, context, usage) : [];
  const open = Boolean(hits.length && !parameterCommand && !disabled);
  const index = Math.min(selected, Math.max(0, hits.length - 1));
  useEffect(() => { setSelected(0); }, [token?.query]);
  useLayoutEffect(() => {
    if (!open || !input.current) return;
    const anchor = input.current.parentElement!;
    const resize = () => {
      const bounds = anchor.getBoundingClientRect(), above = Math.max(0, bounds.top - 12), below = Math.max(0, window.innerHeight - bounds.bottom - 12);
      const placeBelow = above < 160 && below > above;
      setMenuBelow(placeBelow); setHeight(Math.min(420, placeBelow ? below : above));
    };
    resize(); window.addEventListener("resize", resize);
    window.addEventListener("scroll", resize, true);
    const observer = new ResizeObserver(resize); observer.observe(anchor);
    return () => { window.removeEventListener("resize", resize); window.removeEventListener("scroll", resize, true); observer.disconnect(); };
  }, [open]);
  useEffect(() => { menu.current?.querySelector<HTMLElement>(`[data-command-index="${index}"]`)?.scrollIntoView({ block: "nearest" }); }, [index, open]);
  useEffect(() => {
    const outside = (event: PointerEvent) => { if (event.target instanceof Node && !input.current?.parentElement?.contains(event.target)) setClosed(true); };
    document.addEventListener("pointerdown", outside); return () => document.removeEventListener("pointerdown", outside);
  }, []);
  function focus(caretPosition?: number) {
    requestAnimationFrame(() => {
      // Preparation can open a dialog before its asynchronous bookkeeping finishes.
      if (document.querySelector('[aria-modal="true"]')) return;
      input.current?.focus();
      if (caretPosition !== undefined) input.current?.setSelectionRange(caretPosition, caretPosition);
    });
  }
  function updateParameter(parameterId: string, parameterValue: string) {
    setParameterValues(current => ({ ...current, [parameterId]: parameterValue })); setError("");
  }
  async function prepare(command: CommandDefinition, selectedToken: SlashToken, parameters?: Record<string, string>) {
    if (disabled || preparing.current || composerCompositionActive({ key: "Enter" }, composition.current, performance.now())) return;
    if (command.parameters.length && !parameters) {
      setParameterCommand({ command, token: selectedToken });
      setParameterValues(Object.fromEntries(command.parameters.map(parameter => [parameter.id, parameter.defaultValue || ""]))); focus(); return;
    }
    const original = latestValue.current;
    const argumentsText = original.slice(selectedToken.end).replace(/^\s+/, "");
    const remaining = original.slice(0, selectedToken.start) + original.slice(selectedToken.end).replace(/^[\t ]+/, "");
    preparing.current = true; setBusy(true); setError("");
    try {
      const current = commands.find(item => item.id === command.id);
      if (!current || JSON.stringify(current.source) !== JSON.stringify(command.source)) throw Error("命令定义已变化，请重新选择。");
      const plan = prepareCommandPlan(current, context, { arguments: argumentsText, parameters });
      const invocation = createCommandInvocation(current, plan, context, crypto.randomUUID(), new Date().toISOString());
      const preparedDraft = await onPrepare(plan, invocation, remaining, current);
      if (!alive.current) return;
      // A late preparation may not overwrite text entered while the host was reading evidence.
      if (latestValue.current === original) { const next = typeof preparedDraft === "string" ? preparedDraft : remaining; onChange(next); setCaret(next.length); setSelectionEnd(next.length); }
      setClosed(true); setParameterCommand(undefined); focus();
    } catch (problem) { if (alive.current) { setError(problem instanceof Error ? problem.message : String(problem)); focus(); } }
    finally { preparing.current = false; if (alive.current) setBusy(false); }
  }
  prepareRequestedInput.current = () => {
    const current = parseCommandInput(latestValue.current, commands);
    if (!current) return;
    const sameParameterCommand = parameterCommand?.command.id === current.command.id &&
      JSON.stringify(parameterCommand.command.source) === JSON.stringify(current.command.source);
    void prepare(current.command, current.token, sameParameterCommand ? parameterValues : undefined);
  };
  useEffect(() => {
    if (previousPrepareRequest.current === prepareRequest) return;
    previousPrepareRequest.current = prepareRequest;
    // A host button shares preparation and IME guards; ignored requests are never replayed.
    if (prepareRequest !== undefined) prepareRequestedInput.current();
  }, [prepareRequest]);
  return <div className="command-composer" data-preparing={busy || undefined}>
    {open && <div ref={menu} id={`${id}-menu`} className="slash-command-menu" data-placement={menuBelow ? "below" : "above"} role="listbox" aria-label="Agent 斜杠命令" style={{ maxHeight: height }}>
      {hits.map((hit, hitIndex) => <div key={hit.command.id}>
        {(hitIndex === 0 || hits[hitIndex - 1].command.category !== hit.command.category) && <div className="command-category">{commandCategoryLabels[hit.command.category]}</div>}
        <button type="button" role="option" id={`${id}-${hitIndex}`} data-command-index={hitIndex} aria-selected={hitIndex === index} aria-disabled={!hit.availability.available || undefined} className="command-option" title={hit.availability.available ? hit.description : hit.availability.reason}
          onPointerDown={event => event.preventDefault()} onMouseEnter={() => setSelected(hitIndex)} onClick={() => { if (token) void prepare(hit.command, token); }}>
          <span className="command-name">/{hit.command.name}</span><span className="command-description">{hit.label}</span>
          {!hit.availability.available && <small>{hit.availability.reason}</small>}
        </button>
      </div>)}
      <div className="command-menu-hint">↑ ↓ 选择 · Enter 准备 · Esc 关闭</div>
    </div>}
    {parameterCommand && <div className="command-parameters" role="region" aria-label={`/${parameterCommand.command.name} 参数`} onKeyDown={event => {
      if (event.key === "Escape" && !event.defaultPrevented) { event.preventDefault(); event.stopPropagation(); setParameterCommand(undefined); setClosed(true); focus(); }
    }}>
      <strong>/{parameterCommand.command.name} · 任务参数</strong>
      {parameterCommand.command.parameters.map(parameter => <label key={parameter.id}>{parameter.name.zh}{parameter.required ? "（必填）" : ""}
        {parameter.type === "choice" ? <select value={parameterValues[parameter.id] || ""} onChange={event => updateParameter(parameter.id, event.target.value)}><option value="">请选择</option>{parameter.choices?.map(choice => <option key={choice.value} value={choice.value}>{choice.label}</option>)}</select> : <input value={parameterValues[parameter.id] || ""} onChange={event => updateParameter(parameter.id, event.target.value)} />}
      </label>)}
      <div className="toolbar"><button type="button" disabled={busy} onClick={() => void prepare(parameterCommand.command, parameterCommand.token, parameterValues)}>准备任务</button><button type="button" disabled={busy} onClick={() => { setParameterCommand(undefined); setClosed(true); focus(); }}>取消</button></div>
    </div>}
    <textarea ref={element => { input.current = element; if (inputRef) inputRef.current = element; }} aria-label="向 Agent 提问" value={value} rows={rows} placeholder={placeholder} disabled={disabled}
      aria-controls={open ? `${id}-menu` : undefined} aria-expanded={open} aria-activedescendant={open ? `${id}-${index}` : undefined}
      onSelect={event => { setCaret(event.currentTarget.selectionStart); setSelectionEnd(event.currentTarget.selectionEnd); }}
      onCompositionStart={() => { composition.current.active = true; setComposing(true); }}
      onCompositionEnd={() => { composition.current = { active: false, endedAt: performance.now() }; setComposing(false); }}
      onChange={event => { onChange(event.target.value); setCaret(event.target.selectionStart); setSelectionEnd(event.target.selectionEnd); setClosed(false); setError(""); setParameterCommand(undefined); }}
      onKeyDown={event => {
        const key = { key: event.key, shiftKey: event.shiftKey, altKey: event.altKey, metaKey: event.metaKey, isComposing: event.nativeEvent.isComposing, keyCode: event.nativeEvent.keyCode };
        if (composerCompositionActive(key, composition.current, performance.now())) return;
        const intent = commandKeyIntent(key, open);
        if (intent !== "none") {
          event.preventDefault(); event.stopPropagation();
          if (intent === "close") { setClosed(true); return; }
          if (intent === "previous" || intent === "next") { setSelected((index + (intent === "previous" ? -1 : 1) + hits.length) % hits.length); return; }
          if (token && hits[index]) void prepare(hits[index].command, token); return;
        }
        if (event.key === "Enter" && !event.shiftKey && !event.altKey && !event.metaKey) {
          const commandInput = parseCommandInput(value, commands);
          if (commandInput) { event.preventDefault(); event.stopPropagation(); prepareRequestedInput.current(); return; }
        }
        if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); if (parameterCommand) { setParameterCommand(undefined); setClosed(true); return; } onEscape?.(); return; }
        if (shouldSendQuestion(key, canSend)) { event.preventDefault(); onSend(); }
      }} />
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {busy && <p className="command-preparing" role="status">正在准备命令，正文已保留…</p>}
  </div>;
}

export function CommandHelpList({ commands, context }: { commands: CommandDefinition[]; context: CommandContext }) {
  return <div className="command-help-list">{filterCommands(commands, "", context).map(hit => <div key={hit.command.id}><strong>/{hit.command.name}</strong><span>{hit.description}</span>{!hit.availability.available && <small>{hit.availability.reason}</small>}</div>)}</div>;
}
