import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

/** Keep specialised tools mounted while their controls float above the input. */
export default function AgentComposerMenu({ label, title = label, closeKey, children, disabled = false }: {
  label: string; title?: string; closeKey: string; children: ReactNode; disabled?: boolean;
}) {
  const element = useRef<HTMLDetailsElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [height, setHeight] = useState(400);
  const close = (focus = false) => {
    if (!element.current) return;
    element.current.open = false;
    if (focus) element.current.querySelector<HTMLElement>("summary")?.focus();
  };
  useEffect(() => { close(); }, [closeKey]);
  useEffect(() => {
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !element.current?.contains(event.target)) close();
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, []);
  useLayoutEffect(() => {
    if (!expanded || !element.current) return;
    const composer = element.current.closest<HTMLElement>(".agent-composer");
    if (!composer) return;
    const update = () => setHeight(Math.max(80, Math.min(560, composer.getBoundingClientRect().top - 68)));
    update();
    const observer = new ResizeObserver(update);
    observer.observe(composer);
    window.addEventListener("resize", update);
    return () => { observer.disconnect(); window.removeEventListener("resize", update); };
  }, [expanded]);
  return <details className="agent-composer-menu" ref={element} onToggle={event => setExpanded(event.currentTarget.open)} onKeyDown={event => {
    if (event.key !== "Escape" || !element.current?.open) return;
    event.preventDefault(); event.stopPropagation(); close(true);
  }}>
    <summary title={title} aria-disabled={disabled || undefined} onClick={event => { if (disabled) event.preventDefault(); }}>{label}</summary>
    <div className="agent-tool-popover" role="region" aria-label={title} style={{ maxHeight: height }}>
      <div className="agent-tool-heading"><strong>{title}</strong><button type="button" aria-label={`关闭${title}`} onClick={() => close(true)}>×</button></div>
      {children}
    </div>
  </details>;
}
