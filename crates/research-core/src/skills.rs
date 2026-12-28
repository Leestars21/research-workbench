//! Workspace-local Skill packages. Published versions never change in place.
use crate::{err, hash, id, now, text, Core, CoreResult};
use crate::managed_files::{self, EntryKind, ManagedTreeRef, TreeEntry, TreeLimits, TreeManifest};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, BTreeSet}, fs, path::{Path, PathBuf}};

mod catalog;
mod lifecycle;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS skill_packages(id TEXT PRIMARY KEY,origin TEXT NOT NULL,builtin_id TEXT,current_revision INTEGER NOT NULL,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS skill_versions(skill_id TEXT NOT NULL,revision INTEGER NOT NULL,tree_hash TEXT NOT NULL,relative_root TEXT NOT NULL,manifest TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,action TEXT NOT NULL,source_revision INTEGER,PRIMARY KEY(skill_id,revision));
CREATE INDEX IF NOT EXISTS skill_versions_tree ON skill_versions(skill_id,tree_hash,revision);
"#;
const TEXT_LIMIT: usize = 2 * 1024 * 1024;
fn limits() -> TreeLimits { TreeLimits { max_entries: 10_000, max_depth: 32, max_total_bytes: 256 * 1024 * 1024, max_file_bytes: 64 * 1024 * 1024 } }
fn fingerprint(value: &Value) -> String { crate::model_runs::fingerprint(value) }
pub(crate) fn validate_execution_request(db: &Connection, vault: &Path, request: &Value, origin: &Value) -> CoreResult<()> {
    let binding = &request["skillExecution"];
    let frozen = &request["contextRecord"]["agentTask"]["skillExecution"];
    if binding.is_null() && frozen.is_null() { return Ok(()); }
    if !binding.is_object() || binding.as_object().unwrap().keys().any(|key| !["id", "revision", "treeHash"].contains(&key.as_str()))
        || !frozen.is_null() && frozen != binding { return Err("Skill 执行绑定与冻结任务不一致。".into()); }
    let skill_id = required_id(binding, "id")?;
    let tree_hash = text(binding, "treeHash");
    if binding["revision"].as_i64().is_none_or(|value| value < 1) || tree_hash.len() != 64
        || !tree_hash.bytes().all(|value| value.is_ascii_digit() || (b'a'..=b'f').contains(&value))
        || origin["module"] != "skills" || origin["objectId"] != skill_id { return Err("Skill 执行身份或冻结版本无效。".into()); }
    lifecycle::execution_snapshot(db, vault, &json!({"id":skill_id,"expectedRevision":binding["revision"],"expectedTreeHash":tree_hash}))?;
    Ok(())
}
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.split('-').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()))
}
fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args,key);
    if !crate::reading::valid_id(value) { return Err(format!("Skill {key} 标识无效。")); }
    managed_files::safe_relative_path(value)?;
    Ok(value)
}

pub(crate) fn schema_complete(db: &Connection) -> CoreResult<bool> {
    for (table, columns) in [
        ("skill_packages", vec!["id","origin","builtin_id","current_revision","data"]),
        ("skill_versions", vec!["skill_id","revision","tree_hash","relative_root","manifest","data","created_at","action","source_revision"]),
    ] { for column in columns { if !crate::has_column(db,table,column)? { return Ok(false); } } }
    let actual = db.prepare("SELECT name FROM pragma_index_info('skill_versions_tree') ORDER BY seqno").map_err(|e|err("Skill 索引检查",e))?
        .query_map([],|row|row.get::<_,String>(0)).map_err(|e|err("Skill 索引检查",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("Skill 索引检查",e))?;
    Ok(actual == ["skill_id","tree_hash","revision"])
}

fn metadata(bytes: &[u8]) -> CoreResult<Value> {
    let content = std::str::from_utf8(bytes).map_err(|_|"SKILL.md 必须是完整 UTF-8 文本。")?;
    if content.len() > TEXT_LIMIT { return Err("SKILL.md 超过 2MB，未截断导入。".into()); }
    let mut lines = content.lines();
    if lines.next() != Some("---") { return Err("SKILL.md 缺少开头的 YAML frontmatter。".into()); }
    let mut yaml = String::new();
    let mut ended = false;
    for line in lines.by_ref() {
        if line == "---" { ended = true; break; }
        yaml.push_str(line); yaml.push('\n');
    }
    if !ended { return Err("SKILL.md 的 YAML frontmatter 没有结束。".into()); }
    let parsed: yaml_serde::Value = yaml_serde::from_str(&yaml).map_err(|e|err("SKILL.md YAML 校验",e))?;
    let mapping = parsed.as_mapping().ok_or("Skill YAML 必须是键值对象。")?;
    let name = mapping.get(yaml_serde::Value::String("name".into())).and_then(yaml_serde::Value::as_str).ok_or("Skill YAML 缺少文本 name。")?;
    if !valid_name(name) { return Err("Skill name 需为 1–64 位小写字母、数字及单连字符。".into()); }
    let description = mapping.get(yaml_serde::Value::String("description".into())).and_then(yaml_serde::Value::as_str).ok_or("Skill YAML 缺少文本 description。")?;
    if description.trim().is_empty() || description.chars().count()>1024 { return Err("Skill description 需为 1–1024 个字符。".into()); }
    if lines.collect::<Vec<_>>().join("\n").trim().is_empty() { return Err("SKILL.md 缺少说明正文。".into()); }
    let value = serde_json::to_value(parsed).map_err(|e|err("Skill YAML 元数据",e))?;
    Ok(value)
}

fn root_path(skill_id: &str, tree: &TreeManifest, package_name: &str) -> CoreResult<String> {
    managed_files::safe_relative_path(skill_id)?;
    if !valid_name(package_name) { return Err("Skill 包名称无效。".into()); }
    Ok(format!("skills/{skill_id}/versions/{}/{package_name}",tree.tree_hash))
}

// Retained catalog descriptors are not authenticated by the file-tree digest.
// Admit only the public execution shape and identity-supported Core operations.
fn retained_descriptor(item:&Value)->CoreResult<()> {
    if item["origin"]!="builtin" && item["builtinId"].is_null(){return Ok(());}
    const DENIED:&str="Retained Skill execution descriptor is invalid or unsupported; original version preserved.";
    let object=item.as_object().ok_or(DENIED)?;
    const KEYS:&[&str]=&["version","id","name","description","enabled","route","parameters","requiresAgent","writesZotero","prompt","author","repository","category","packageName","metadata","origin","builtinId","userOverride","revision","treeHash","createdAt","action","sourceRevision","status","validation","provenance","upstream","adapter","storage"];
    if object.keys().any(|key|!KEYS.contains(&key.as_str())){return Err(DENIED.into());}
    let id=item["id"].as_str().ok_or(DENIED)?;
    let token=|s:&str| !s.is_empty() && s.len()<=128 && s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'));
    let bounded=|v:&Value,max:usize|v.as_str().is_some_and(|s|!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')));
    if item["version"]!=1||item["origin"]!="builtin"||item["builtinId"].as_str()!=Some(id)||!token(id)
        ||!bounded(&item["name"],1024)||!bounded(&item["description"],4096)
        ||!item["enabled"].is_boolean()||!item["requiresAgent"].is_boolean()
        ||item["writesZotero"]!=false||!item["userOverride"].is_boolean()
        ||item["status"]!="ready"||item["validation"]["ok"]!=true {
        return Err(DENIED.into());
    }
    for key in ["author","repository","category","prompt"] {
        if let Some(v)=object.get(key) {if !v.is_null() && !bounded(v,if key=="prompt"{TEXT_LIMIT}else{4096}){return Err(DENIED.into());}}
    }
    let route=item["route"].as_object().ok_or(DENIED)?;
    if route.len()!=2||!route.contains_key("type")||!route.contains_key("operation"){return Err(DENIED.into());}
    let operation=item["route"]["operation"].as_str().filter(|s|token(s)).ok_or(DENIED)?;
    let parameters=item["parameters"].as_array().filter(|p|p.len()<=7).ok_or(DENIED)?;
    let mut keys=BTreeSet::new();
    for parameter in parameters {
        let key=parameter.as_str().ok_or(DENIED)?;
        if !matches!(key,"paperId"|"paperIds"|"query"|"question"|"fields"|"name"|"frequency")||!keys.insert(key){return Err(DENIED.into());}
    }
    if keys.contains("paperId")&&keys.contains("paperIds"){return Err(DENIED.into());}
    match item["route"]["type"].as_str() {
        Some("agent") if item["requiresAgent"]==true => {
            if matches!(id,"literature-discovery"|"evidence-synthesis"|"zotero-mineru-extract"|"scheduled-literature-monitoring"){return Err(DENIED.into());}
        },
        Some("core") => {
            // Only identities explicitly presented by skill-result.ts and their
            // exact existing Core dispatch; no generic execute/other Core route.
            let supported=match (id,operation) {
                ("literature-discovery","discovery.search")=>keys.contains("query")||keys.contains("question"),
                ("evidence-synthesis","evidence.extract")=>keys.contains("paperIds")&&keys.contains("fields"),
                ("zotero-mineru-extract","mineru.index"|"index")=>keys.contains("paperId"),
                ("scheduled-literature-monitoring","tasks.create")=>keys.contains("name")&&(keys.contains("query")||keys.contains("question")),
                _=>false,
            };
            if !supported{return Err(DENIED.into());}
        },
        _=>return Err(DENIED.into()),
    }
    Ok(())
}
fn invalid_retained_projection(item:&Value,message:String)->Value {
    // This is a disabled view only, not a newly persisted descriptor. Avoid
    // passing malformed route, prompt, parameters or unknown fields to UI.
    json!({"version":1,"id":item["id"],"name":item["packageName"],"packageName":item["packageName"],
        "description":"Retained Skill descriptor needs review; original data was not changed.",
        "origin":item["origin"],"builtinId":item["builtinId"],"revision":item["revision"],"treeHash":item["treeHash"],
        "route":null,"parameters":[],"enabled":false,"requiresAgent":true,"writesZotero":false,
        "status":"invalid","validation":{"ok":false,"errors":[message],"warnings":[]},"storage":"builtin"})
}

struct Snapshot {
    item: Value,
    manifest: TreeManifest,
    relative_root: Option<String>,
    files: BTreeMap<String, Vec<u8>>,
    external_root: Option<PathBuf>,
}
impl Snapshot {
    fn bytes(&self,vault:&Path,path:&str)->CoreResult<Vec<u8>> {
        let relative=managed_files::safe_relative_path(path)?;
        let entry=self.manifest.entries.iter().find(|entry|entry.relative_path==path&&entry.kind==EntryKind::File).ok_or("Skill 包内文件不存在。")?;
        let bytes=if let Some(root)=&self.external_root {
            managed_files::read_file_verified(&root.join(relative),entry.sha256.as_deref().ok_or("Skill 文件缺少哈希。")?,entry.bytes)?
        }else if let Some(root)=&self.relative_root {
            let source=vault.join(managed_files::safe_relative_path(root)?).join(relative);
            managed_files::read_file_verified(&source,entry.sha256.as_deref().ok_or("Skill 文件缺少哈希。")?,entry.bytes)?
        }else{self.files.get(path).cloned().ok_or("内置 Skill 文件缺失。")?};
        if bytes.len() as u64!=entry.bytes || Some(hash(&bytes))!=entry.sha256 { return Err("Skill 文件已变化，当前版本已保留。".into()); }
        Ok(bytes)
    }
    fn verify(&self,vault:&Path)->CoreResult<()> {
        self.manifest.validate()?;
        if let Some(root)=&self.external_root {managed_files::verify_tree(root,&self.manifest)?;}
        else if let Some(root)=&self.relative_root {managed_files::verify_tree(&vault.join(managed_files::safe_relative_path(root)?),&self.manifest)?;}
        else {for entry in &self.manifest.entries {if entry.kind==EntryKind::File {self.bytes(vault,&entry.relative_path)?;}}}
        if !self.item.is_null() {
            retained_descriptor(&self.item)?;
            let actual=metadata(&self.bytes(vault,"SKILL.md")?)?;
            if self.item["metadata"]!=actual||self.item["packageName"]!=actual["name"]{return Err("Skill 元数据与保留说明不同，原版本已保留。".into());}
        }
        Ok(())
    }
}

fn builtin(skill_id:&str)->CoreResult<Option<Snapshot>> {
    let Some(mut item)=catalog::items()?.into_iter().find(|item|item["id"]==skill_id) else{return Ok(None)};
    let files=catalog::files(skill_id).ok_or("内置 Skill 包目录缺失。")?;
    let mut entries=vec![TreeEntry{relative_path:".".into(),kind:EntryKind::Directory,bytes:0,sha256:None}];
    let mut directories=BTreeSet::new();
    for path in files.keys() {
        let mut parent=path.rsplit_once('/').map(|(parent,_)|parent);
        while let Some(directory)=parent {
            directories.insert(directory.to_string());
            parent=directory.rsplit_once('/').map(|(parent,_)|parent);
        }
    }
    for directory in directories {entries.push(TreeEntry{relative_path:directory,kind:EntryKind::Directory,bytes:0,sha256:None});}
    for (path,bytes) in &files {entries.push(TreeEntry{relative_path:path.clone(),kind:EntryKind::File,bytes:bytes.len() as u64,sha256:Some(hash(bytes))});}
    let manifest=managed_files::manifest_for_entries(entries)?;
    let meta=metadata(files.get("SKILL.md").ok_or("内置 SKILL.md 缺失。")?)?;
    item["packageName"]=meta["name"].clone(); item["metadata"]=meta;
    item["origin"]=json!("builtin");item["builtinId"]=json!(skill_id);item["userOverride"]=json!(false);
    item["revision"]=json!(1);item["treeHash"]=json!(manifest.tree_hash);item["status"]=json!("ready");
    item["validation"]=json!({"ok":true,"errors":[],"warnings":[]});
    Ok(Some(Snapshot{item,manifest,relative_root:None,files,external_root:None}))
}

fn version(db:&Connection,skill_id:&str,revision:i64)->CoreResult<Option<Snapshot>> {
    let raw:Option<(String,String,String,String,String,String,Option<i64>)>=db.query_row(
        "SELECT manifest,data,tree_hash,relative_root,created_at,action,source_revision FROM skill_versions WHERE skill_id=?1 AND revision=?2",
        params![skill_id,revision],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?))).optional().map_err(|e|err("Skill 版本读取",e))?;
    raw.map(|(manifest,data,tree_hash,relative_root,created_at,action,source_revision)| {
        let manifest:TreeManifest=serde_json::from_str(&manifest).map_err(|e|err("Skill 版本清单损坏",e))?;
        manifest.validate()?;
        let item:Value=serde_json::from_str(&data).map_err(|e|err("Skill 元数据损坏",e))?;
        if item["version"]!=1 || item["id"]!=skill_id || item["revision"]!=revision || item["treeHash"]!=tree_hash || manifest.tree_hash!=tree_hash || item["createdAt"]!=created_at || item["action"]!=action || item["sourceRevision"].as_i64()!=source_revision || root_path(skill_id,&manifest,text(&item,"packageName"))?!=relative_root || !matches!(text(&item,"origin"),"builtin"|"imported"|"created") {
            return Err("Skill 版本身份或格式不一致，原版本已保留。".into());
        }
        Ok(Snapshot{item,manifest,relative_root:Some(relative_root),files:BTreeMap::new(),external_root:None})
    }).transpose()
}

fn current(db:&Connection,skill_id:&str,revision:Option<i64>)->CoreResult<Snapshot> {
    if let Some(snapshot)=lifecycle::shared_snapshot(db,skill_id,revision)? {return Ok(snapshot);}
    let record:Option<(String,Option<String>,i64,String)>=db.query_row("SELECT origin,builtin_id,current_revision,data FROM skill_packages WHERE id=?1",[skill_id],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).optional().map_err(|e|err("Skill 注册表读取",e))?;
    if let Some((origin,builtin_id,active,data))=record {
        let data:Value=serde_json::from_str(&data).map_err(|e|err("Skill 注册表损坏",e))?;
        if active<1 || data["version"]!=1 || data["id"]!=skill_id || data["origin"]!=origin || data["builtinId"].as_str()!=builtin_id.as_deref() || data["currentRevision"]!=active {return Err("Skill 注册表身份或版本不一致。".into());}
        let result=version(db,skill_id,revision.unwrap_or(active))?.ok_or("Skill 保留版本不存在。")?;
        if text(&result.item,"origin")!=origin || result.item["builtinId"].as_str()!=builtin_id.as_deref(){return Err("Skill 版本与注册表来源不同。".into());}
        Ok(result)
    }else{
        if revision.is_some_and(|revision|revision!=1){return Err("内置 Skill 只保留编译基线版本。".into());}
        builtin(skill_id)?.ok_or_else(||"没有找到此 Skill。".into())
    }
}

fn all(db:&Connection)->CoreResult<Vec<Snapshot>> {
    let mut ids:BTreeSet<String>=catalog::items()?.iter().filter_map(|item|item["id"].as_str().map(str::to_string)).collect();
    ids.extend(lifecycle::shared_ids(db)?);
    let mut statement=db.prepare("SELECT id FROM skill_packages ORDER BY id").map_err(|e|err("Skill 列表",e))?;
    for value in statement.query_map([],|row|row.get::<_,String>(0)).map_err(|e|err("Skill 列表",e))? {ids.insert(value.map_err(|e|err("Skill 列表",e))?);}
    ids.into_iter().map(|skill_id|current(db,&skill_id,None)).collect()
}

fn file_view(snapshot:&Snapshot,vault:&Path,entry:&TreeEntry,include_text:bool)->CoreResult<Value> {
    if entry.kind==EntryKind::Directory{return Ok(json!({"path":entry.relative_path,"kind":"directory","bytes":0,"sha256":null,"textStatus":"complete"}));}
    let (kind,status,content)=if entry.bytes>TEXT_LIMIT as u64 {("text","too-large",None)}else{
        let bytes=snapshot.bytes(vault,&entry.relative_path)?;
        match String::from_utf8(bytes) {
            Ok(value) if !value.chars().any(|value| value=='\0'||(value.is_control()&&!matches!(value,'\n'|'\r'|'\t'))) => ("text","complete",Some(value)),
            _=>("binary","binary",None),
        }
    };
    let mut value=json!({"path":entry.relative_path,"kind":kind,"bytes":entry.bytes,"sha256":entry.sha256,"textStatus":status});
    if include_text&&status=="complete"{value["text"]=json!(content);}
    Ok(value)
}

fn read_snapshot(snapshot:&Snapshot,vault:&Path,workspace:&str,path:Option<&str>)->CoreResult<Value> {
    snapshot.verify(vault)?;
    let instructions=String::from_utf8(snapshot.bytes(vault,"SKILL.md")?).map_err(|_|"SKILL.md 不是 UTF-8 文本。")?;
    let inventory=snapshot.manifest.entries.iter().map(|entry|file_view(snapshot,vault,entry,false)).collect::<CoreResult<Vec<_>>>()?;
    let file=if let Some(path)=path {
        managed_files::safe_relative_path(path)?;
        file_view(snapshot,vault,snapshot.manifest.entries.iter().find(|entry|entry.relative_path==path).ok_or("包内文件不存在。")?,true)?
    }else{Value::Null};
    let dependency_manifests=lifecycle::DEPENDENCY_FILES.into_iter().filter_map(|path|snapshot.manifest.entries.iter().find(|entry|entry.kind==EntryKind::File&&entry.relative_path==path)).map(|entry|{
        let value=file_view(snapshot,vault,entry,true)?;
        Ok(json!({"path":entry.relative_path,"sha256":entry.sha256,"content":value["text"],"status":if value["textStatus"]=="complete"{json!("not-installed")}else{value["textStatus"].clone()}}))
    }).collect::<CoreResult<Vec<_>>>()?;
    let dependencies=lifecycle::dependency_summary(dependency_manifests);
    let permissions=lifecycle::permissions(&snapshot.manifest,&snapshot.item["metadata"]);
    snapshot.verify(vault)?;
    let package_root=snapshot.external_root.as_ref().map(|root|root.to_string_lossy().into_owned()).or_else(||snapshot.relative_root.as_ref().map(|root|vault.join(root).to_string_lossy().into_owned()));
    Ok(json!({"workspaceId":workspace,"skill":snapshot.item,"packageRoot":package_root,"instructions":instructions,"manifest":snapshot.manifest,"inventory":inventory,"file":file,"dependencies":dependencies,"permissions":permissions,"readIdentity":{"workspaceId":workspace,"id":snapshot.item["id"],"revision":snapshot.item["revision"],"treeHash":snapshot.manifest.tree_hash}}))
}

#[cfg(test)]
mod dependency_read_tests {
    use super::*;
    #[test]
    fn retained_large_dependency_metadata_does_not_block_complete_skill_reading() {
        let main = b"---\nname: retained-dependency\ndescription: Retained package\n---\nComplete instructions.\n".to_vec();
        let files: BTreeMap<String, Vec<u8>> = BTreeMap::from([("SKILL.md".into(), main.clone()), ("requirements.txt".into(), vec![b'x'; TEXT_LIMIT + 1])]);
        let mut entries = vec![TreeEntry { relative_path:".".into(),kind:EntryKind::Directory,bytes:0,sha256:None }];
        for (path, bytes) in &files { entries.push(TreeEntry { relative_path:path.clone(),kind:EntryKind::File,bytes:bytes.len() as u64,sha256:Some(hash(bytes)) }); }
        let snapshot = Snapshot { item:json!({"metadata":metadata(&main).unwrap(),"packageName":"retained-dependency"}),manifest:managed_files::manifest_for_entries(entries).unwrap(),relative_root:None,files,external_root:None };
        let temp = tempfile::tempdir().unwrap();
        let read = read_snapshot(&snapshot, temp.path(), "dependency-workspace", None).unwrap();
        assert_eq!(read["instructions"], String::from_utf8(main).unwrap());
        assert_eq!(read["dependencies"]["manifests"][0]["status"], "too-large");
        assert!(read["dependencies"]["manifests"][0]["content"].is_null());
        assert_eq!(read["dependencies"]["manifests"][0]["sha256"].as_str(), snapshot.manifest.entries.iter().find(|entry|entry.relative_path=="requirements.txt").unwrap().sha256.as_deref());
    }
}

fn item_for(meta:Value,skill_id:&str,origin:&str,builtin_id:Option<&str>,revision:i64,tree:&TreeManifest,action:&str,source_revision:Option<i64>)->CoreResult<Value> {
    item_for_with_retained(meta,skill_id,origin,builtin_id,revision,tree,action,source_revision,None)
}

// Only callers holding a verified retained snapshot may preserve a historical
// builtin descriptor when the public catalog does not ship that asset.
fn item_for_with_retained(meta:Value,skill_id:&str,origin:&str,builtin_id:Option<&str>,revision:i64,tree:&TreeManifest,action:&str,source_revision:Option<i64>,retained:Option<&Value>)->CoreResult<Value> {
    let mut item=if let Some(retained)=retained.filter(|_|builtin_id.is_some()) {
        if origin!="builtin" || retained["version"]!=1 || retained["id"]!=skill_id
            || retained["origin"]!=origin || retained["builtinId"].as_str()!=builtin_id {
            return Err("Retained Skill identity does not match its registered origin.".into());
        }
        retained_descriptor(retained)?;
        // Copy only validated catalog-facing fields. The existing callers
        // attach provenance/upstream/adapter from their verified snapshots.
        let mut descriptor=json!({});
        for key in ["name","description","enabled","route","parameters","requiresAgent","writesZotero","prompt","author","repository","category"] {
            if let Some(value)=retained.get(key){descriptor[key]=value.clone();}
        }
        descriptor
    }else if let Some(builtin_id)=builtin_id {builtin(builtin_id)?.ok_or("内置覆盖来源不存在。")?.item}else{
        json!({"id":skill_id,"name":meta["name"],"description":meta["description"],"enabled":true,"route":{"type":"agent","operation":skill_id},"parameters":[],"requiresAgent":true,"writesZotero":false})
    };
    item["version"]=json!(1);item["id"]=json!(skill_id);item["packageName"]=meta["name"].clone();item["metadata"]=meta;
    item["origin"]=json!(origin);item["builtinId"]=json!(builtin_id);item["userOverride"]=json!(builtin_id.is_some()&&revision>1);
    item["revision"]=json!(revision);item["treeHash"]=json!(tree.tree_hash);item["createdAt"]=json!(now());item["action"]=json!(action);item["sourceRevision"]=json!(source_revision);
    item["status"]=json!("ready");item["validation"]=json!({"ok":true,"errors":[],"warnings":[]});
    Ok(item)
}

fn register(db:&Connection,item:&Value,tree:&TreeManifest)->CoreResult<()> {
    let skill_id=text(item,"id");let revision=item["revision"].as_i64().ok_or("Skill 激活版本无效。")?;
    let relative=root_path(skill_id,tree,text(item,"packageName"))?;
    db.execute("INSERT INTO skill_versions(skill_id,revision,tree_hash,relative_root,manifest,data,created_at,action,source_revision) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![skill_id,revision,tree.tree_hash,relative,serde_json::to_string(tree).map_err(|e|err("Skill 清单保存",e))?,item.to_string(),text(item,"createdAt"),text(item,"action"),item["sourceRevision"].as_i64()]).map_err(|e|err("保存不可变 Skill 版本",e))?;
    let record=json!({"version":1,"id":skill_id,"origin":item["origin"],"builtinId":item["builtinId"],"currentRevision":revision});
    db.execute("INSERT INTO skill_packages(id,origin,builtin_id,current_revision,data) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET current_revision=excluded.current_revision,data=excluded.data",params![skill_id,text(item,"origin"),item["builtinId"].as_str(),revision,record.to_string()]).map_err(|e|err("激活 Skill 版本",e))?;
    Ok(())
}

fn publish_snapshot(vault:&Path,snapshot:&Snapshot,skill_id:&str)->CoreResult<()> {
    snapshot.verify(vault)?;
    let staging=vault.join(".managed-staging").join(id("skill-tree"));
    if let Some(root)=&snapshot.relative_root {managed_files::copy_tree_verified(&vault.join(managed_files::safe_relative_path(root)?),&staging,&snapshot.manifest)?;}
    else{
        managed_files::reject_reparse(&staging)?;
        fs::create_dir_all(&staging).map_err(|e|err("创建 Skill 基线副本",e))?;
        for entry in &snapshot.manifest.entries {
            if entry.kind==EntryKind::Directory {fs::create_dir_all(staging.join(managed_files::safe_relative_path(&entry.relative_path)?)).map_err(|e|err("保存 Skill 目录",e))?;}
            else{managed_files::write_file_verified(&staging.join(managed_files::safe_relative_path(&entry.relative_path)?),&snapshot.bytes(vault,&entry.relative_path)?,entry.sha256.as_deref().ok_or("Skill 文件哈希缺失。")?)?;}
        }
    }
    let target=vault.join(root_path(skill_id,&snapshot.manifest,text(&snapshot.item,"packageName"))?);
    managed_files::publish_immutable(&staging,&target,&snapshot.manifest)?;
    Ok(())
}

fn preserve_builtin(db:&Connection,vault:&Path,skill_id:&str)->CoreResult<()> {
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM skill_packages WHERE id=?1)",[skill_id],|row|row.get(0)).map_err(|e|err("Skill 基线检查",e))?;
    if !exists {
        let baseline=builtin(skill_id)?.ok_or("Skill 内置基线不存在。")?;
        publish_snapshot(vault,&baseline,skill_id)?;
        let item=item_for(baseline.item["metadata"].clone(),skill_id,"builtin",Some(skill_id),1,&baseline.manifest,"baseline",None)?;
        register(db,&item,&baseline.manifest)?;
    }
    Ok(())
}

fn check_guard(snapshot:&Snapshot,args:&Value)->CoreResult<()> {
    if args["expectedRevision"]!=snapshot.item["revision"]||args["expectedTreeHash"]!=snapshot.item["treeHash"] {return Err("Skill 当前版本已变化，请重新读取并审核。".into());}
    Ok(())
}

pub(crate) fn validate_proposal(value:&Value,target:&Value)->CoreResult<()> {
    let object=value.as_object().ok_or("Skill 提案必须为对象。")?;
    if object.keys().any(|key|!["kind","mode","after","explanation"].contains(&key.as_str())) {return Err("Skill 提案包含模型无权设置的字段。".into());}
    if value["kind"]!="skill"||value["mode"]!=target["mode"]||!value["explanation"].is_string(){return Err("Skill 提案类型或解释无效。".into());}
    let after=value["after"].as_object().ok_or("Skill 提案缺少 after 对象。")?;
    if after.len()!=1||!after.contains_key("files"){return Err("Skill 提案 after 仅支持完整 files 操作列表。".into());}
    let files=after["files"].as_array().filter(|files|!files.is_empty()&&files.len()<=10_000).ok_or("Skill 提案文件列表为空或超限。")?;
    let read_files=target["before"]["readFiles"].as_array();
    let mut paths=BTreeSet::new();
    let mut total=0usize;
    let mut writes_main=false;
    for file in files {
        let object=file.as_object().ok_or("Skill 文件操作必须为对象。")?;
        if object.keys().any(|key|!["path","operation","expectedFileHash","content"].contains(&key.as_str())){return Err("Skill 文件操作包含未支持的字段。".into());}
        let path=text(file,"path");managed_files::safe_relative_path(path)?;
        if path=="."||!paths.insert(path.to_lowercase()){return Err("Skill 文件操作路径重复或指向根目录。".into());}
        let old=target["before"]["manifest"]["entries"].as_array().and_then(|entries|entries.iter().find(|entry|entry["relativePath"]==path));
        if old.is_some_and(|entry|entry["kind"]!="file"){return Err("Skill 提案不能把已有目录改为文件。".into());}
        if let Some(old)=old {
            let read=read_files.and_then(|files|files.iter().find(|read|read["path"]==path&&read["sha256"]==old["sha256"]&&read["textStatus"]=="complete")).ok_or("模型不能修改尚未读取的文件或二进制文件。")?;
            if file["expectedFileHash"]!=read["sha256"]{return Err("Skill 修改文件缺少正确的原文件哈希。".into());}
        }else if !file["expectedFileHash"].is_null(){return Err("Skill 新文件不能声称已有文件哈希。".into());}
        match text(file,"operation") {
            "write"=>{
                let content=file["content"].as_str().ok_or("Skill 写入需包含完整 UTF-8 文本。")?;
                if content.len()>TEXT_LIMIT{return Err("Skill 提案单文件超过 2MB，未截断保存。".into());}
                total=total.checked_add(content.len()).ok_or("Skill 提案大小溢出。")?;
                if total>4*1024*1024{return Err("Skill 提案正文超过 4MB。".into());}
                if path=="SKILL.md"{metadata(content.as_bytes())?;writes_main=true;}
            },
            "delete"=>{if old.is_none()||file.get("content").is_some(){return Err("Skill 删除需为已读取的原文件，且不能带写入正文。".into());}},
            _=>return Err("Skill 文件操作仅支持 write 或 delete。".into()),
        }
        if path=="SKILL.md"&&file["operation"]=="delete"{return Err("Skill 提案不能删除主说明文件。".into());}
    }
    if target["mode"]=="create"&&!writes_main{return Err("创建 Skill 需提供完整 SKILL.md。".into());}
    Ok(())
}

struct ProposalPlan {manifest:TreeManifest,metadata:Value,changes:Vec<Value>,unchanged:Vec<Value>,writes:BTreeMap<String,Vec<u8>>,base:Option<Snapshot>}

impl Core {
    pub(crate) fn skill_target_before(&self,db:&Connection,target:&Value,origin:&Value)->CoreResult<Value> {
        if target["kind"]!="skill"{return Err("Skill 修改目标类型无效。".into());}
        let object=target.as_object().ok_or("Skill 修改目标必须为对象。")?;
        if target["mode"]=="create" {
            if object.keys().any(|key|!["kind","mode"].contains(&key.as_str())){return Err("创建 Skill 的目标不能指定模型身份或文件来源。".into());}
            return Ok(json!({"kind":"skill","mode":"create","id":id("skill"),"before":null,"beforeFingerprint":fingerprint(&Value::Null)}));
        }
        if target["mode"]!="update"||object.keys().any(|key|!["kind","mode","id","expectedRevision","expectedTreeHash","readFiles"].contains(&key.as_str())){return Err("Skill 编辑目标字段无效。".into());}
        let skill_id=required_id(target,"id")?;
        if origin["objectId"].is_string()&&origin["objectId"]!=skill_id{return Err("Skill 编辑目标与模块来源不同。".into());}
        let snapshot=current(db,skill_id,None)?;check_guard(&snapshot,target)?;snapshot.verify(&self.paths.vault_dir)?;
        if snapshot.external_root.is_some(){return Err("共享 Skill 需先复制为 Workbench 私有包，再审核编辑；未写入外部来源。".into());}
        let supplied=target["readFiles"].as_array().filter(|files|!files.is_empty()).ok_or("Skill 编辑前需要读取完整说明与拟改文本。")?;
        let mut seen=BTreeSet::new();let mut read_files=Vec::new();
        for read in supplied {
            let object=read.as_object().ok_or("Skill 已读文件需为对象。")?;
            if object.keys().any(|key|!["path","sha256","bytes","textStatus","text"].contains(&key.as_str())){return Err("Skill 已读文件包含未知字段。".into());}
            let path=text(read,"path");managed_files::safe_relative_path(path)?;
            if !seen.insert(path.to_lowercase()){return Err("Skill 已读文件重复。".into());}
            let entry=snapshot.manifest.entries.iter().find(|entry|entry.relative_path==path&&entry.kind==EntryKind::File).ok_or("Skill 已读文件不存在。")?;
            let actual=file_view(&snapshot,&self.paths.vault_dir,entry,true)?;
            if actual["textStatus"]!="complete"||read["textStatus"]!="complete"||actual["sha256"]!=read["sha256"]||actual["bytes"]!=read["bytes"]||actual["text"]!=read["text"]{return Err("Skill 已读文件正文、大小或哈希与冻结版本不同。".into());}
            read_files.push(json!({"path":path,"sha256":actual["sha256"],"bytes":actual["bytes"],"textStatus":"complete","text":actual["text"]}));
        }
        if !seen.contains("skill.md"){return Err("Skill 编辑需先读取完整 SKILL.md。".into());}
        read_files.sort_by(|first,second|text(first,"path").cmp(text(second,"path")));
        let inventory=snapshot.manifest.entries.iter().map(|entry|file_view(&snapshot,&self.paths.vault_dir,entry,false)).collect::<CoreResult<Vec<_>>>()?;
        snapshot.verify(&self.paths.vault_dir)?;
        let before=json!({"skill":snapshot.item,"manifest":snapshot.manifest,"inventory":inventory,"readFiles":read_files});
        Ok(json!({"kind":"skill","mode":"update","id":skill_id,"before":before,"beforeFingerprint":fingerprint(&before)}))
    }
    fn skill_proposal_plan(&self,db:&Connection,target:&Value,proposal:&Value)->CoreResult<ProposalPlan> {
        let source=json!({"kind":proposal["kind"],"mode":proposal["mode"],"after":proposal["after"],"explanation":proposal["explanation"]});
        validate_proposal(&source,target)?;
        let base=if target["mode"]=="update" {
            let frozen=self.skill_target_before(db,&json!({"kind":"skill","mode":"update","id":target["id"],"expectedRevision":target["before"]["skill"]["revision"],"expectedTreeHash":target["before"]["skill"]["treeHash"],"readFiles":target["before"]["readFiles"]}),&json!({}))?;
            if frozen["before"]!=target["before"]{return Err("Skill 完整原包或已读快照已变化，旧提案未覆盖它。".into());}
            Some(current(db,required_id(target,"id")?,None)?)
        }else {
            let skill_id=required_id(target,"id")?;
            let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM skill_packages WHERE id=?1)",[skill_id],|row|row.get(0)).map_err(|e|err("Skill 创建身份核验",e))?;
            if exists||builtin(skill_id)?.is_some(){return Err("Skill 创建身份已被使用，未覆盖原包。".into());}
            None
        };
        let mut entries=base.as_ref().map(|snapshot|snapshot.manifest.entries.clone()).unwrap_or_else(||vec![TreeEntry{relative_path:".".into(),kind:EntryKind::Directory,bytes:0,sha256:None}]);
        let mut writes=BTreeMap::new();let mut changes=Vec::new();let mut changed=BTreeSet::new();
        for file in proposal["after"]["files"].as_array().ok_or("Skill 提案文件列表无效。")? {
            let path=text(file,"path");changed.insert(path.to_string());
            let before=if let Some(snapshot)=&base {
                if let Some(entry)=snapshot.manifest.entries.iter().find(|entry|entry.relative_path==path){file_view(snapshot,&self.paths.vault_dir,entry,true)?}else{Value::Null}
            }else{Value::Null};
            entries.retain(|entry|entry.relative_path!=path);
            let after=if file["operation"]=="write" {
                let bytes=text(file,"content").as_bytes().to_vec();
                let digest=hash(&bytes);
                entries.push(TreeEntry{relative_path:path.into(),kind:EntryKind::File,bytes:bytes.len() as u64,sha256:Some(digest.clone())});
                let mut parent=path.rsplit_once('/').map(|(parent,_)|parent);
                while let Some(directory)=parent {
                    if let Some(entry)=entries.iter().find(|entry|entry.relative_path.eq_ignore_ascii_case(directory)) {
                        if entry.kind!=EntryKind::Directory||entry.relative_path!=directory{return Err("Skill 新文件父路径与原文件或大小写冲突。".into());}
                    }else{entries.push(TreeEntry{relative_path:directory.into(),kind:EntryKind::Directory,bytes:0,sha256:None});}
                    parent=directory.rsplit_once('/').map(|(parent,_)|parent);
                }
                writes.insert(path.to_string(),bytes.clone());
                json!({"text":text(file,"content"),"sha256":digest,"bytes":bytes.len(),"textStatus":"complete"})
            }else{Value::Null};
            changes.push(json!({"path":path,"operation":file["operation"],"before":before,"after":after}));
        }
        let manifest=managed_files::manifest_for_entries(entries)?;
        if manifest.entries.len()>limits().max_entries||manifest.entries.iter().any(|entry|entry.relative_path.split('/').count()>limits().max_depth||entry.bytes>limits().max_file_bytes)||manifest.entries.iter().map(|entry|entry.bytes).sum::<u64>()>limits().max_total_bytes{return Err("Skill 提案完整包超过导入限制。".into());}
        let main=if let Some(bytes)=writes.get("SKILL.md"){bytes.clone()}else{base.as_ref().ok_or("Skill 新包缺少说明。")?.bytes(&self.paths.vault_dir,"SKILL.md")?};
        let metadata=metadata(&main)?;
        let unchanged=if let Some(snapshot)=&base {
            snapshot.manifest.entries.iter().filter(|entry|!changed.contains(&entry.relative_path)).map(|entry|file_view(snapshot,&self.paths.vault_dir,entry,false)).collect::<CoreResult<Vec<_>>>()?
        }else{Vec::new()};
        Ok(ProposalPlan{manifest,metadata,changes,unchanged,writes,base})
    }
    pub(crate) fn skill_proposal_preview_in_transaction(&self,db:&Connection,target:&Value,proposal:&Value)->CoreResult<Value> {
        let plan=self.skill_proposal_plan(db,target,proposal)?;
        Ok(json!({"targetRevision":target["before"]["skill"]["revision"],"targetTreeHash":target["before"]["skill"]["treeHash"],"validation":{"ok":true,"errors":[],"warnings":[]},"changes":plan.changes,"unchanged":plan.unchanged,"manifest":plan.manifest,"metadata":plan.metadata}))
    }
    pub(crate) fn skill_proposal_apply_in_transaction(&self,db:&Connection,target:&Value,proposal:&Value)->CoreResult<Value> {
        let plan=self.skill_proposal_plan(db,target,proposal)?;
        let skill_id=required_id(target,"id")?;
        let (origin,builtin_id,revision)=if let Some(base)=&plan.base {
            if base.item["origin"]=="builtin"{preserve_builtin(db,&self.paths.vault_dir,skill_id)?;}
            (text(&base.item,"origin").to_string(),base.item["builtinId"].as_str().map(str::to_string),base.item["revision"].as_i64().ok_or("Skill 当前版本无效。")?+1)
        }else{("created".into(),None,1)};
        let mut item=item_for_with_retained(plan.metadata,skill_id,&origin,builtin_id.as_deref(),revision,&plan.manifest,if plan.base.is_some(){"edit"}else{"create"},None,plan.base.as_ref().map(|base|&base.item))?;
        if let Some(base)=&plan.base {lifecycle::inherit_metadata(&mut item,&base.item,true);}
        let staging=self.paths.vault_dir.join(".managed-staging").join(id("skill-proposal"));
        managed_files::reject_reparse(&staging)?;fs::create_dir_all(&staging).map_err(|e|err("创建 Skill 提案副本",e))?;
        for entry in &plan.manifest.entries {
            let path=staging.join(managed_files::safe_relative_path(&entry.relative_path)?);
            if entry.kind==EntryKind::Directory{fs::create_dir_all(path).map_err(|e|err("保存 Skill 提案目录",e))?;continue;}
            if let Some(bytes)=plan.writes.get(&entry.relative_path){managed_files::write_file_verified(&path,bytes,entry.sha256.as_deref().ok_or("Skill 新文件哈希缺失。")?)?;}
            else{
                let base=plan.base.as_ref().ok_or("Skill 提案保留文件缺少来源。")?;
                if let Some(root)=&base.relative_root{managed_files::copy_file_verified(&self.paths.vault_dir.join(managed_files::safe_relative_path(root)?).join(managed_files::safe_relative_path(&entry.relative_path)?),&path,entry.sha256.as_deref().ok_or("Skill 原文件哈希缺失。")?,entry.bytes)?;}
                else{managed_files::write_file_verified(&path,&base.bytes(&self.paths.vault_dir,&entry.relative_path)?,entry.sha256.as_deref().ok_or("Skill 原文件哈希缺失。")?)?;}
            }
        }
        if let Some(base)=&plan.base{base.verify(&self.paths.vault_dir)?;}
        managed_files::verify_tree(&staging,&plan.manifest)?;
        managed_files::publish_immutable(&staging,&self.paths.vault_dir.join(root_path(skill_id,&plan.manifest,text(&item,"packageName"))?),&plan.manifest)?;
        register(db,&item,&plan.manifest)?;
        Ok(item)
    }
}

#[derive(Clone,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct ImportPreview {format_version:u32,workspace_id:String,source_dir:String,source_tree_hash:String,manifest:TreeManifest,target_guard:Value,#[serde(default)] source:Value,#[serde(default)] provenance:Value}

fn duplicates(db:&Connection,package_name:&str,tree_hash:&str)->CoreResult<Vec<Value>> {
    let mut values=Vec::new();
    for snapshot in all(db)? {
        if snapshot.item["packageName"]!=package_name&&snapshot.manifest.tree_hash!=tree_hash{continue;}
        let resolutions=if snapshot.item["origin"]=="builtin" {
            if snapshot.item["userOverride"]==true {vec!["reuse-existing","create-copy","replace-user"]}else{vec!["reuse-existing","create-copy","create-user-override"]}
        }else{vec!["reuse-existing","create-copy","replace-user"]};
        values.push(json!({"id":snapshot.item["id"],"name":snapshot.item["name"],"origin":snapshot.item["origin"],"revision":snapshot.item["revision"],"treeHash":snapshot.item["treeHash"],"resolutions":resolutions}));
    }
    Ok(values)
}

pub(crate) fn retained_trees(db:&Connection)->CoreResult<Vec<ManagedTreeRef>> {
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='skill_versions')",[],|row|row.get(0)).map_err(|e|err("Skill 保留版本检查",e))?;
    if !exists {
        let packages:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='skill_packages')",[],|row|row.get(0)).map_err(|e|err("Skill 注册表检查",e))?;
        if packages{return Err("Skill 存储结构不完整。".into());}
        return Ok(Vec::new());
    }
    if !schema_complete(db)?{return Err("Skill 存储结构不完整。".into());}
    all(db)?;
    let mut statement=db.prepare("SELECT skill_id,revision FROM skill_versions ORDER BY skill_id,revision").map_err(|e|err("Skill 保留版本读取",e))?;
    let ids=statement.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,i64>(1)?))).map_err(|e|err("Skill 保留版本读取",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("Skill 保留版本读取",e))?;
    let mut trees=ids.into_iter().map(|(skill_id,revision)|{
        let snapshot=current(db,&skill_id,Some(revision))?;
        Ok(ManagedTreeRef{domain:"skills".into(),owner_id:skill_id,version:revision.to_string(),relative_root:snapshot.relative_root.ok_or("Skill 注册版本缺少目录。")?,manifest:snapshot.manifest})
    }).collect::<CoreResult<Vec<_>>>()?;
    trees.extend(lifecycle::trash_trees(db)?);Ok(trees)
}

impl Core {
    fn skill_workspace(&self,args:&Value)->CoreResult<String> {
        let workspace=crate::workspace_id(&self.root);
        if args.get("workspaceId").is_some_and(|value|value.as_str()!=Some(&workspace)){return Err("Skill 请求属于另一工作区。".into());}
        Ok(workspace)
    }
    pub(crate) fn skill_ops(&self,op:&str,args:&Value)->Option<CoreResult<Value>> {
        if let Some(result)=self.skill_lifecycle_ops(op,args){return Some(result);}
        Some(match op {
            "skills.list"=>self.skill_list(args),
            "skills.read"=>self.skill_read(args),
            "skills.import.preview"=>self.skill_import_preview(args),
            "skills.import.confirm"=>self.skill_import_confirm(args),
            "skills.versions.list"=>self.skill_versions(args),
            "skills.versions.restore"=>self.skill_restore(args),
            _=>return None,
        })
    }
    fn skill_list(&self,args:&Value)->CoreResult<Value> {
        let workspace=self.skill_workspace(args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let mut items=Vec::new();
        for mut snapshot in all(&db)? {
            if lifecycle::is_removed(&db,text(&snapshot.item,"id"))?{continue;}
            if let Err(message)=retained_descriptor(&snapshot.item) {
                items.push(invalid_retained_projection(&snapshot.item,message));
                continue;
            }
            if let Err(message)=snapshot.verify(&self.paths.vault_dir){snapshot.item["status"]=json!(if snapshot.external_root.as_ref().is_some_and(|root|!root.is_dir()){"source-missing"}else if snapshot.external_root.is_some(){"source-changed"}else{"invalid"});snapshot.item["validation"]=json!({"ok":false,"errors":[message],"warnings":[]});}
            lifecycle::decorate(&mut snapshot.item);
            lifecycle::apply_adapter(&db,&mut snapshot.item)?;
            items.push(snapshot.item);
        }
        Ok(json!({"workspaceId":workspace,"items":items}))
    }
    fn skill_read(&self,args:&Value)->CoreResult<Value> {
        let workspace=self.skill_workspace(args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        if lifecycle::is_removed(&db,required_id(args,"id")?)?{return Err("此 Skill 已移除登记；保留的私有版本与外部来源未删除。".into());}
        let revision=args.get("revision").map(|value|value.as_i64().filter(|revision|*revision>0).ok_or("Skill revision 无效。")).transpose()?;
        let mut snapshot=current(&db,required_id(args,"id")?,revision)?;
        lifecycle::decorate(&mut snapshot.item);lifecycle::apply_adapter(&db,&mut snapshot.item)?;
        read_snapshot(&snapshot,&self.paths.vault_dir,&workspace,args["path"].as_str())
    }
    fn skill_import_preview(&self,args:&Value)->CoreResult<Value> {
        let workspace=self.skill_workspace(args)?;
        let prepared=lifecycle::prepare_source(self,args)?;
        let source=prepared.as_ref().map(|source|source.root.clone()).unwrap_or_else(||PathBuf::from(text(args,"sourceDir")));
        if !source.is_absolute()||!source.is_dir(){return Err("请选择包含 SKILL.md 的完整本地目录。".into());}
        managed_files::reject_overlapping_paths(&source,&self.paths.vault_dir.join(".managed-staging"))?;
        managed_files::reject_reparse(&source)?;
        let source=fs::canonicalize(&source).map_err(|e|err("确认 Skill 来源目录",e))?;
        let tree=managed_files::scan_tree(&source,&limits())?;
        let source_snapshot=Snapshot{item:Value::Null,manifest:tree.clone(),relative_root:None,files:tree.entries.iter().filter(|entry|entry.kind==EntryKind::File).map(|entry|{
            let bytes=managed_files::read_file_verified(&source.join(managed_files::safe_relative_path(&entry.relative_path)?),entry.sha256.as_deref().ok_or("Skill 文件缺少哈希。")?,entry.bytes)?;
            Ok((entry.relative_path.clone(),bytes))
        }).collect::<CoreResult<_>>()?,external_root:None};
        source_snapshot.verify(&self.paths.vault_dir)?;
        let meta=source_snapshot.bytes(&self.paths.vault_dir,"SKILL.md").and_then(|bytes|metadata(&bytes));
        let (meta,validation)=match meta {Ok(meta)=>(meta,json!({"ok":true,"errors":[],"warnings":[]})),Err(message)=>(Value::Null,json!({"ok":false,"errors":[message],"warnings":[]}))};
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let duplicates=duplicates(&db,text(&meta,"name"),&tree.tree_hash)?;
        let provenance=lifecycle::provenance(prepared.as_ref(),&source,&meta,&tree)?;
        let source_descriptor=prepared.map(|source|source.descriptor).unwrap_or_else(||json!({"kind":"directory","path":source.to_string_lossy(),"mode":"managed"}));
        let preview=ImportPreview{format_version:1,workspace_id:workspace,source_dir:source.to_string_lossy().into_owned(),source_tree_hash:tree.tree_hash.clone(),manifest:tree,target_guard:json!(duplicates),source:source_descriptor.clone(),provenance:provenance.clone()};
        let preview=serde_json::to_value(preview).map_err(|e|err("Skill 导入预览",e))?;
        let inventory=source_snapshot.manifest.entries.iter().map(|entry|file_view(&source_snapshot,&self.paths.vault_dir,entry,false)).collect::<CoreResult<Vec<_>>>()?;
        managed_files::verify_tree(&source,&source_snapshot.manifest)?;
        Ok(json!({"previewFingerprint":fingerprint(&preview),"preview":preview,"inventory":inventory,"metadata":meta,"validation":validation,"duplicates":duplicates,"source":source_descriptor,"provenance":provenance,"dependencies":lifecycle::dependencies(&source)?,"permissions":lifecycle::permissions(&source_snapshot.manifest,&meta)}))
    }
    fn skill_import_confirm(&self,args:&Value)->CoreResult<Value> {
        let workspace=self.skill_workspace(args)?;
        if args["confirmed"]!=true{return Err("请审核完整导入预览后确认。".into());}
        let preview:ImportPreview=serde_json::from_value(args["preview"].clone()).map_err(|e|err("Skill 导入预览格式",e))?;
        if preview.format_version!=1||preview.workspace_id!=workspace||preview.source_tree_hash!=preview.manifest.tree_hash||args["previewFingerprint"]!=fingerprint(&args["preview"]){return Err("Skill 导入预览身份或指纹已变化。".into());}
        preview.manifest.validate()?;
        lifecycle::validate_prepared_source(&preview)?;
        let source=PathBuf::from(&preview.source_dir);
        if !source.is_absolute()||!source.is_dir(){return Err("原 Skill 来源目录已不可用。".into());}
        managed_files::reject_overlapping_paths(&source,&self.paths.vault_dir.join(".managed-staging"))?;
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("Skill 导入事务",e))?;
        managed_files::verify_tree(&source,&preview.manifest)?;
        let main=preview.manifest.entries.iter().find(|entry|entry.relative_path=="SKILL.md"&&entry.kind==EntryKind::File).ok_or("Skill 缺少主说明文件。")?;
        let meta=metadata(&managed_files::read_file_verified(&source.join("SKILL.md"),main.sha256.as_deref().ok_or("Skill 主说明哈希缺失。")?,main.bytes)?)?;
        let actual_duplicates=duplicates(&tx,text(&meta,"name"),&preview.manifest.tree_hash)?;
        if preview.target_guard!=json!(actual_duplicates){return Err("Skill 冲突对象已变化，请重新预览。".into());}
        let resolution=&args["resolution"];let kind=text(resolution,"kind");
        let (skill_id,origin,builtin_id,revision,retained)=if kind=="create-copy" {(id("skill"),"imported".to_string(),None,1,None)}else{
            let target_id=required_id(resolution,"targetId")?;
            let duplicate=actual_duplicates.iter().find(|item|item["id"]==target_id).ok_or("导入目标不在已审核的冲突列表。")?;
            if !duplicate["resolutions"].as_array().is_some_and(|values|values.iter().any(|value|value==kind)){return Err("此冲突不支持所选解决方式。".into());}
            let target=current(&tx,target_id,None)?;check_guard(&target,resolution)?;target.verify(&self.paths.vault_dir)?;
            if kind=="reuse-existing" {
                if target.manifest!=preview.manifest{return Err("两个完整 Skill 包不同，不能复用已有包。".into());}
                return Ok(json!({"skill":target.item,"reused":true,"localSaved":true}));
            }
            if !matches!(kind,"replace-user"|"create-user-override"){return Err("Skill 导入冲突处理方式无效。".into());}
            if target.item["origin"]=="builtin"{preserve_builtin(&tx,&self.paths.vault_dir,target_id)?;}
            (target_id.to_string(),text(&target.item,"origin").to_string(),target.item["builtinId"].as_str().map(str::to_string),target.item["revision"].as_i64().ok_or("Skill 版本无效。")?+1,Some(target.item))
        };
        let mut item=item_for_with_retained(meta,&skill_id,&origin,builtin_id.as_deref(),revision,&preview.manifest,"import",None,retained.as_ref())?;
        item["provenance"]=preview.provenance.clone();item["upstream"]=preview.source.clone();item["adapter"]=Value::Null;
        let staging=self.paths.vault_dir.join(".managed-staging").join(id("skill-import"));
        managed_files::copy_tree_verified(&source,&staging,&preview.manifest)?;
        managed_files::publish_immutable(&staging,&self.paths.vault_dir.join(root_path(&skill_id,&preview.manifest,text(&item,"packageName"))?),&preview.manifest)?;
        register(&tx,&item,&preview.manifest)?;
        tx.commit().map_err(|e|err("Skill 导入提交",e))?;
        Ok(json!({"skill":item,"localSaved":true,"reused":false}))
    }
    fn skill_versions(&self,args:&Value)->CoreResult<Value> {
        self.skill_workspace(args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let skill_id=required_id(args,"id")?;let active=current(&db,skill_id,None)?;
        if active.external_root.is_some(){return lifecycle::shared_versions(&db,&active);}
        let mut statement=db.prepare("SELECT revision FROM skill_versions WHERE skill_id=?1 ORDER BY revision DESC").map_err(|e|err("Skill 版本列表",e))?;
        let revisions=statement.query_map([skill_id],|row|row.get::<_,i64>(0)).map_err(|e|err("Skill 版本列表",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("Skill 版本列表",e))?;
        let mut items=Vec::new();
        for revision in if revisions.is_empty(){vec![1]}else{revisions} {
            let saved=current(&db,skill_id,Some(revision))?;
            items.push(json!({"revision":revision,"treeHash":saved.manifest.tree_hash,"createdAt":saved.item["createdAt"],"action":saved.item.get("action").cloned().unwrap_or(json!("baseline")),"sourceRevision":saved.item["sourceRevision"],"current":active.item["revision"]==revision}));
        }
        Ok(json!({"items":items}))
    }
    fn skill_restore(&self,args:&Value)->CoreResult<Value> {
        self.skill_workspace(args)?;
        if args["confirmed"]!=true{return Err("请审核完整版本差异后确认恢复。".into());}
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("Skill 恢复事务",e))?;
        let skill_id=required_id(args,"id")?;
        let active=current(&tx,skill_id,None)?;check_guard(&active,args)?;active.verify(&self.paths.vault_dir)?;
        if active.external_root.is_some(){return Err("共享登记未保存外部历史文件，不能恢复外部来源；请审核重新登记或复制为私有包。".into());}
        let from=args["fromRevision"].as_i64().filter(|value|*value>0).ok_or("Skill 恢复来源版本无效。")?;
        let retained=current(&tx,skill_id,Some(from))?;retained.verify(&self.paths.vault_dir)?;
        if active.relative_root.is_none(){preserve_builtin(&tx,&self.paths.vault_dir,skill_id)?;}
        publish_snapshot(&self.paths.vault_dir,&retained,skill_id)?;
        let mut item=item_for_with_retained(retained.item["metadata"].clone(),skill_id,text(&active.item,"origin"),active.item["builtinId"].as_str(),active.item["revision"].as_i64().ok_or("Skill 当前版本无效。")?+1,&retained.manifest,"restore",Some(from),Some(&retained.item))?;
        lifecycle::inherit_metadata(&mut item,&retained.item,false);
        register(&tx,&item,&retained.manifest)?;
        tx.commit().map_err(|e|err("Skill 版本恢复提交",e))?;
        Ok(json!({"skill":item,"localSaved":true,"restoredFromRevision":from}))
    }
}


#[cfg(test)]
mod retained_descriptor_contract_tests {
    use super::*;
    #[test]
    fn exact_core_route_identity_allowlist_and_parameter_shape() {
        let cases=[("literature-discovery","discovery.search",json!(["query"])),("evidence-synthesis","evidence.extract",json!(["paperIds","fields"])),("zotero-mineru-extract","mineru.index",json!(["paperId"])),("scheduled-literature-monitoring","tasks.create",json!(["name","query","frequency"]))];
        for (id,operation,parameters) in cases {
            let item=json!({"version":1,"id":id,"builtinId":id,"origin":"builtin","name":"Synthetic Core descriptor","description":"Synthetic fixture","enabled":true,"requiresAgent":false,"writesZotero":false,"userOverride":false,"status":"ready","validation":{"ok":true,"errors":[],"warnings":[]},"route":{"type":"core","operation":operation},"parameters":parameters});
            assert!(retained_descriptor(&item).is_ok());
            let mut wrong=item.clone();wrong["route"]["operation"]=json!("settings.set");assert!(retained_descriptor(&wrong).is_err());
            let mut wrong=item.clone();wrong["builtinId"]=json!("foreign");assert!(retained_descriptor(&wrong).is_err());
            let mut wrong=item.clone();wrong["parameters"]=json!([]);assert!(retained_descriptor(&wrong).is_err());
            let mut wrong=item.clone();wrong["route"]["type"]=json!("agent");wrong["requiresAgent"]=json!(true);assert!(retained_descriptor(&wrong).is_err());
        }
    }
}
