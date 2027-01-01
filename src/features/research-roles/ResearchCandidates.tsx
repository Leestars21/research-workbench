import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Row } from "../../shared/api";
import { Button } from "../../shared/ui";
import { candidateFacts, filterRoleCandidates, inventoryProof } from "./candidate-view";

export default function ResearchCandidates({ run, busy, actions, onDecision, onProject, onOpen }: {
  run: Row; busy: boolean; actions: (paper: Row) => ReactNode; onDecision: (paper: Row, action: string) => void; onProject: (paper: Row) => void; onOpen: (paper: Row) => void;
}) {
  const [filter, setFilter] = useState("new"), [query, setQuery] = useState(""), [selected, setSelected] = useState("");
  const list = useRef<HTMLDivElement>(null), scroll = useRef(new Map<string, number>());
  const navigation = useRef(0);
  const runIdentity = useRef(run.runId);runIdentity.current = run.runId;
  const [clock, setClock] = useState(Date.now);
  useEffect(() => { const timer = setInterval(() => setClock(Date.now()), 30000);return () => clearInterval(timer); }, []);
  const proof = inventoryProof(run, clock), activeFilter = filter === "new" && !proof.verified ? "all" : filter;
  useEffect(() => { setClock(Date.now()); }, [run.librarySnapshot?.checkedAt, run.libraryAudit?.finalVersionCheck?.checkedAt]);
  const items = filterRoleCandidates(run.items || [], activeFilter, query, proof.verified);
  const paper = items.find(p => p.id === selected) || items[0];
  const key = JSON.stringify([run.runId, activeFilter, query]);
  useEffect(() => { navigation.current++;setSelected(""); setQuery(""); setFilter("new"); scroll.current.clear();if (list.current) list.current.scrollTop = 0; }, [run.runId]);
  useEffect(() => { navigation.current++;if (list.current) list.current.scrollTop = scroll.current.get(key) || 0; }, [key]);
  function changeFilter(value: string, text = false) { navigation.current++;if (list.current) scroll.current.set(key, list.current.scrollTop);if (text) setQuery(value);else setFilter(value); }
  function move(event: React.KeyboardEvent) {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    if (runIdentity.current !== run.runId || list.current !== event.currentTarget) return;
    const button = event.target instanceof Element
      ? event.target.closest<HTMLButtonElement>("button[data-candidate-id]") : null;
    const focusedId = button?.parentElement === event.currentTarget ? button.dataset.candidateId : undefined;
    const focusedIndex = focusedId ? items.findIndex(p => p.id === focusedId) : -1;
    const index = focusedIndex >= 0 ? focusedIndex : items.findIndex(p => p.id === paper?.id);
    const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : Math.max(0, Math.min(items.length - 1, index + (event.key === "ArrowDown" ? 1 : -1)));
    const target = items[next];if (!target) return;setSelected(target.id);
    const ticket = ++navigation.current, owner = run.runId;
    requestAnimationFrame(() => { if (ticket !== navigation.current || owner !== runIdentity.current) return;const button = Array.from(list.current?.querySelectorAll<HTMLButtonElement>("button[data-candidate-id]") || []).find(node => node.dataset.candidateId === target.id);button?.focus({ preventScroll: true });button?.scrollIntoView({ block: "nearest" }); });
  }
  return <section className="research-candidates" aria-label="候选筛选与阅读">
    <div className="toolbar"><input aria-label="筛选候选" placeholder="筛选题名、期刊或理由" value={query} onChange={e => changeFilter(e.target.value, true)} />
      <select aria-label="候选范围" value={activeFilter} onChange={e => changeFilter(e.target.value)}><option value="new" disabled={!proof.verified}>本轮新推荐</option><option value="all">全部候选</option><option value="keep">人工保留</option><option value="library">已收录</option><option value="pending">待确认</option><option value="excluded">忽略与排除</option></select><span>{items.length} 条</span></div>
    {!proof.verified && <p role="status">库存未完成新鲜核验；保留全部候选与人工决定，暂不显示已完成查重的新推荐。</p>}
    <div className="research-candidate-layout">
      <div ref={list} className="research-candidate-list" aria-label="候选列表" onKeyDown={move} onScroll={e => scroll.current.set(key, e.currentTarget.scrollTop)}>
        {items.map(item => <button key={item.id} data-candidate-id={item.id} aria-pressed={paper?.id === item.id} onClick={() => setSelected(item.id)}><strong>{item.title}</strong><span>{item.year || "年份未确认"} · {item.venue || "期刊未确认"} · {candidateFacts(item, proof.verified).join("、")}</span><span>{item.screeningReason || "相关理由待核对"}</span></button>)}
        {!items.length && <p>此范围没有候选；可调整筛选查看原记录。</p>}
      </div>
      {paper && <article className="research-candidate-detail" aria-label="选中候选详情" data-candidate-id={paper.id}><h3>{paper.title}</h3><p>{candidateFacts(paper, proof.verified).join(" · ")}</p><p>{paper.screeningReason}</p>
        <p>{paper.year || "年份未确认"} · {paper.venue || "期刊未确认"} · {paper.ifDecision?.value != null ? `JIF ${paper.ifDecision.value}（${paper.ifDecision.year ?? "年份未核实"}年）` : paper.ifDecision?.verificationStatus === "not-applicable" ? "JIF 不适用" : "JIF 尚未核实"}</p>
        <div className="research-role-actions"><Button small disabled={busy} onClick={() => onDecision(paper, "keep")}>保留</Button><Button small disabled={busy} onClick={() => onDecision(paper, "ignore")}>本次忽略</Button><Button small disabled={busy} onClick={() => onDecision(paper, "exclude")}>长期排除</Button><Button small disabled={busy} onClick={() => onDecision(paper, "pending")}>待确认</Button><Button small disabled={busy || !paper.decisionHistory?.length} onClick={() => onDecision(paper, "undo")}>撤销决定</Button></div>
        {paper.userDecision?.action && <p role="status">人工决定：{({ keep: "保留", ignore: "本次忽略", exclude: "长期排除", pending: "待确认" } as Row)[paper.userDecision.action]} · {paper.userDecision.recordedAt}</p>}
        {paper.abstract && <p>{paper.abstract}</p>}
        {(paper.libraryMatches || paper.novelty?.matches || paper.possibleLibraryMatch && [paper.possibleLibraryMatch] || []).map((match: Row, i: number) => <p key={i}>{match.title || match.key || match.itemKey} · {match.basis || match.matchType || "标题或版本相似，待人工核对"}</p>)}
        <div className="research-role-actions"><Button small onClick={() => onOpen(paper)}>打开文献</Button>{paper.inLibrary && <Button small disabled={busy} onClick={() => onProject(paper)}>关联项目</Button>}{actions(paper)}</div>
      </article>}
    </div>
  </section>;
}
