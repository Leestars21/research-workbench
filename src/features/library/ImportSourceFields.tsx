import { Button, Input, Select } from "../../shared/ui";
import type { FileSource, Problem } from "../citation-file/selected-file.mjs";

export function emptySource(format: FileSource["format"] = "json"): FileSource {
  return { format, library: "", version: "", baseline: false, manualKeys: new Map() };
}
const formats = { json: "JSON", ris: "RIS", bibtex: "BibTeX" };
const hints: Record<string, string> = {
  EXPLICIT_LIBRARY_ID_REQUIRED: "请填写固定来源库标识，只用英文字母、数字、点、下划线或短横线。",
  EXPLICIT_SOURCE_VERSION_REQUIRED: "请填写来源修订号，或明确接受版本 0。",
  INVALID_SOURCE_VERSION: "请填写有效的非负整数修订号。",
  INVALID_RECORD_ID: "条目标识无效，请检查导出文件。",
  AMBIGUOUS_RECORD_ID: "同一条目有多个 ID，请核对原文件。",
  DUPLICATE_INPUT_KEY: "本批有重复条目标识，请核对原文件或手动分配的号码。",
  RESERVED_MANUAL_ID_PREFIX: "来源键使用了保留前缀 manual:，请核对文件。",
  INVALID_TITLE: "题名为空、过长或含控制字符。", INVALID_DOI: "DOI 无效。",
  CONFLICTING_YEARS: "日期与出版年冲突。", RAW_TOO_LARGE: "原始题录超过 256 KiB。",
  METADATA_TOO_LARGE: "题录字段超过 64 KiB。", BATCH_TOO_LARGE: "整批请求超过 1 MiB，请减少条目数。",
};

type Props = {
  source: FileSource; busy: boolean; file?: File; problems: Problem[];
  change: (source: FileSource) => void; choose: () => void; retry: () => void;
};
export function ImportSourceFields({source, busy, file, problems, change, choose, retry}: Props) {
  const json = source.format === "json";
  const label = formats[source.format];
  const missing = new Map(problems.filter(p => p.rawSha256 && (p.code === "EXPLICIT_ITEM_ID_REQUIRED" ||
    (p.code === "DUPLICATE_INPUT_KEY" && source.manualKeys.has(p.rawSha256))))
    .map(p => [p.rawSha256!,p.title || "无题名"] as const));
  const notices = problems.filter(p => p.code !== "EXPLICIT_ITEM_ID_REQUIRED");
  return <>
    <Select label="文件格式" value={source.format} disabled={busy}
      onChange={e => change(emptySource(e.target.value as FileSource["format"]))}>
      <option value="json">Zotero JSON / CSL JSON</option>
      <option value="ris">RIS（.ris）</option>
      <option value="bibtex">BibTeX（.bib / .bibtex）</option>
    </Select>
    <p>{json ? "支持 Zotero API JSON、集合组合文件或带 Zotero 条目 URI 的 CSL JSON。" :
      "同一来源库请固定使用同一标识。RIS 和 BibTeX 分开保存，修订号由你指定。"}
      最多 2 MiB、100 篇题录。不会读取文献库文件或下载附件。</p>
    <Input label={json ? "本地库标识" : "来源库标识"} value={source.library} maxLength={json ? 64 : 80} disabled={busy}
      placeholder={json ? "仅无库身份时填写" : "例如 lab-archive"}
      onChange={e => change({...source,library:e.target.value})} />
    {!json && <Input label="来源修订号" placeholder="非负整数，与出版年份无关" value={source.version}
      disabled={busy || source.baseline} maxLength={16} onChange={e => change({...source, version:e.target.value})} />}
    <label><input type="checkbox" checked={source.baseline} disabled={busy || !!source.version.trim()}
      onChange={e => change({...source,baseline:e.target.checked})} /> 缺少修订号时允许按版本 0 建立基线</label>
    <div className="ll-line">
      <Button disabled={busy} onClick={choose}>选择 {label} 文件</Button>
      {file && <Button disabled={busy} onClick={retry}>重新预览</Button>}
    </div>
    {file && <p>已选文件 {file.name}</p>}
    {!!problems.length && <p role="alert">本批尚未提交。请核对下列项目，修改后重新预览。</p>}
    {notices.map((p,i) => <p key={i}>{p.title && p.title + " · "}{hints[p.code] || p.code}</p>)}
    {[...missing].map(([hash,title]) => <Input key={hash} label={"缺少来源键 · " + title + " · " + hash.slice(0,8)}
      value={source.manualKeys.get(hash) ?? ""} disabled={busy} maxLength={128}
      placeholder="为此条目指定固定号码，如 ref-12" onChange={e => {
        const manualKeys = new Map(source.manualKeys);
        manualKeys.set(hash,e.target.value.trim());
        change({...source, manualKeys});
      }} />)}
  </>;
}
