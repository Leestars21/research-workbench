//! Defaults for new output files. Historical files and workspace paths stay intact.
use crate::{text, Core, CoreResult};
use serde_json::{json, Value};
use std::path::PathBuf;

const KINDS: [(&str, &str, &str); 3] = [
    ("general", "默认文件导出", "Markdown、表格、证据矩阵及其他新导出文件"),
    ("summaries", "AI 总结导出", "AI 总结和总结模板的新导出文件"),
    ("research", "文献调研报告", "文献发现、调研任务和科研角色的新报告"),
];

impl Core {
    fn output_config(&self) -> CoreResult<Value> {
        let value = self.get_setting("outputDirectories")?.unwrap_or(json!({}));
        if !value.is_object() { return Err("文件输出位置配置无效，请在目录设置中重新保存。".into()); }
        Ok(value)
    }

    pub(crate) fn output_directory(&self, kind: &str) -> CoreResult<PathBuf> {
        if !KINDS.iter().any(|entry| entry.0 == kind) { return Err("未知的文件输出用途。".into()); }
        let config = self.output_config()?;
        let configured = config[kind].as_str().filter(|path| !path.trim().is_empty())
            .or_else(|| config["general"].as_str().filter(|path| !path.trim().is_empty()));
        let path = configured.map(PathBuf::from).unwrap_or_else(|| self.paths.reports_dir.clone());
        if !path.is_absolute() { return Err("文件输出位置需要绝对路径，请重新选择目录。".into()); }
        crate::directory_settings::validate_output_path(&path)?;
        Ok(path)
    }

    pub(crate) fn output_directories(&self) -> CoreResult<Value> {
        let config = self.output_config()?;
        let mut paths = serde_json::Map::new();
        let mut items = Vec::new();
        for (kind, label, purpose) in KINDS {
            let path = self.output_directory(kind)?;
            paths.insert(kind.into(), json!(path));
            items.push(json!({"key":kind,"label":label,"purpose":purpose,"path":path,
                "configuredPath":config[kind],"defaultPath":if kind=="general" {self.paths.reports_dir.clone()} else {self.output_directory("general")?},
                "changeMode":"direct","historicalFilesMoved":false}));
        }
        Ok(json!({"items":items,"paths":paths,"configuration":config,"historicalFilesMoved":false}))
    }

    pub(crate) fn set_output_directory(&self, args: &Value) -> CoreResult<Value> {
        let kind = text(args, "kind");
        if !KINDS.iter().any(|entry| entry.0 == kind) { return Err("请选择需要修改的文件输出用途。".into()); }
        let mut config = self.output_config()?;
        let path = text(args, "path").trim();
        if path.is_empty() {
            config.as_object_mut().unwrap().remove(kind);
        } else {
            let chosen = PathBuf::from(path);
            crate::directory_settings::validate_output_path(&chosen)?;
            let checked = crate::directory_settings::check_output_path(&chosen)?;
            if checked["exists"] != true { return Err("所选输出目录不存在，请先检查并确认创建目录。".into()); }
            if checked["readable"] != true || checked["writable"] != true {
                return Err(format!("所选输出目录无法读写：{}", checked["error"].as_str().unwrap_or("请检查目录权限")));
            }
            config[kind] = json!(chosen);
        }
        self.put_setting("outputDirectories", &config)?;
        self.output_directories()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn output_defaults_change_independently_and_reopen_without_moving_old_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let core = Core::open(&root).unwrap();
        let old = core.paths.reports_dir.join("history.md");
        fs::write(&old, "old report with $x=1$").unwrap();
        let general = temp.path().join("new-exports");
        let summaries = temp.path().join("new-summaries");
        fs::create_dir(&general).unwrap();
        fs::create_dir(&summaries).unwrap();
        core.call("directories.outputs.set", json!({"kind":"general","path":general})).unwrap();
        core.call("directories.outputs.set", json!({"kind":"summaries","path":summaries})).unwrap();
        assert_eq!(core.output_directory("general").unwrap(), general);
        assert_eq!(core.output_directory("research").unwrap(), general);
        assert_eq!(core.output_directory("summaries").unwrap(), summaries);
        assert_eq!(fs::read_to_string(&old).unwrap(), "old report with $x=1$");
        assert!(!general.join("history.md").exists());
        assert_eq!(core.paths.root, root);
        drop(core);
        let reopened = Core::open(&root).unwrap();
        assert_eq!(reopened.output_directory("summaries").unwrap(), summaries);
        reopened.call("directories.outputs.set", json!({"kind":"summaries","path":""})).unwrap();
        assert_eq!(reopened.output_directory("summaries").unwrap(), general);
    }

    #[test]
    fn invalid_output_paths_are_not_saved_or_created() {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path().join("workspace")).unwrap();
        let missing = temp.path().join("not-created");
        assert!(core.call("directories.outputs.set", json!({"kind":"general","path":missing})).is_err());
        assert!(!missing.exists());
        assert!(core.call("directories.outputs.set", json!({"kind":"general","path":"relative"})).is_err());
        let source = temp.path().join("zotero-source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("zotero.sqlite"), b"original").unwrap();
        assert!(core.call("directories.outputs.set", json!({"kind":"general","path":source})).is_err());
        assert_eq!(fs::read(source.join("zotero.sqlite")).unwrap(), b"original");
        assert!(core.output_config().unwrap().as_object().unwrap().is_empty());
    }

    #[test]
    fn template_exports_and_saved_historical_reports_use_their_respective_locations() {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path().join("workspace")).unwrap();
        let summaries = temp.path().join("summary-output");
        let research = temp.path().join("research-output");
        fs::create_dir(&summaries).unwrap();
        fs::create_dir(&research).unwrap();
        core.call("directories.outputs.set", json!({"kind":"summaries","path":summaries})).unwrap();
        core.call("directories.outputs.set", json!({"kind":"research","path":research})).unwrap();
        let exported = core.call("summaries.templates.export", json!({"ids":["builtin-quick"],"includeBuiltin":true,"save":true})).unwrap();
        let saved = PathBuf::from(text(&exported, "path"));
        assert_eq!(saved.parent().unwrap(), summaries);
        assert!(fs::read_to_string(saved).unwrap().contains("builtin-quick"));
        let historical = research.join("original-run.md");
        fs::write(&historical, "# Preserved historical report\n\n$x=1$").unwrap();
        let fallback = core.paths.reports_dir.join("older-run.md");
        fs::write(&fallback, "Older report without stored path").unwrap();
        {
            let db = core.db.lock().unwrap();
            db.execute("INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES(?1,'done',?2,'old','old')", rusqlite::params!["original-run",json!({"reportPath":historical}).to_string()]).unwrap();
            db.execute("INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES('older-run','done','{}','old','old')", []).unwrap();
        }
        let next = temp.path().join("next-research-output");
        fs::create_dir(&next).unwrap();
        core.call("directories.outputs.set", json!({"kind":"research","path":next})).unwrap();
        assert_eq!(core.call("report",json!({"runId":"original-run"})).unwrap()["content"], "# Preserved historical report\n\n$x=1$");
        assert_eq!(core.call("report",json!({"runId":"older-run"})).unwrap()["content"], "Older report without stored path");
        assert!(!next.join("original-run.md").exists());
        assert!(core.call("report",json!({"runId":"../original-run"})).is_err());
    }
}
