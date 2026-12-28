//! Complete terminal packets survive a failed SQLite save and a normal exit.
use super::{canonical, fingerprint, required_id, MAX_RECORD_BYTES};
use crate::{err, text, CoreResult};
use serde_json::{json, Value};
use std::{fs, io::Write, path::{Path, PathBuf}};

const MAX_PENDING_BYTES:usize=MAX_RECORD_BYTES+1024;

fn reject_links(path:&Path)->CoreResult<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata)=>{
                let mut linked=metadata.file_type().is_symlink();
                #[cfg(windows)] {use std::os::windows::fs::MetadataExt;linked|=metadata.file_attributes()&0x400!=0;}
                if linked {return Err("待保存包目录含有链接或重解析点；未写入或释放运行保护。".into());}
            },
            Err(error) if error.kind()==std::io::ErrorKind::NotFound=>{},
            Err(error)=>return Err(err("待保存包路径检查",error)),
        }
    }
    Ok(())
}

fn directory(vault:&Path)->CoreResult<PathBuf> {
    let path=vault.join("model-runs").join("pending");
    reject_links(&path)?;
    Ok(path)
}

fn public_keys(value:&Value,allowed:&[&str])->CoreResult<()> {
    if let Some(object)=value.as_object() {
        if object.keys().any(|key|!allowed.contains(&key.as_str())) {return Err("待保存包含有公开契约以外的原始字段；未写入原生副本，运行保护保留。".into());}
    }
    Ok(())
}

fn public_activity(value:&Value)->CoreResult<()> {
    let mut clean=crate::reading::model_activity(value)?;
    for key in ["modelRunId","backendInstance"] {
        if let Some(identity)=value.get(key) {
            if identity.as_str().is_none_or(|identity|identity.len()>2048||identity.chars().any(char::is_control)) {return Err("待保存活动的公开运行或后端标识无效。".into());}
            clean[key]=identity.clone();
        }
    }
    if &clean!=value {return Err("待保存活动包含未清洗或未支持的字段；原生副本未写入，运行保护保留。".into());}
    Ok(())
}

pub(super) fn validate(value:&Value,run_id:&str)->CoreResult<Value> {
    if value.to_string().len()>MAX_PENDING_BYTES {return Err("完整待保存包超过 5MB 和版本封套预算，原件已保留。".into());}
    let packet=&value["packet"];
    super::record_size(packet)?;
    public_keys(packet,&["id","workspaceId","expectedRevision","state","inferenceStarted","result","error","proposal"])?;
    public_keys(&packet["result"],&["text","route","model","providerId","truncated","usage","elapsedMs","generation","conversation","cwdAudit","proposalError","evidenceReceipt","artifactError","toolMode","toolTrace","artifacts","activity","nativeReceipt","status","message"])?;
    super::validate_result_status(packet)?;
    if let Some(receipt) = packet["result"].get("evidenceReceipt").filter(|value| !value.is_null()) { super::evidence_receipt(receipt)?; }
    public_keys(&packet["error"],&["category","message","retryable","conversation","generation","activity"])?;
    for outcome in [&packet["result"],&packet["error"]] {
        if let Some(activity)=outcome.get("activity").filter(|value|!value.is_null()) {public_activity(activity)?;}
    }
    public_keys(&packet["result"]["cwdAudit"],&["requestedCwd","cwd","cwdConfirmed","cwdSource"])?;
    for conversation in [&packet["result"]["conversation"],&packet["error"]["conversation"]] {
        public_keys(conversation,&["agentKind","adapter","threadId","retention","confirmedRetention","backendInstance","codexHome","cwd","requestedCwd","cwdSource","connectionDefaultCwd","title","requestedTitle","titleError","ephemeral","titleConfirmed","resumeConfirmed","identityConfirmed","cwdConfirmed"])?;
        if !conversation.is_null()&&crate::agent_identity::conversation(conversation).is_none() {return Err("待保存包的公开会话身份无效，原件保留。".into());}
    }
    if value["formatVersion"]!=1 {return Err("待保存包版本不兼容；原件已保留，请使用匹配版本处理。".into());}
    if required_id(packet,"id")?!=run_id||text(packet,"workspaceId").is_empty()||!packet["expectedRevision"].as_u64().is_some_and(|revision|revision>=1)
        ||!matches!(text(packet,"state"),"completed"|"failed"|"cancelled") {return Err("待保存包身份、版本或结束状态无效；原件已保留。".into());}
    if !value["queuedAt"].as_str().is_some_and(|time|!time.is_empty()&&time.len()<=128&&!time.chars().any(char::is_control)) {return Err("待保存包缺少有效保存时间；原件已保留。".into());}
    let digest=fingerprint(packet);
    if value.get("packetFingerprint").is_some_and(|saved|saved!=&digest) {return Err("待保存包完整内容指纹不一致；原件已保留。".into());}
    Ok(json!({"formatVersion":1,"packet":packet,"queuedAt":value["queuedAt"],"packetFingerprint":digest}))
}

pub(super) fn read(vault:&Path,run_id:&str)->CoreResult<Option<Value>> {
    let path=directory(vault)?.join(format!("{run_id}.json"));
    reject_links(&path)?;
    let metadata=match fs::metadata(&path) {
        Ok(value)=>value,
        Err(error) if error.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        Err(error)=>return Err(err("待保存包读取",error)),
    };
    if !metadata.is_file()||metadata.len()>MAX_PENDING_BYTES as u64 {return Err("待保存包不是可读取的完整文件或超过保存预算；原件已保留。".into());}
    let bytes=fs::read(&path).map_err(|error|err("待保存包读取，原件已保留",error))?;
    let value:Value=serde_json::from_slice(&bytes).map_err(|error|err("待保存包损坏，原件已保留",error))?;
    if value.get("packetFingerprint").is_none() {return Err("待保存包缺少完整内容指纹；原件已保留。".into());}
    Ok(Some(validate(&value,run_id)?))
}

pub(super) fn list(vault:&Path)->CoreResult<Vec<Value>> {
    let path=directory(vault)?;
    if !path.exists() {return Ok(Vec::new());}
    let mut ids=Vec::new();
    for entry in fs::read_dir(&path).map_err(|error|err("待保存包目录读取",error))? {
        let entry=entry.map_err(|error|err("待保存包目录读取",error))?;
        if entry.path().extension().and_then(|value|value.to_str())!=Some("json") {continue;}
        let run_id=entry.path().file_stem().and_then(|value|value.to_str()).unwrap_or_default().to_string();
        if !crate::reading::valid_id(&run_id) {return Err("待保存包文件标识无效；原件已保留。".into());}
        ids.push(run_id);
        if ids.len()>1000 {return Err("待保存包超过 1000 份，请先处理保存队列。".into());}
    }
    ids.sort();
    ids.into_iter().map(|run_id|read(vault,&run_id)?.ok_or_else(||"待保存包读取过程中发生变化；原件已保留。".into())).collect()
}

#[cfg(windows)]
fn publish(source:&Path,target:&Path)->CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name="Kernel32")]
    extern "system" {fn MoveFileExW(source:*const u16,target:*const u16,flags:u32)->i32;}
    let source:Vec<u16>=source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target:Vec<u16>=target.as_os_str().encode_wide().chain(Some(0)).collect();
    // WRITE_THROUGH without REPLACE_EXISTING keeps a conflicting original intact.
    if unsafe{MoveFileExW(source.as_ptr(),target.as_ptr(),8)}==0 {return Err(err("待保存包原子提交，原件和临时副本已保留",std::io::Error::last_os_error()));}
    Ok(())
}

#[cfg(not(windows))]
fn publish(source:&Path,target:&Path)->CoreResult<()> {
    fs::hard_link(source,target).map_err(|error|err("待保存包原子提交，原件和临时副本已保留",error))?;
    fs::File::open(target.parent().ok_or("待保存包路径无效。")?).and_then(|file|file.sync_all()).map_err(|error|err("待保存包目录同步",error))?;
    let _=fs::remove_file(source);
    Ok(())
}

pub(super) fn persist(vault:&Path,entry:&Value)->CoreResult<bool> {
    let run_id=required_id(&entry["packet"],"id")?;
    if let Some(old)=read(vault,run_id)? {
        if old["packetFingerprint"]!=entry["packetFingerprint"] {return Err("同名待保存包已有不同内容；原包未覆盖，运行保护保留。".into());}
        return Ok(true);
    }
    let directory=directory(vault)?;
    fs::create_dir_all(&directory).map_err(|error|err("待保存包目录建立，运行保护保留",error))?;
    reject_links(&directory)?;
    let temporary=directory.join(format!("{}.tmp",crate::id("model-finish")));
    let bytes=canonical(entry).to_string().into_bytes();
    if bytes.len()>MAX_PENDING_BYTES {return Err("完整待保存包超过保存预算，运行保护保留。".into());}
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|error|err("待保存包临时文件",error))?;
    file.write_all(&bytes).map_err(|error|err("待保存包写入，临时原件已保留",error))?;
    file.sync_all().map_err(|error|err("待保存包落盘确认，运行保护保留",error))?;
    drop(file);
    publish(&temporary,&directory.join(format!("{run_id}.json")))?;
    Ok(false)
}

pub(super) fn cleanup(vault:&Path,run_id:&str)->CoreResult<()> {
    let path=directory(vault)?.join(format!("{run_id}.json"));
    reject_links(&path)?;
    match fs::remove_file(path) {
        Ok(())=>Ok(()),
        Err(error) if error.kind()==std::io::ErrorKind::NotFound=>Ok(()),
        Err(error)=>Err(err("数据库已保存，原生待保存包清理待重试",error)),
    }
}
