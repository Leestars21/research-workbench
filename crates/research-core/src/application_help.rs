use crate::{text, CoreResult};
use serde_json::{json, Value};

const DOCUMENT: &str = include_str!("../../../docs/HELP_051.md");

pub(crate) fn read_help(args: &Value) -> CoreResult<Value> {
    let document = DOCUMENT.replace("\r\n", "\n");
    let mut sections = Vec::new();
    for part in document.split("\n## ").skip(1) {
        let Some((title, rest)) = part.split_once('\n') else { continue; };
        let Some((marker, content)) = rest.trim_start().split_once('\n') else { continue; };
        let Some(id) = marker.trim().strip_prefix("<!-- help:").and_then(|value| value.strip_suffix(" -->")) else { continue; };
        sections.push(json!({"id":id,"title":title.trim(),"content":content.trim()}));
    }
    let version = document.lines().find_map(|line| line.strip_prefix("文档版本：").and_then(|value| value.split_once('。')).map(|(version, _)| version)).unwrap_or("未知");
    let topic = text(args, "topic");
    if !topic.is_empty() {
        let section = sections.iter().find(|section| section["id"] == topic).ok_or("未找到此帮助章节；请先读取帮助目录。")?;
        return Ok(json!({"version":version,"source":"packaged-application-help","path":"docs/HELP_051.md","section":section,"readOnly":true}));
    }
    let query = text(args, "query").to_lowercase();
    let items = sections.iter().filter(|section| query.is_empty() || format!("{} {}", text(section,"title"), text(section,"content")).to_lowercase().contains(&query)).map(|section| json!({"id":section["id"],"title":section["title"]})).collect::<Vec<_>>();
    Ok(json!({"version":version,"source":"packaged-application-help","path":"docs/HELP_051.md","sections":items,"readOnly":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn application_help_reads_only_requested_packaged_section() {
        let index = read_help(&json!({})).unwrap();
        assert_eq!(index["sections"].as_array().unwrap().len(), 32);
        assert_eq!(index["path"], "docs/HELP_051.md");
        assert!(index["sections"][0].get("content").is_none());
        let sessions = read_help(&json!({"topic":"agentSessions"})).unwrap();
        assert_eq!(sessions["version"], "0.5.4");
        assert!(read_help(&json!({"topic":"journalClubRecovery"})).is_ok());
        assert!(read_help(&json!({"topic":"executionDetails"})).is_ok());
        assert!(read_help(&json!({"topic":"contextMeasurement"})).is_ok());
        assert!(read_help(&json!({"topic":"agentInput"})).is_ok());
        let providers = read_help(&json!({"topic":"apiProviders"})).unwrap();
        assert!(text(&providers["section"],"content").contains("仅重试保存"));
        let paper = read_help(&json!({"topic":"paperReading"})).unwrap();
        assert!(text(&paper["section"],"content").contains("成功且身份、版本与范围匹配"));
        let continuation = read_help(&json!({"topic":"conversationContinuation"})).unwrap();
        assert!(text(&continuation["section"],"content").contains("完成事件才确认压缩完成"));
        assert!(text(&sessions["section"],"content").contains("Codex 侧历史"));
        assert!(text(&sessions["section"],"content").contains("Workbench 本地记录"));
        assert!(read_help(&json!({"topic":"../../credentials"})).is_err());
        assert_eq!(read_help(&json!({"query":"MinerU"})).unwrap()["readOnly"], true);
    }
}
