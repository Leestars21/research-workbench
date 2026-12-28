import { useEffect, useState } from "react";
import type { Row } from "../../shared/api";
import type { ModelRoute } from "../../shared/contracts";

export default function NativeAgentChoice({ call, value, onChange, disabled }: {
  call: (op: string, args?: Row) => Promise<any>; value?: Extract<ModelRoute, { kind: "native" }>;
  onChange: (route?: Extract<ModelRoute, { kind: "native" }>) => void; disabled?: boolean;
}) {
  const [targets, setTargets] = useState<Row[]>([]);
  const [issue, setIssue] = useState("");
  useEffect(() => {
    let active = true;
    void call("native.agent.targets").then(result => { if (active) setTargets(result.items || []); })
      .catch(error => { if (active) setIssue(String(error)); });
    return () => { active = false; };
  }, [call]);
  const key = (target: Row) => JSON.stringify([target.providerId, target.model, target.revision]);
  return <div className="agent-native-choice">
    <label>问答后端<select aria-label="问答后端" disabled={disabled} value={value ? key(value) : ""}
      onChange={event => onChange(targets.find(target => key(target) === event.target.value) as Extract<ModelRoute, { kind: "native" }> | undefined)}>
      <option value="">已连接的 Agent</option>
      {targets.map(target => <option key={key(target)} value={key(target)}>{target.label}</option>)}
    </select></label>
    {value && targets.find(target => key(target) === key(value))?.toolsVerified === false && <p role="status">工具能力待验证。请在设置的模型测试中显式测试。</p>}
    {issue && <p role="alert">{issue}</p>}
  </div>;
}
