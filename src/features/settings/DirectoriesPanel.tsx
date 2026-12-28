import { useEffect, useState } from "react";
import { call, entries, errorText, type Row } from "../../shared/api";
import HelpTip from "../../shared/ui/HelpTip";
import { Dialog } from "../../shared/ui";
import { PathField } from "./parts";
import OutputDirectoriesPanel from "./OutputDirectoriesPanel";
import "./directories.css";

const labels: Record<string,string> = { root:"工作区目录",databaseDir:"数据库目录",databasePath:"数据库文件",vaultDir:"笔记工作区",notesDir:"科研笔记目录",cacheDir:"工作站文献与解析缓存",reportsDir:"历史报告与旧导出目录",backupsDir:"备份目录",logsDir:"日志目录",mineruRoot:"指定 MinerU 缓存",effectiveMineruRoot:"实际 MinerU 缓存",zoteroDataDir:"Zotero 数据目录",researchSourceDir:"文献调研来源目录" };
const configurable = ["databaseDir","vaultDir","cacheDir","reportsDir","backupsDir","logsDir"];
type Props = { workspace?: Row; onSwitch: (operation:string,args:Row)=>Promise<void>; onError:(message:string)=>void; onNotice:(message:string)=>void; onConfigureSource?:(source:"zotero"|"mineru"|"research")=>void };

export default function DirectoriesPanel({workspace,onSwitch,onError,onNotice,onConfigureSource}:Props) {
  const [inventory,setInventory]=useState<Row>();
  const [checks,setChecks]=useState<Record<string,Row>>({});
  const [target,setTarget]=useState("");
  const [paths,setPaths]=useState<Record<string,string>>({});
  const [preview,setPreview]=useState<Row>();
  const [confirm,setConfirm]=useState(false);
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  useEffect(()=>{ let active=true; setInventory(undefined); setChecks({}); void call("directories.list").then(result=>{if(active)setInventory(result);}).catch(failure=>{if(active)setError(errorText(failure));});return()=>{active=false;};},[workspace?.id,workspace?.path]);
  async function operate(action:()=>Promise<void>) {if(busy)return;setBusy(true);setError("");try{await action();}catch(failure){const message=errorText(failure);setError(message);onError(message);}finally{setBusy(false);}}
  const migrationArgs={path:target,paths:Object.fromEntries(Object.entries(paths).filter(([,value])=>value.trim()))};
  function changeTarget(value:string){setTarget(value);setPreview(undefined);}
  return <section className="directories-panel">
    <OutputDirectoriesPanel key={workspace?.id || "current"} onError={onError} onNotice={onNotice} />
    <div className="directories-title"><h3>数据与来源目录</h3><HelpTip label="工作区目录说明">数据库、笔记、缓存和导出属于当前工作站。Zotero、MinerU 和外部文献调研目录保持独立；它们不会随工作站迁移。</HelpTip></div>
    {error&&<p role="alert" className="error">{error}</p>}
    <div className="directories-app"><strong>应用数据目录</strong><span>{inventory?.applicationDataDir || "当前运行环境尚未报告应用数据位置"}</span>{inventory?.applicationDataDir&&<div><button disabled={busy} onClick={()=>void operate(async()=>{await call("directories.open",{path:inventory.applicationDataDir});})}>打开应用数据目录</button></div>}</div>
    <ul className="directories-paths">{entries(inventory).map((row,index)=>{const key=`${row.key}-${index}`;const checked=checks[key];return <li key={key}><div><strong>{labels[row.key]||row.key}</strong><span className="muted"> · {row.readOnly ? "外部只读来源" : row.changeMode === "managed" ? "系统管理" : "修改后需要迁移"}</span><p title={row.path}>{row.path}</p>{checked&&<p role="status">{checked.exists?checked.readable?checked.writeChecked?checked.writable?"可读取和写入":"无法写入":"可读取":"无法读取":"目录不存在"}{checked.error?` · ${checked.error}`:""}</p>}</div>{row.key!=="databasePath"&&<div className="toolbar">{row.readOnly && onConfigureSource && <button disabled={busy} onClick={() => onConfigureSource(row.key === "zoteroDataDir" ? "zotero" : row.key === "researchSourceDir" ? "research" : "mineru")}>配置来源目录</button>}<button disabled={busy} onClick={()=>void operate(async()=>{await call("directories.open",{path:row.path});})}>打开目录</button><button disabled={busy} onClick={()=>void operate(async()=>{const result=await call("directories.check",{path:row.path,writable:row.owned===true});setChecks(current=>({...current,[key]:result}));})}>检查目录</button>{checked?.exists===false&&row.owned&&<button disabled={busy} onClick={()=>void operate(async()=>{const result=await call("directories.create",{path:row.path,confirmed:true});setChecks(current=>({...current,[key]:result}));onNotice("目录已创建并检查。");})}>创建目录</button>}</div>}</li>;})}</ul>
    <details className="directories-migration"><summary>修改数据目录与迁移工作区</summary><p>选择新的空工作区目录。先备份数据库和文件，复制并核对完整性，成功后切换；原目录保留，可重新打开。</p><PathField label="迁移目标工作区" value={target} disabled={busy} onChange={changeTarget}/><details><summary>自定义数据与文件目录</summary>{configurable.map(key=><PathField key={key} label={labels[key]} optional value={paths[key]||""} disabled={busy} onChange={value=>{setPaths(current=>({...current,[key]:value}));setPreview(undefined);}}/>)}<button disabled={busy} onClick={()=>{setPaths({});setPreview(undefined);}}>恢复目标工作区默认目录</button></details><div className="toolbar"><button disabled={busy||!target.trim()} onClick={()=>void operate(async()=>{setPreview(await call("workspaces.migration.preview",migrationArgs));})}>{busy?"正在检查…":"检查迁移计划"}</button><button disabled={busy||!preview} onClick={()=>setConfirm(true)}>备份并迁移</button></div>{preview&&<div className="directories-preview"><p>{preview.files} 个文件 · {(Number(preview.bytes)/1024/1024).toFixed(2)} MB</p><p>目标：{preview.target?.root}</p><p>原工作区、外部文献调研、Zotero 原文与 MinerU 缓存保留。</p></div>}</details>
    {confirm&&preview&&<Dialog title="备份并迁移当前工作区？" onClose={()=>{if(!busy)setConfirm(false);}}><p>将 {preview.files} 个文件迁移至 {preview.target?.root}。</p><p>数据库、笔记、已保存会话、工作站缓存、导出、备份与日志会复制并核对。完成后切换到副本，原工作区保留。</p><p>请关闭独立笔记窗口和其他正在使用本工作区的程序。失败时继续使用原路径，并保留备份与已复制内容供核查。</p><div className="toolbar"><button disabled={busy} onClick={()=>setConfirm(false)}>取消</button><button disabled={busy} onClick={()=>void operate(async()=>{await onSwitch("workspaces.migrate",{...migrationArgs,previewToken:preview.token,confirmed:true});})}>{busy?"正在备份和核对…":"确认迁移"}</button></div></Dialog>}
  </section>;
}
