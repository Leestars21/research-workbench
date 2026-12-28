//! Explicit user operations for one public repository in one project execution directory.
use crate::{err, managed_files, model_runs::fingerprint, now, text, Core, CoreResult};
use base64::Engine;
use rusqlite::{params, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_REMOTE_BYTES: usize = 1024 * 1024;
const MAX_PROCESS_BYTES: usize = 128 * 1024;
const CLONE_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) struct RemoteRepository {
    pub(super) metadata: Value,
    pub(super) commit: String,
    pub(super) readme: Option<String>,
    pub(super) warnings: Vec<Value>,
}

fn repository_name(repository: &str) -> CoreResult<&str> {
    let (owner, name) = repository
        .split_once('/')
        .ok_or("仓库必须填写 owner/repo。")?;
    if [owner, name].iter().any(|part| {
        part.is_empty()
            || part.len() > 100
            || matches!(*part, "." | "..")
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    }) {
        return Err("公开仓库名称无效，请填写 owner/repo。".into());
    }
    let path = managed_files::safe_relative_path(name)?;
    if path.components().count() != 1 {
        return Err("仓库名称必须是一个安全的目录名称。".into());
    }
    Ok(name)
}

fn valid_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn github_json(client: &reqwest::blocking::Client, path: &str) -> CoreResult<Value> {
    let response = client
        .get(format!("https://api.github.com{path}"))
        .header(
            "User-Agent",
            concat!("ResearchWorkbench/", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|e| err("公开 GitHub 请求失败", e))?;
    if !response.status().is_success() {
        return Err(format!(
            "公开 GitHub 返回 HTTP {}，没有取得仓库资料；请检查来源、网络或限流后重新预览。",
            response.status()
        ));
    }
    let mut bytes = Vec::new();
    response
        .take((MAX_REMOTE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| err("GitHub 资料读取", e))?;
    if bytes.len() > MAX_REMOTE_BYTES {
        return Err("GitHub 资料超过 1 MiB，未使用截断资料。".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| err("GitHub 资料 JSON", e))
}

fn load_remote(repository: &str) -> CoreResult<RemoteRepository> {
    repository_name(repository)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| err("GitHub 连接", e))?;
    let metadata = github_json(&client, &format!("/repos/{repository}"))?;
    if metadata["private"] != false
        || !text(&metadata, "full_name").eq_ignore_ascii_case(repository)
    {
        return Err("来源没有确认是同一公开仓库，未继续克隆。".into());
    }
    let branch = text(&metadata, "default_branch");
    if branch.is_empty() {
        return Err("公开仓库没有默认分支或可用 HEAD。".into());
    }
    let encoded: String = url::form_urlencoded::byte_serialize(branch.as_bytes()).collect();
    let head = github_json(&client, &format!("/repos/{repository}/commits/{encoded}"))?;
    let commit = text(&head, "sha").to_string();
    if !valid_commit(&commit) {
        return Err("GitHub 没有返回有效的 HEAD commit。".into());
    }
    let response = client
        .get(format!(
            "https://api.github.com/repos/{repository}/readme?ref={commit}"
        ))
        .header("User-Agent", "ResearchWorkbench")
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|e| err("仓库 README 请求", e))?;
    let mut warnings = Vec::new();
    let readme = if response.status() == reqwest::StatusCode::NOT_FOUND {
        warnings.push(json!({"code":"readme-missing","message":"当前 commit 没有可读 README，论文关联保持待核实。"}));
        None
    } else {
        if !response.status().is_success() {
            return Err(format!(
                "仓库 README 返回 HTTP {}，请重新预览。",
                response.status()
            ));
        }
        let mut bytes = Vec::new();
        response
            .take((MAX_REMOTE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| err("README 读取", e))?;
        if bytes.len() > MAX_REMOTE_BYTES {
            return Err("README 超过读取预算，未使用截断资料。".into());
        }
        let body: Value = serde_json::from_slice(&bytes).map_err(|e| err("README JSON", e))?;
        if body["encoding"] != "base64" {
            return Err("README 编码未确认。".into());
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(text(&body, "content").replace(['\r', '\n'], ""))
            .map_err(|e| err("README 编码", e))?;
        Some(String::from_utf8(decoded).map_err(|_| "README 不是有效 UTF-8，论文关联未核验。")?)
    };
    Ok(RemoteRepository {
        metadata,
        commit,
        readme,
        warnings,
    })
}

fn normalized_title(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn normalized_doi(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .trim_start_matches("https://doi.org/")
        .trim_start_matches("http://doi.org/")
        .trim_start_matches("doi:")
        .trim()
        .trim_end_matches(['.', ',', ';', ')'])
        .to_string()
}

fn association(
    paper: Option<&Value>,
    readme: Option<&str>,
    repository: &str,
    commit: &str,
) -> Value {
    let Some(paper) = paper else {
        return json!({"status":"not-requested","message":"未指定论文；公开仓库身份不代表论文官方代码关系。"});
    };
    let Some(readme) = readme else {
        return json!({"status":"unverified","message":"README 不可用，论文关联缺少可核对证据。"});
    };
    let doi = normalized_doi(text(paper, "doi"));
    let matches_doi = !doi.is_empty()
        && regex::Regex::new(r"(?i)10\.\d{4,9}/[-._;()/:a-z0-9]+")
            .unwrap()
            .find_iter(readme)
            .any(|value| normalized_doi(value.as_str()) == doi);
    let title = normalized_title(text(paper, "title"));
    let matches_title = title.chars().count() >= 20 && normalized_title(readme).contains(&title);
    if matches_doi || matches_title {
        json!({"status":"matched","basis":if matches_doi {"doi"} else {"title"},"paperId":paper["id"],
            "doi":paper["doi"],"title":paper["title"],"sourceUrl":format!("https://github.com/{repository}/tree/{commit}"),
            "message":"该 commit 的 README 含论文完整 DOI 或题名；此证据不自动确认作者官方代码关系。"})
    } else {
        json!({"status":"unverified","message":"README 未匹配论文完整 DOI 或题名；可继续保存公开来源，论文关联保持待核实。"})
    }
}

impl Core {
    pub(crate) fn project_repository_ops(
        &self,
        op: &str,
        args: &Value,
    ) -> Option<CoreResult<Value>> {
        Some(match op {
            "projects.repository.preview" => self.repository_preview_with(args, load_remote),
            "projects.repository.clone" => {
                self.repository_clone_with(args, load_remote, clone_repository)
            }
            _ => return None,
        })
    }

    fn repository_project(&self, project_id: &str) -> CoreResult<Value> {
        if !crate::reading::valid_id(project_id) {
            return Err("项目标识无效。".into());
        }
        Ok(self.call("projects.get", json!({"id":project_id}))?["project"].clone())
    }

    fn repository_target(&self, project: &Value, repository: &str) -> CoreResult<PathBuf> {
        let name = repository_name(repository)?;
        let selected = PathBuf::from(text(project, "workingDirectory"));
        if !selected.is_absolute() || !selected.is_dir() {
            return Err("请先为当前项目选择已存在的独立工作目录。".into());
        }
        crate::directory_settings::validate_output_path(&selected)?;
        let root = selected
            .canonicalize()
            .map_err(|e| err("项目工作目录核验", e))?;
        let root = if cfg!(windows) {
            PathBuf::from(root.to_string_lossy().trim_start_matches("\\\\?\\"))
        } else {
            root
        };
        managed_files::reject_reparse(&root)?;
        let settings = self.call("settings.get", json!({}))?;
        let mut sources: Vec<PathBuf> = ["zoteroDataDir", "mineruRoot"]
            .into_iter()
            .filter_map(|key| settings[key].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .collect();
        let (_, mineru) = self.mineru_root_report();
        sources.extend(
            mineru["candidates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|candidate| candidate["origin"] != "workspace-cache")
                .filter_map(|candidate| candidate["path"].as_str())
                .map(PathBuf::from),
        );
        if let Some(directory) = self.zotero_data_dir() {
            sources.push(directory);
        }
        {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let mut statement = db
                .prepare("SELECT cache_dir FROM mineru_overrides")
                .map_err(|e| err("解析来源边界", e))?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| err("解析来源边界", e))?;
            for row in rows {
                sources.push(PathBuf::from(row.map_err(|e| err("解析来源边界", e))?));
            }
        }
        for connection in settings["automationConnections"]["items"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if text(connection, "disconnectedAt").is_empty() {
                if let Some(path) = connection["path"].as_str() {
                    sources.push(PathBuf::from(path));
                }
            }
        }
        for role in settings["researchRoles"]["items"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if role["origin"]["kind"] == "source-policy-read-only" {
                if let Some(path) = role["sourceWorkspace"].as_str() {
                    sources.push(PathBuf::from(path));
                }
            }
        }
        for source in sources {
            if !source.as_os_str().is_empty() {
                managed_files::reject_overlapping_paths(&source, &root)?;
            }
        }
        let target = root.join("repositories").join(name);
        managed_files::reject_reparse(&target)?;
        if !target.starts_with(&root) {
            return Err("仓库目标超出了项目工作目录。".into());
        }
        Ok(target)
    }

    pub(super) fn repository_preview_with(
        &self,
        args: &Value,
        remote: impl FnOnce(&str) -> CoreResult<RemoteRepository>,
    ) -> CoreResult<Value> {
        if !args["paperId"].is_null() && !args["paperId"].is_string() {
            return Err("论文标识必须是文本或空值。".into());
        }
        let project = self.repository_project(text(args, "projectId"))?;
        let repository = text(args, "repository").trim();
        let target = self.repository_target(&project, repository)?;
        let paper = if let Some(paper_id) = args["paperId"].as_str().filter(|id| !id.is_empty()) {
            if !project["paperIds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == paper_id))
            {
                return Err("论文不属于当前项目，未读取或建立关联。".into());
            }
            Some(self.paper(paper_id)?)
        } else {
            None
        };
        let remote = remote(repository)?;
        validate_remote(repository, &remote)?;
        let mut preview = json!({"formatVersion":1,"projectId":project["id"],"workspaceId":crate::workspace_id(&self.root),
            "expectedUpdatedAt":project["updatedAt"],"workingDirectory":project["workingDirectory"],"repository":repository,
            "url":format!("https://github.com/{repository}"),"commit":remote.commit,"paperId":args["paperId"],
            "association":association(paper.as_ref(),remote.readme.as_deref(),repository,&remote.commit),"targetPath":target,
            "defaultBranch":remote.metadata["default_branch"],"description":remote.metadata["description"],"license":remote.metadata["license"],
            "archived":remote.metadata["archived"],"public":true,"readme":remote.readme,"warnings":remote.warnings,
            "targetExists":target.try_exists().map_err(|e|err("仓库目标检查",e))?,"previewedAt":now(),
            "executed":false,"submodulesDownloaded":false,"lfsDownloaded":false});
        preview["fingerprint"] = json!(fingerprint(&preview));
        Ok(json!({"preview":preview,"cloned":false,"projectModified":false}))
    }

    pub(super) fn repository_clone_with(
        &self,
        args: &Value,
        remote: impl FnOnce(&str) -> CoreResult<RemoteRepository>,
        execute: impl FnOnce(&Path, &str, &str) -> CoreResult<Value>,
    ) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("克隆需要本次明确确认 confirmed:true，未创建文件。".into());
        }
        let preview = &args["preview"];
        if !preview["paperId"].is_null() && !preview["paperId"].is_string() {
            return Err("预览论文标识无效，请重新预览。".into());
        }
        if preview.to_string().len() > 2 * MAX_REMOTE_BYTES {
            return Err("仓库预览超过预算。".into());
        }
        let mut checked = preview.clone();
        let token = checked
            .as_object_mut()
            .ok_or("仓库预览无效。")?
            .remove("fingerprint")
            .unwrap_or(Value::Null);
        if preview["formatVersion"] != 1
            || token != fingerprint(&checked)
            || preview["workspaceId"] != crate::workspace_id(&self.root)
        {
            return Err("仓库预览或工作区已改变，请重新预览。".into());
        }
        let project = self.repository_project(text(preview, "projectId"))?;
        if project["updatedAt"] != preview["expectedUpdatedAt"]
            || project["workingDirectory"] != preview["workingDirectory"]
        {
            return Err("项目或工作目录已更新，请重新预览；没有创建仓库文件。".into());
        }
        let repository = text(preview, "repository");
        let target = self.repository_target(&project, repository)?;
        if preview["targetPath"] != json!(target)
            || preview["url"] != format!("https://github.com/{repository}")
            || !valid_commit(text(preview, "commit"))
        {
            return Err("仓库目标、来源或 commit 与项目不一致，请重新预览。".into());
        }
        if target.try_exists().map_err(|e| err("仓库目标检查", e))? {
            return Err(format!(
                "仓库目标已存在，不覆盖任何文件：{}。请检查该目录后再操作。",
                target.display()
            ));
        }
        if let Some(paper_id) = preview["paperId"].as_str().filter(|id| !id.is_empty()) {
            if !project["paperIds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == paper_id))
            {
                return Err("论文已不属于当前项目，请重新预览。".into());
            }
        }
        let current = remote(repository)?;
        validate_remote(repository, &current)?;
        if current.commit != text(preview, "commit") {
            return Err("公开仓库 HEAD 在预览后已变化，请重新预览；没有创建文件。".into());
        }
        let paper = preview["paperId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(|id| self.paper(id))
            .transpose()?;
        let verified_association = association(
            paper.as_ref(),
            current.readme.as_deref(),
            repository,
            &current.commit,
        );
        let latest_project = self.repository_project(text(preview, "projectId"))?;
        if latest_project["updatedAt"] != project["updatedAt"]
            || self.repository_target(&latest_project, repository)? != target
        {
            return Err("核对公开来源期间项目已变化，请重新预览；没有创建仓库文件。".into());
        }
        let parent = target.parent().ok_or("仓库目标缺少父目录。")?;
        managed_files::reject_reparse(parent)?;
        fs::create_dir_all(parent).map_err(|e| err("创建项目仓库目录", e))?;
        let _parent_guards = guard_directories(parent)?;
        fs::create_dir(&target).map_err(|e| err("仓库目标已存在或无法独占创建，未覆盖文件", e))?;
        let _target_guards = guard_directories(&target)?;
        let outcome = execute(&target, repository, &current.commit).and_then(|details| {
            managed_files::reject_reparse(&target)?;
            Ok(details)
        });
        let mut record = checked;
        record.as_object_mut().unwrap().remove("readme");
        record["previewFingerprint"] = token;
        record["association"] = verified_association;
        for (record_key, remote_key) in [
            ("defaultBranch", "default_branch"),
            ("description", "description"),
            ("license", "license"),
            ("archived", "archived"),
        ] {
            record[record_key] = current.metadata[remote_key].clone();
        }
        record["public"] = json!(true);
        record["warnings"] = json!(current.warnings);
        record["completedAt"] = json!(now());
        record["targetPath"] = json!(target);
        record["commit"] = json!(current.commit);
        record["submodulesDownloaded"] = json!(false);
        record["lfsDownloaded"] = json!(false);
        record["executed"] = json!(false);
        match outcome {
            Ok(details) => {
                record["state"] = json!("completed");
                record["git"] = details;
            }
            Err(message) => {
                record["state"] = json!("failed");
                record["error"] = json!({"message":message,"retainedPath":target,
                "nextAction":"保留目录供排查；检查网络、Git 和目录后手动处理该目标，再重新预览。"});
            }
        }
        record["fingerprint"] = json!(fingerprint(&record));
        let saved = self.save_repository_record(&project, &record);
        let mut result = json!({"repository":record,"cloned":record["state"]=="completed","metadataSaved":saved.is_ok(),
            "originalSourcesModified":false,"codeExecuted":false});
        match saved {
            Ok(project) => result["project"] = project,
            Err(message) => {
                result["metadataError"] =
                    json!(format!("{message}；仓库文件已保留：{}。", target.display()))
            }
        }
        if record["state"] == "completed" {
            result["importPath"] = json!(target);
        }
        Ok(result)
    }

    fn save_repository_record(&self, expected: &Value, record: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("仓库来源记录事务", e))?;
        let mut current = self.project_save_in_transaction(
            &tx,
            &json!({"id":expected["id"],"expectedUpdatedAt":expected["updatedAt"]}),
        )?;
        let mut sources = current["repositorySources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if sources.len() >= 200 {
            return Err("项目仓库来源记录已达到 200 项，文件保留但没有追加记录。".into());
        }
        sources.push(record.clone());
        current["repositorySources"] = json!(sources);
        tx.execute(
            "UPDATE projects SET data=?1 WHERE id=?2",
            params![current.to_string(), text(&current, "id")],
        )
        .map_err(|e| err("仓库来源记录保存", e))?;
        tx.commit().map_err(|e| err("仓库来源记录提交", e))?;
        Ok(current)
    }
}

fn validate_remote(repository: &str, remote: &RemoteRepository) -> CoreResult<()> {
    if remote.metadata["private"] != false
        || !text(&remote.metadata, "full_name").eq_ignore_ascii_case(repository)
        || !valid_commit(&remote.commit)
    {
        return Err("仓库公开身份或实际 commit 无法核验，未继续克隆。".into());
    }
    Ok(())
}

fn guard_directories(path: &Path) -> CoreResult<Vec<fs::File>> {
    managed_files::reject_reparse(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        let mut guards = Vec::new();
        for directory in path.ancestors() {
            let file = fs::OpenOptions::new()
                .read(true)
                .share_mode(3)
                .custom_flags(0x02200000)
                .open(directory)
                .map_err(|e| err("锁定仓库目录边界", e))?;
            if file
                .metadata()
                .map_err(|e| err("目录句柄核验", e))?
                .file_attributes()
                & 0x400
                != 0
            {
                return Err("仓库目录句柄指向重解析点。".into());
            }
            guards.push(file);
        }
        Ok(guards)
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

pub(super) fn git_command(target: &Path) -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let empty = if cfg!(windows) { "NUL" } else { "/dev/null" };
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", empty)
        .env("GIT_CONFIG_SYSTEM", empty)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env_remove("SSH_ASKPASS")
        .env_remove("GCM_INTERACTIVE")
        .args([
            "-c",
            "credential.helper=",
            "-c",
            "credential.interactive=false",
            "-c",
            "core.askPass=",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "http.sslVerify=true",
            "-c",
            "submodule.recurse=false",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.required=false",
        ])
        .arg("-c")
        .arg(format!(
            "core.hooksPath={}",
            target.join(".git/rwb-disabled-hooks").display()
        ))
        .arg("-C")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

// Own the Git helper processes too: killing only git can leave HTTPS helpers holding pipes open.
#[cfg(windows)]
mod process_tree {
    use std::{ffi::c_void, os::windows::io::AsRawHandle, process::Child};
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn TerminateJobObject(job: *mut c_void, code: u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    pub(super) struct Tree(*mut c_void);
    impl Tree {
        pub(super) fn new(child: &Child) -> Result<Self, String> {
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(format!(
                    "无法创建 Git 进程边界：{}",
                    std::io::Error::last_os_error()
                ));
            }
            if unsafe { AssignProcessToJobObject(handle, child.as_raw_handle()) } == 0 {
                let error = std::io::Error::last_os_error();
                unsafe {
                    CloseHandle(handle);
                }
                return Err(format!("无法绑定 Git 进程边界：{error}"));
            }
            Ok(Self(handle))
        }
        pub(super) fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            self.terminate();
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(unix)]
mod process_tree {
    use std::process::Child;
    extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    pub(super) struct Tree(i32);
    impl Tree {
        pub(super) fn new(child: &Child) -> Result<Self, String> {
            Ok(Self(child.id() as i32))
        }
        pub(super) fn terminate(&self) {
            unsafe {
                kill(-self.0, 9);
            }
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}

fn capture(mut pipe: impl Read) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let remaining = MAX_PROCESS_BYTES.saturating_sub(kept.len());
                truncated |= count > remaining;
                kept.extend_from_slice(&buffer[..count.min(remaining)]);
            }
        }
    }
    (kept, truncated)
}

pub(super) fn run_git(target: &Path, arguments: &[&str], deadline: Instant) -> CoreResult<String> {
    if Instant::now() >= deadline {
        return Err("克隆达到等待时限，目标目录已保留。".into());
    }
    let mut child = git_command(target)
        .args(arguments)
        .spawn()
        .map_err(|e| err("无法启动 Git，目标目录已保留", e))?;
    let tree = match process_tree::Tree::new(&child) {
        Ok(tree) => tree,
        Err(message) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(message);
        }
    };
    let stdout = child.stdout.take().ok_or("Git 没有输出管道。")?;
    let stderr = child.stderr.take().ok_or("Git 没有错误管道。")?;
    let output = thread::spawn(move || capture(stdout));
    let errors = thread::spawn(move || capture(stderr));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(e) => {
                tree.terminate();
                let _ = child.kill();
                let _ = child.wait();
                break Err(err("Git 状态读取", e));
            }
        }
        if Instant::now() >= deadline {
            tree.terminate();
            let _ = child.kill();
            let _ = child.wait();
            break Err("Git 超时，未执行仓库代码，目标目录已保留。".to_string());
        }
        thread::sleep(Duration::from_millis(25));
    };
    tree.terminate();
    let output = output.join().map_err(|_| "Git 输出读取失败。")?;
    let errors = errors.join().map_err(|_| "Git 错误读取失败。")?;
    let status = status?;
    if !status.success() {
        return Err(format!(
            "Git {} 失败（{}）：{}",
            arguments.first().unwrap_or(&"operation"),
            status,
            String::from_utf8_lossy(&errors.0).trim()
        ));
    }
    if output.1 {
        return Err("Git 输出超过核验预算，未使用截断目录或 commit。".into());
    }
    String::from_utf8(output.0).map_err(|_| "Git 输出不是有效 UTF-8。".into())
}

fn clone_repository(target: &Path, repository: &str, commit: &str) -> CoreResult<Value> {
    repository_name(repository)?;
    if !valid_commit(commit) {
        return Err("克隆 commit 无效。".into());
    }
    let deadline = Instant::now() + CLONE_TIMEOUT;
    run_git(target, &["init", "--template="], deadline)?;
    fs::create_dir(target.join(".git/rwb-disabled-hooks"))
        .map_err(|e| err("创建空 hooks 目录", e))?;
    let url = format!("https://github.com/{repository}.git");
    run_git(target, &["remote", "add", "origin", &url], deadline)?;
    run_git(
        target,
        &[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--depth=1",
            "origin",
            commit,
        ],
        deadline,
    )?;
    let fetched = run_git(target, &["rev-parse", "--verify", "FETCH_HEAD"], deadline)?;
    if fetched.trim() != commit {
        return Err("Git 实际取回的 commit 与预览不同，未检出代码。".into());
    }
    let entries = run_git(target, &["ls-tree", "-r", commit], deadline)?;
    if entries.lines().any(|entry| entry.starts_with("120000 ")) {
        return Err("仓库含符号链接，当前受限克隆不检出这些来源；目标目录已保留。".into());
    }
    let submodules = entries.lines().any(|entry| entry.starts_with("160000 "));
    run_git(
        target,
        &["checkout", "--no-recurse-submodules", "--detach", commit],
        deadline,
    )?;
    let actual = run_git(target, &["rev-parse", "--verify", "HEAD"], deadline)?;
    if actual.trim() != commit {
        return Err("Git 检出后的 commit 不一致，目标目录已保留。".into());
    }
    Ok(
        json!({"commit":actual.trim(),"remoteUrl":url,"submodulesPresent":submodules,"submodulesDownloaded":false,
        "lfsDownloaded":false,"coverage":if submodules {"partial-submodules-not-downloaded"}else{"checkout-without-lfs-download"},
        "scriptsExecuted":false,"timeoutSeconds":CLONE_TIMEOUT.as_secs()}),
    )
}
