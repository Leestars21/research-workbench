import { useEffect, useId, useRef, useState, type ReactNode } from "react";

export default function AnswerDisclosure({ label, reveal, children }: {
  label: string; reveal?: { reference: string; at: number }; children: ReactNode;
}) {
  const [open, setOpen] = useState(Boolean(reveal));
  const trigger = useRef<HTMLButtonElement>(null);
  const id = useId();
  useEffect(() => { if (reveal) setOpen(true); }, [reveal]);
  function escape(event: React.KeyboardEvent) {
    if (!open || event.key !== "Escape" || event.defaultPrevented) return;
    event.preventDefault();
    event.stopPropagation();
    setOpen(false);
    trigger.current?.focus();
  }
  return <>
    <button ref={trigger} type="button" className="answer-toggle" aria-expanded={open}
      aria-controls={id} onClick={() => setOpen(value => !value)} onKeyDown={escape}>
      {label}<span aria-hidden="true">{open ? "▴" : "▾"}</span>
    </button>
    <div id={id} hidden={!open} className="answer-disclosure" onKeyDown={escape}>{open && children}</div>
  </>;
}
