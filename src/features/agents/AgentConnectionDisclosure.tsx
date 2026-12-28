import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import "./agent-shell.css";

/** Connection settings stay beside the send action and never resize the conversation. */
export default function AgentConnectionDisclosure({ children, closeKey, model, agentName = "Codex", effort = "未确认", ready, busy, statusText, statusTone }: {
  children: ReactNode;
  closeKey: string;
  model: string;
  agentName?: string;
  effort?: string;
  ready: boolean;
  busy: boolean;
  statusText?: string;
  statusTone?: string;
}) {
  const disclosure = useRef<HTMLDetailsElement>(null);
  const [open, setOpen] = useState(false);
  const [availableHeight, setAvailableHeight] = useState<number>();
  const close = (focus = false) => {
    if (!disclosure.current) return;
    disclosure.current.open = false;
    setOpen(false);
    if (focus) disclosure.current.querySelector<HTMLElement>("summary")?.focus();
  };
  useEffect(() => { close(); }, [closeKey]);
  useLayoutEffect(() => {
    if (!open || !disclosure.current) return;
    const composer = disclosure.current.closest<HTMLElement>(".agent-composer");
    const panel = disclosure.current.closest<HTMLElement>(".agent-panel");
    if (!composer || !panel) return;
    const update = () => {
      const height = Math.min(430, Math.max(64, Math.floor(composer.getBoundingClientRect().top - panel.getBoundingClientRect().top - 12)));
      setAvailableHeight(previous => previous === height ? previous : height);
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(composer);
    observer.observe(panel);
    window.addEventListener("resize", update);
    return () => { observer.disconnect(); window.removeEventListener("resize", update); };
  }, [open]);
  useEffect(() => {
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !disclosure.current?.contains(event.target)) close();
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, []);
  return <details className="agent-configuration" ref={disclosure} onToggle={event => setOpen(event.currentTarget.open)} onKeyDown={event => {
    if (event.key !== "Escape" || !disclosure.current?.open) return;
    event.preventDefault(); event.stopPropagation(); close(true);
  }}>
    <summary title={`${statusText || (busy ? "正在处理" : ready ? "可以提问" : "尚未连接")} · 当前任务模型：${model || "CLI 未报告"} · 思考程度：${effort}`}>
      <span className="agent-connection-dot" data-state={busy ? "busy" : ready ? "ready" : "warning"} />
      <span>{agentName} · {model || "模型未确认"} · {effort}</span>
    </summary>
    {open && <div className="agent-configuration-popover" role="region" aria-label="Agent 快捷设置" style={{ maxHeight: availableHeight }}>
      <div className="agent-configuration-heading"><strong>Agent 快捷设置</strong><button type="button" aria-label="关闭 Agent 快捷设置" onClick={() => close(true)}>×</button></div>
      {children}
    </div>}
  </details>;
}
