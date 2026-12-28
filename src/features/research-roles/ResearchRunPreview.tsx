import type { Row } from "../../shared/api";
import { Button } from "../../shared/ui";

export default function ResearchRunPreview({ preview, busy, onStart, onRefresh }: { preview: Row; busy: boolean; onStart: () => void; onRefresh: () => void }) {
  const snapshot = preview.configurationSnapshot || {};
  const role = snapshot.effectiveRole || preview.role || {};
  const request = preview.packet?.generationRequest || {};
  const route = request.route || preview.packet?.route;
  const issues = snapshot.blockingIssues || preview.blockingIssues || [];
  const missing = snapshot.missingRequiredInputs || [];
  const window = snapshot.window || {};
  const canStart = preview.canStart !== false && snapshot.canStart !== false && !missing.length && !issues.length && Boolean(snapshot.fingerprint);
  return <section className="research-run-preview" aria-label="本次实际生效配置">
    <h3>本次实际生效配置</h3>
    <dl className="settings-facts">
      <div><dt>调研角色</dt><dd>{role.name} · v{snapshot.roleVersion || role.configVersion}</dd></div>
      <div><dt>研究问题</dt><dd>{role.question}</dd></div>
      <div><dt>执行后端</dt><dd>{route?.kind === "provider" ? `API 服务 · ${route.providerId || request.providerId || "已选服务"}` : route?.agentKind || (route ? "Codex" : "仅检索与规则筛选")}{route?.adapter ? ` · ${route.adapter}` : ""}</dd></div>
      <div><dt>模型请求</dt><dd>{route ? `${request.model || "后端默认名称尚未返回"} · ${request.reasoningEffort || "后端未声明默认推理强度"}` : "本次不发起模型调用"}</dd></div>
      <div><dt>检索窗口</dt><dd>{window.from && window.until ? `${window.from} 至 ${window.until}（${window.dateTimeZone || "时区未返回"}）` : (role.lookbackDays || []).map((days: number) => `${days} 天`).join(" → ")}{window.calendarYears ? ` · 按运行日期回溯 ${window.calendarYears} 年` : ""}{role.earlyPaperExceptions?.length ? ` · ${role.earlyPaperExceptions.length} 项早期方法例外` : ""}</dd></div>
      <div><dt>Zotero 查库</dt><dd>{snapshot.zoteroCheck?.mode === "complete-current-library-pages" ? "当前个人库全部分页读取；查库未成功或版本变化时不确认新发现" : "查库方式尚未返回"}</dd></div>
      <div><dt>最终研究边界</dt><dd>{(role.boundaries || []).join("；") || "角色未指定额外边界"}</dd></div>
      <div><dt>暂缓主题</dt><dd>{(role.deferredTopics || []).join("、") || "角色未指定"}</dd></div>
      <div><dt>来源与预算</dt><dd>{(role.queryGroups || []).filter((group: Row) => group.enabled !== false).map((group: Row) => group.label).join("、")} · 最多 {role.maxSourceRequests} 次查询 / {role.maxCandidates} 篇候选 / {role.maxReadingTasks} 次全文请求</dd></div>
      <div><dt>工作目录</dt><dd>{request.cwd || "当前后端未返回工作目录"}</dd></div>
      <div><dt>成果目录</dt><dd>{preview.outputDirectory || "等待 Core 返回成果目录"}</dd></div>
    </dl>
    {route && <p className="muted">以上为即将发送的请求配置；实际返回且可核实的模型信息会保存到运行记录。</p>}
    <h4>本次资料读取</h4>
    {(snapshot.inputFiles || []).map((file: Row) => <div className="research-run-source" key={file.id}>
      <strong>{file.label || file.id}</strong><span>{file.status === "read" || file.status === "loaded" ? `已读取 · ${file.bytes} 字节${file.truncated ? " · 已选取范围" : ""}` : file.error || file.status || "未读"}</span>
      <details><summary>文件与来源指纹</summary><p>{file.path}</p><code>{file.sha256 || "没有可核验指纹"}</code></details>
    </div>)}
    {!snapshot.inputFiles?.length && <p className="muted">该角色没有配置外部规则文件；本次仅使用上方角色规则。</p>}
    <details><summary>规则来源与覆盖关系</summary>
      {(snapshot.ruleLayers || []).map((layer: Row, index: number) => <div key={index}><p>{({ "global-defaults": "全局默认", "saved-role": "已保存角色", "special-rules": "专项覆盖", "temporary-overrides": "本次临时修改" } as Record<string, string>)[layer.source] || layer.label || layer.source || `配置层 ${index + 1}`}</p><details><summary>这一层的实际配置</summary><pre>{JSON.stringify(layer.values || layer, null, 2)}</pre></details></div>)}
      <p>专项覆盖仅用于本角色或本次任务，全局科研画像原件保持。</p>
    </details>
    {issues.map((issue: string, index: number) => <p className="error" role="alert" key={index}>{issue}</p>)}
    {missing.length > 0 && <p className="error" role="alert">必需资料未读成功：{missing.join("、")}。请补齐后重新核对。</p>}
    {preview.canStart === false && !issues.length && !missing.length && <p className="error" role="alert">本次运行目录或配置尚未满足开始条件，请重新核对配置。</p>}
    <div className="research-role-actions"><Button disabled={busy} onClick={onRefresh}>重新核对配置</Button><Button variant="primary" disabled={busy || !canStart} onClick={onStart}>{busy ? "正在执行…" : "确认并开始调研"}</Button></div>
  </section>;
}
