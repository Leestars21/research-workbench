import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { Button, Dialog } from "../../shared/ui";
import { ConfirmDialog } from "./parts";

type Props = { preview: Row; onClose: () => void; onSaved: () => void; onBackgroundSaved?: () => void };
type ImportAction = "add" | "update" | "skip";

const statusLabels: Record<string, string> = {
  add: "新增", duplicate: "已存在", conflict: "配置冲突",
};
const strings = (value: unknown): string[] => Array.isArray(value)
  ? value.filter((item): item is string => typeof item === "string") : [];

/** The preview contains public fields only; Core re-reads the selected file at confirmation. */
export default function ProviderImportDialog({ preview, onClose, onSaved, onBackgroundSaved }: Props) {
  const rows: Row[] = Array.isArray(preview.items) ? preview.items : [];
  const [actions, setActions] = useState<Record<string, ImportAction>>({});
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const submitting = useRef(false);
  const mounted = useRef(true);
  const previewVersion = useRef(0);

  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useLayoutEffect(() => {
    // Advance at commit, including A → B → A, before a pending receipt can update this preview.
    previewVersion.current += 1;
  }, [preview.fingerprint, preview.path]);

  useEffect(() => {
    setActions(Object.fromEntries(rows.map(row => [String(row.candidateId), row.status === "add" ? "add" : "skip"])));
    setConfirming(false);
    setError("");
    // A different Core preview resets choices, never a render of the same preview.
  }, [preview.fingerprint, preview.path]);

  const selections = rows.map(row => ({
    candidateId: String(row.candidateId),
    action: actions[String(row.candidateId)] || "skip",
    ...(row.expectedRevision !== undefined ? { expectedRevision: row.expectedRevision } : {}),
  }));
  const selected = selections.filter(row => row.action !== "skip");
  const updates = selected.filter(row => row.action === "update").length;
  const warnings = strings(preview.warnings);

  async function save() {
    if (submitting.current || !selected.length) return;
    const requestVersion = previewVersion.current;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      await call("providers.import.confirm", {
        path: preview.path, fingerprint: preview.fingerprint,
        confirmed: true, selections,
      });
      if (mounted.current) {
        if (previewVersion.current === requestVersion) onSaved();
        else onBackgroundSaved?.();
      }
    } catch (failure) {
      if (mounted.current && previewVersion.current === requestVersion) { setError(errorText(failure)); setConfirming(false); }
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  }

  return <Dialog title="导入供应商配置" onClose={() => { if (!submitting.current) onClose(); }}>
    <div className="provider-import-preview">
      <p>{String(preview.format || "已识别配置")} · {rows.length} 项。导入不会发现模型或发送测试请求。</p>
      {warnings.length > 0 && <ul className="provider-import-warnings">
        {warnings.map((warning, index) => <li key={index}>{warning}</li>)}
      </ul>}
      <div className="table-scroll provider-import-table" tabIndex={0} aria-label="供应商导入预览">
        <table>
          <thead><tr><th scope="col">供应商</th><th scope="col">协议与模型</th><th scope="col">状态</th><th scope="col">凭据</th><th scope="col">处理方式</th></tr></thead>
          <tbody>{rows.map(row => {
            const id = String(row.candidateId), action = actions[id] || "skip";
            const name = String(row.name || id), missing = strings(row.missing);
            return <tr key={id}>
              <th scope="row"><label><input type="checkbox" aria-label={`导入：${name}`} disabled={busy || row.status === "duplicate"}
                checked={action !== "skip"} onChange={event => setActions(old => ({...old,[id]:event.target.checked ? row.status === "conflict" ? "update" : "add" : "skip"}))} /> {name}</label></th>
              <td><span>{String(row.protocol || "未识别")}</span><p>{String(row.baseUrl || "地址未填写")}</p>
                {row.status === "conflict" && <p>原地址：{String(row.existingBaseUrl || "未填写")} · 原协议：{String(row.existingProtocol || "未报告")}</p>}
                {strings(row.models).join("、") || "模型未填写"}</td>
              <td>{statusLabels[String(row.status)] || "无法导入"}{missing.length > 0 && <p className="provider-import-missing">缺少{missing.join("、")}</p>}</td>
              <td>{row.hasImportedCredential === true ? "导入时保存到系统凭据" : row.hasCurrentCredential === true ? "沿用当前配置绑定" : "需单独绑定"}</td>
              <td><select aria-label={`导入处理：${name}`} value={action} disabled={busy}
                onChange={event => setActions(old => ({ ...old, [id]: event.target.value as ImportAction }))}>
                <option value="skip">跳过</option>
                {row.status === "add" && <option value="add">新增供应商</option>}
                {row.status === "conflict" && row.existingId && <option value="update">明确更新现有配置</option>}
              </select></td>
            </tr>;
          })}</tbody>
        </table>
      </div>
      {!rows.length && <p role="status">没有可导入的供应商，请使用 Workbench v1 无密钥模板。</p>}
      {updates > 0 && <p>已选择更新 {updates} 项。端点或协议变化后需要重新绑定凭据，旧测试结果会失效。</p>}
      {error && <p role="alert" className="settings-alert">{error}</p>}
      <div className="toolbar">
        <Button onClick={onClose} disabled={busy}>取消</Button>
        <Button variant="primary" disabled={busy || !selected.length} onClick={() => setConfirming(true)}>
          导入选中项（{selected.length}）
        </Button>
      </div>
    </div>
    {confirming && <ConfirmDialog title="保存选中的供应商？" confirmLabel={busy ? "正在保存…" : "确认导入"}
      busy={busy} onCancel={() => { if (!submitting.current) setConfirming(false); }} onConfirm={() => void save()}>
      <p>新增 {selected.length - updates} 项，更新 {updates} 项。Core 会重新核对原文件与当前配置；冲突或保存失败时撤销本次变更。</p>
      <p>文件中的凭据只由 Core 保存到系统凭据存储，不显示在此预览中。</p>
    </ConfirmDialog>}
  </Dialog>;
}
