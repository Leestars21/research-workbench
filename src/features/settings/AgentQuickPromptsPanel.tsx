import { Button } from "../../shared/ui";
import type { CommandDefinition } from "../commands/command-registry";
import { parseQuickPrompts, quickPromptProblems, type QuickPrompt, type QuickPromptSettings } from "../commands/quick-prompts";

export default function AgentQuickPromptsPanel({ value, onChange, commands, disabled }: {
  value: unknown; onChange: (value: QuickPromptSettings) => void; commands: CommandDefinition[]; disabled?: boolean;
}) {
  const config = parseQuickPrompts(value), problems = quickPromptProblems(config, commands);
  const change = (id: string, patch: Partial<QuickPrompt>) => onChange({ ...config, items: config.items.map(item => item.id === id ? { ...item, ...patch } : item) });
  return <section className="agent-quick-prompts" aria-label="Agent 快捷提示词">
    <h3>Agent 快捷提示词</h3>
    <p>开场按钮与斜杠菜单共用这些提示词。选择后填入草稿，由你编辑并发送。</p>
    {config.items.map(item => <fieldset key={item.id} disabled={disabled} className="quick-prompt-editor">
      <legend>{item.name || "新提示词"}</legend>
      <div className="quick-prompt-fields"><label>显示名称<input aria-label={`提示词名称 · ${item.id}`} value={item.name} onChange={event => change(item.id, { name: event.target.value })} /></label>
      <label>斜杠别名<input aria-label={`提示词别名 · ${item.id}`} value={`/${item.alias}`} onChange={event => change(item.id, { alias: event.target.value.replace(/^\//, "") })} /></label></div>
      <label>提示词正文<textarea rows={3} aria-label={`提示词正文 · ${item.id}`} value={item.prompt} onChange={event => change(item.id, { prompt: event.target.value })} /></label>
      <div className="toolbar"><label><input type="checkbox" checked={item.pinned} onChange={event => change(item.id, { pinned: event.target.checked })} />固定到开场区</label><Button small onClick={() => onChange({ ...config, items: config.items.filter(other => other.id !== item.id) })}>移除</Button></div>
    </fieldset>)}
    {problems.map(problem => <p key={problem} className="settings-alert" role="alert">{problem}</p>)}
    <Button disabled={disabled} onClick={() => onChange({ ...config, items: [...config.items,
      { id: crypto.randomUUID(), name: "新提示词", prompt: "", alias: `prompt-${config.items.length + 1}`, pinned: false }] })}>新增快捷提示词</Button>
  </section>;
}
