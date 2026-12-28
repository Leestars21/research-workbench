import { useEffect, useState } from "react";
import type { Row } from "../../shared/api";
import { Button } from "../../shared/ui";

export default function JournalCandidates({ candidates, busy, onSelect }: { candidates: Row[]; busy: boolean; onSelect(url: string): void }) {
  const [selected, setSelected] = useState("");
  useEffect(() => { setSelected(current => candidates.some(candidate => candidate.sourceUrl === current) ? current : ""); }, [candidates]);
  if (!candidates.length) return null;
  return <div className="journal-candidates"><label>选择对应期刊<select aria-label="选择科研通期刊候选" value={selected} disabled={busy} onChange={event => setSelected(event.target.value)}><option value="">请选择，随后核对详情</option>{candidates.map(candidate => <option key={candidate.sourceUrl} value={candidate.sourceUrl}>{candidate.name} · {(candidate.issns || []).join(" / ")}</option>)}</select></label><Button disabled={busy || !selected} onClick={() => onSelect(selected)}>核对所选期刊</Button></div>;
}
