//! Saving a summary into Zotero as a new child note.
//!
//! Off by default and never implicit. A write happens only when the user enabled the
//! feature, saw a preview of exactly what will be created and confirmed that preview; Zotero
//! 10 then asks the user itself (`/api/local/authorize`). The only request that changes
//! Zotero is the creation of one new note. Nothing here can modify, overwrite or delete an
//! item that already exists, and the Zotero database is never opened.
//!
//! The key Zotero returns is a credential. A single-use key is used and dropped; a key the
//! user asked Zotero to remember is kept in the system credential store and nowhere else.

use super::summary_document;
use crate::{hash, now, secrets::redact, text, zotero, Core, CoreResult};
use serde_json::{json, Value};
use std::time::Duration;

const APP_NAME: &str = "Research Workbench";
/// Tag of the created note, so it can be found in Zotero and told apart from plugin notes.
const NOTE_TAG: &str = "RWB-AI-Summary";
const ENABLED_SETTING: &str = "summaryZoteroWriteEnabled";
/// Server ids (not keys) for which a remembered authorization sits in the credential store.
const AUTHORIZED_SETTING: &str = "summaryZoteroAuthorizations";
/// The request stays open while the user answers Zotero's dialog.
const AUTHORIZE_TIMEOUT: Duration = Duration::from_secs(180);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const ESC_RISK: &str = "已知问题：Zotero 10.0.9 在用 Esc 关闭授权弹窗时会按“始终允许”处理（修复尚未发布）。请用鼠标明确点击“允许”“始终允许”或“拒绝”，不要按 Esc。";
/// Shown in every preview while the switch is off, whatever else stands in the way.
const DISABLED_REASON: &str = "“保存到 Zotero”默认关闭，目前尚未开启：不会向 Zotero 发送写入或授权请求。请先在“AI 总结模板”设置中开启；开启后每次写入仍要先预览并确认。";
const WRITE_NOTICE: &str = "只会新建一条子笔记。不会修改、覆盖或删除 Zotero 中已有的任何笔记或条目，也不会直接读写 Zotero 数据库。";

fn valid_server_id(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
pub(crate) fn secret_name(server_id: &str) -> String {
    format!("zotero-write:{server_id}")
}
fn failed(category: &str, message: impl Into<String>) -> Value {
    json!({"status":"failed","category":category,"message":message.into()})
}
/// Why an item as Zotero reports it cannot take a new child note, or `None` when it can.
pub(crate) fn unusable_target(item: &Value) -> Option<&'static str> {
    let data = &item["data"];
    if matches!(text(data, "itemType"), "attachment" | "note" | "annotation") {
        return Some("目标不是文献主条目");
    }
    if data["deleted"] == 1 || data["deleted"] == true {
        return Some("目标条目在 Zotero 的回收站中");
    }
    None
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Inline Markdown as HTML. All text is escaped; only a fixed set of tags is produced, so
/// model output cannot inject markup into a Zotero note.
fn inline(chars: &[char], depth: usize) -> String {
    let find = |from: usize, pattern: &[char]| (from..chars.len().min(from + 2000)).find(|&at| chars[at..].starts_with(pattern));
    let slice = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && chars.get(i + 1).is_some_and(|next| "\\`*_{}[]()#+-.!$|>".contains(*next)) {
            out.push_str(&escape(&chars[i + 1].to_string()));
            i += 2;
            continue;
        }
        if c == '`' {
            if let Some(end) = find(i + 1, &['`']) {
                out.push_str(&format!("<code>{}</code>", escape(&slice(i + 1, end))));
                i = end + 1;
                continue;
            }
        }
        if c == '$' && chars.get(i + 1).is_some_and(|next| *next != '$' && !next.is_whitespace()) {
            if let Some(end) = find(i + 1, &['$']) {
                if !chars[end - 1].is_whitespace() {
                    // Zotero's note editor renders this as inline math.
                    out.push_str(&format!("<span class=\"math\">${}$</span>", escape(&slice(i + 1, end))));
                    i = end + 1;
                    continue;
                }
            }
        }
        if depth < 4 {
            if c == '*' && chars.get(i + 1) == Some(&'*') {
                if let Some(end) = find(i + 2, &['*', '*']).filter(|end| *end > i + 2) {
                    out.push_str(&format!("<strong>{}</strong>", inline(&chars[i + 2..end], depth + 1)));
                    i = end + 2;
                    continue;
                }
            }
            if c == '*' && chars.get(i + 1).is_some_and(|next| !next.is_whitespace() && *next != '*') {
                if let Some(end) = find(i + 1, &['*']) {
                    out.push_str(&format!("<em>{}</em>", inline(&chars[i + 1..end], depth + 1)));
                    i = end + 1;
                    continue;
                }
            }
            if c == '[' {
                let target = find(i + 1, &[']']).filter(|close| chars.get(close + 1) == Some(&'(')).and_then(|close| find(close + 2, &[')']).map(|end| (close, end)));
                if let Some((close, end)) = target {
                    let label = inline(&chars[i + 1..close], depth + 1);
                    let url = slice(close + 2, end);
                    let url = url.trim();
                    if (url.starts_with("https://") || url.starts_with("http://")) && !url.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '<' | '>')) {
                        out.push_str(&format!("<a href=\"{}\">{label}</a>", escape(url)));
                    } else {
                        // `rwb://` links only mean something inside the workbench.
                        out.push_str(&label);
                    }
                    i = end + 1;
                    continue;
                }
            }
        }
        out.push_str(&escape(&c.to_string()));
        i += 1;
    }
    out
}
fn inline_text(source: &str) -> String {
    inline(&source.chars().collect::<Vec<_>>(), 0)
}

/// `(indent, ordered, text)` of a list line.
fn list_item(line: &str) -> Option<(usize, bool, &str)> {
    let indent: usize = line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let rest = line.trim_start();
    if let Some(body) = ["- ", "* ", "+ "].iter().find_map(|marker| rest.strip_prefix(marker)) {
        return Some((indent, false, body.trim()));
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after = &rest[digits..];
        if let Some(body) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
            return Some((indent, true, body.trim()));
        }
    }
    None
}
fn render_list(items: &[(usize, bool, String)], out: &mut String) {
    let (base, ordered) = (items[0].0, items[0].1);
    out.push_str(if ordered { "<ol>" } else { "<ul>" });
    let mut i = 0;
    while i < items.len() {
        out.push_str("<li>");
        out.push_str(&inline_text(&items[i].2));
        let mut end = i + 1;
        while end < items.len() && items[end].0 > base {
            end += 1;
        }
        if end > i + 1 {
            render_list(&items[i + 1..end], out);
        }
        out.push_str("</li>");
        i = end;
    }
    out.push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
}
fn table_cells(line: &str) -> Vec<String> {
    line.trim().trim_start_matches('|').trim_end_matches('|').split('|').map(|cell| cell.trim().to_string()).collect()
}
fn table_separator(line: &str) -> bool {
    let line = line.trim();
    line.contains('-') && line.contains('|') && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}
fn flush_paragraph(paragraph: &mut Vec<&str>, out: &mut String) {
    if !paragraph.is_empty() {
        out.push_str(&format!("<p>{}</p>\n", paragraph.iter().map(|line| inline_text(line)).collect::<Vec<_>>().join("<br>")));
        paragraph.clear();
    }
}

/// The Markdown subset summaries use, as the HTML a Zotero note holds: headings, paragraphs,
/// lists, tables, quotes, code, links to web addresses, and math in Zotero's own notation.
pub(crate) fn markdown_to_html(markdown: &str, depth: usize) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = String::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph, &mut out);
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") {
            flush_paragraph(&mut paragraph, &mut out);
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code.push(lines[i]);
                i += 1;
            }
            i += 1;
            out.push_str(&format!("<pre>{}</pre>\n", escape(&code.join("\n"))));
            continue;
        }
        if trimmed.starts_with("$$") {
            flush_paragraph(&mut paragraph, &mut out);
            let mut math = vec![trimmed];
            if !(trimmed.len() >= 4 && trimmed.ends_with("$$")) {
                i += 1;
                while i < lines.len() {
                    math.push(lines[i].trim());
                    if lines[i].trim().ends_with("$$") {
                        break;
                    }
                    i += 1;
                }
            }
            i += 1;
            out.push_str(&format!("<pre class=\"math\">{}</pre>\n", escape(&math.join("\n"))));
            continue;
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
            flush_paragraph(&mut paragraph, &mut out);
            out.push_str(&format!("<h{level}>{}</h{level}>\n", inline_text(trimmed[level..].trim())));
            i += 1;
            continue;
        }
        if trimmed.len() >= 3 && ['-', '*', '_'].iter().any(|mark| trimmed.chars().all(|c| c == *mark)) {
            flush_paragraph(&mut paragraph, &mut out);
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }
        if trimmed.starts_with('>') {
            flush_paragraph(&mut paragraph, &mut out);
            let mut quoted = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let inner = lines[i].trim().trim_start_matches('>');
                quoted.push(inner.strip_prefix(' ').unwrap_or(inner));
                i += 1;
            }
            let inner = if depth < 3 { markdown_to_html(&quoted.join("\n"), depth + 1) } else { format!("<p>{}</p>\n", escape(&quoted.join(" "))) };
            out.push_str(&format!("<blockquote>{}</blockquote>\n", inner.trim_end()));
            continue;
        }
        if trimmed.contains('|') && lines.get(i + 1).is_some_and(|next| table_separator(next)) {
            flush_paragraph(&mut paragraph, &mut out);
            out.push_str("<table><thead><tr>");
            for cell in table_cells(trimmed) {
                out.push_str(&format!("<th>{}</th>", inline_text(&cell)));
            }
            out.push_str("</tr></thead><tbody>");
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                out.push_str("<tr>");
                for cell in table_cells(lines[i]) {
                    out.push_str(&format!("<td>{}</td>", inline_text(&cell)));
                }
                out.push_str("</tr>");
                i += 1;
            }
            out.push_str("</tbody></table>\n");
            continue;
        }
        if list_item(line).is_some() {
            flush_paragraph(&mut paragraph, &mut out);
            let mut items: Vec<(usize, bool, String)> = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                match list_item(lines[i]) {
                    Some((indent, ordered, body)) => items.push((indent, ordered, body.to_string())),
                    // An indented line continues the item above it.
                    None if lines[i].starts_with(|c: char| c == ' ' || c == '\t') => {
                        if let Some(last) = items.last_mut() {
                            last.2.push(' ');
                            last.2.push_str(lines[i].trim());
                        }
                    }
                    None => break,
                }
                i += 1;
            }
            render_list(&items, &mut out);
            continue;
        }
        paragraph.push(trimmed);
        i += 1;
    }
    flush_paragraph(&mut paragraph, &mut out);
    out
}

/// What would be created in Zotero for one version of a summary.
struct Draft {
    document: String,
    html: String,
    /// Identifies the content and its target: the same summary text for the same item.
    fingerprint: String,
    /// Visible in the note, so a copy is recognised even if the workbench record is lost.
    marker: String,
}
fn draft(record: &Value, parent_key: &str) -> Draft {
    let document = summary_document(record);
    let fingerprint = hash(format!("{parent_key}\n{document}").as_bytes());
    let marker = format!("rwb-summary/{}/{}", text(record, "id"), &fingerprint[..16]);
    let html = format!(
        "{}<hr>\n<p>由 Research Workbench 写入的 AI 总结 · {} v{} · 标识 {}</p>",
        markdown_to_html(&document, 0),
        escape(text(&record["template"], "name")),
        record["version"].as_i64().unwrap_or(1),
        escape(&marker)
    );
    Draft { document, html, fingerprint, marker }
}

impl Core {
    pub(crate) fn zotero_write_enabled(&self) -> bool {
        matches!(self.get_setting(ENABLED_SETTING), Ok(Some(Value::Bool(true))))
    }
    pub(crate) fn zotero_stored_servers(&self) -> Vec<String> {
        self.get_setting(AUTHORIZED_SETTING).ok().flatten().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|entry| entry["serverId"].as_str()).filter(|id| valid_server_id(id)).map(str::to_string).collect()
    }

    /// Whether the running Zotero can take a write and is the library this workspace is
    /// bound to. Uses GET requests only. Returns the description and, when a write is
    /// possible, the instance id that must accompany it.
    pub(crate) fn zotero_write_capability(&self) -> (Value, Option<String>) {
        let unsupported = |reason: &str, message: String, version: Option<String>| (json!({"supported":false,"reason":reason,"message":message,"version":version}), None);
        let base = match self.zotero_base() {
            Ok(base) => base,
            Err(error) => return unsupported("invalid-config", error, None),
        };
        let response = match self.local_http.get(base.join("api/").unwrap_or(base.clone())).timeout(Duration::from_secs(4)).send() {
            Ok(response) => response,
            Err(_) => return unsupported("offline", "无法连接本机 Zotero。请先启动 Zotero；工作站中的总结不受影响。".into(), None),
        };
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let version = header("x-zotero-version");
        let api_version = header("zotero-api-version");
        let server_id = header("zotero-server-id").filter(|id| valid_server_id(id));
        let status = response.status().as_u16();
        if status != 200 {
            return unsupported("local-api-unavailable", format!("Zotero Local API 返回 HTTP {status}。请在 Zotero 的设置中允许本机的其他应用与 Zotero 通信。"), version);
        }
        let Some(shown) = version.clone() else {
            return unsupported("version-unknown", "无法确定 Zotero 的版本（响应中没有版本信息），不尝试写入。".into(), None);
        };
        let major = shown.split('.').next().and_then(|part| part.parse::<u64>().ok());
        if !major.is_some_and(|major| major >= 10) {
            return unsupported("version-too-old", format!("当前 Zotero {shown} 的 Local API 只读。保存到 Zotero 需要 Zotero 10 或更高版本提供的本地写入授权。"), version);
        }
        if api_version.as_deref() != Some("3") {
            return unsupported("api-version", format!("Zotero Local API 的版本是 {}，工作站只支持版本 3，不尝试写入。", api_version.as_deref().unwrap_or("未知")), version);
        }
        let Some(current) = server_id else {
            return unsupported("no-server-id", "Zotero 没有报告实例标识（Zotero-Server-ID），无法发起写入授权。".into(), version);
        };
        // The write must go to the library this workspace reads from.
        let mut bound = self.bound_server_id();
        if bound.is_none() && matches!(self.get_setting("zoteroLibraryBinding"), Ok(Some(_))) {
            // Bound before the instance reported an id: an ordinary read completes the record.
            if let Err(error) = self.zotero_get("items/top?limit=1").and_then(|_| self.ensure_library_binding()) {
                return unsupported("library-mismatch", error, version);
            }
            bound = self.bound_server_id();
        }
        match bound {
            None => unsupported("unbound", "此工作区还没有绑定 Zotero 文献库。请先在文献库中读取 Zotero 条目。".into(), version),
            Some(bound) if bound != current => unsupported("library-mismatch", "正在运行的 Zotero 不是此工作区绑定的文献库，不会向它写入。".into(), version),
            Some(_) => (json!({"supported":true,"version":shown,"majorVersion":major,"apiVersion":api_version,"message":"此 Zotero 提供本地写入授权。每次写入前仍需要在这里确认，并在 Zotero 的弹窗中授权。"}), Some(current)),
        }
    }
    pub(crate) fn zotero_risks(capability: &Value) -> Value {
        json!([{"code":"esc-always-allow","message":ESC_RISK,"confirmedForThisVersion":text(capability, "version") == "10.0.9"}])
    }

    /// Whether saving to Zotero is switched on, possible right now, and whether a remembered
    /// authorization is stored. Never returns the authorization itself.
    pub(super) fn summary_zotero_status(&self) -> CoreResult<Value> {
        let (mut status, server) = self.zotero_write_capability();
        status["enabled"] = json!(self.zotero_write_enabled());
        status["authorizationStored"] = json!(self.zotero_stored_servers().iter().any(|id| self.secrets.exists(&secret_name(id))));
        status["authorizationForThisLibrary"] = json!(server.as_deref().is_some_and(|id| self.secrets.exists(&secret_name(id))));
        status["secretStorage"] = json!(self.secrets.backend());
        status["risks"] = Self::zotero_risks(&status);
        status["notice"] = json!(format!("保存到 Zotero 默认关闭。开启后，每次写入仍要先预览并确认。{WRITE_NOTICE}"));
        Ok(status)
    }

    /// Child notes of the target as Zotero reports them now, compared with what is about to
    /// be written and with what this version wrote before.
    fn zotero_children_check(&self, record: &Value, draft: &Draft) -> CoreResult<Value> {
        let listing = self.zotero_attachments(text(record, "paperId"))?;
        if listing["source"] != "zotero-local-api" {
            return Err(format!("无法从 Zotero 读取这篇文献现有的子笔记来核对重复，未写入。{}", text(&listing, "warning")));
        }
        let notes = listing["notes"].as_array().cloned().unwrap_or_default();
        let present = |key: &str| notes.iter().any(|note| text(note, "key") == key);
        let previous: Vec<Value> = record["zotero"]["writes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|write| json!({"noteKey":write["noteKey"],"writtenAt":write["writtenAt"],"sameContent":text(write, "fingerprint") == draft.fingerprint,"stillInZotero":present(text(write, "noteKey"))}))
            .collect();
        let recorded = previous.iter().find(|write| write["sameContent"] == true && write["stillInZotero"] == true).map(|write| write["noteKey"].clone());
        let marked = notes.iter().find(|note| text(note, "text").contains(&draft.marker) || text(note, "markdown").contains(&draft.marker)).map(|note| note["key"].clone());
        Ok(json!({"checked":true,"childNotes":notes.len(),"truncated":listing["truncated"],"previousWrites":previous,"duplicateNoteKey":recorded.or(marked)}))
    }

    /// `{id}`: what saving this version to Zotero would create, where, and whether the same
    /// content is already there. Reads only; it never asks Zotero for authorization.
    pub(super) fn summary_zotero_preview(&self, args: &Value) -> CoreResult<Value> {
        let record = self.summary_record(text(args, "id"))?;
        let paper = self.paper(text(&record, "paperId"))?;
        let parent_key = text(&paper, "key").to_string();
        let enabled = self.zotero_write_enabled();
        let (capability, server) = self.zotero_write_capability();
        let draft = draft(&record, &parent_key);
        let mut blocked: Option<String> = None;
        let mut target = json!({"paperId":paper["id"],"parentKey":parent_key,"title":paper["title"],"authors":paper["authors"],"year":paper["year"]});
        let mut existing = json!({"checked":false});
        if !zotero::valid_key(&parent_key) {
            blocked = Some("这篇文献不是 Zotero 条目（例如直接打开的本地 PDF），不能保存到 Zotero。".into());
        } else if server.is_none() {
            blocked = Some(text(&capability, "message").to_string());
        } else {
            match self.zotero_get(&format!("items/{parent_key}")) {
                Ok((item, _)) => match unusable_target(&item) {
                    Some(why) => blocked = Some(format!("{why}，不能在它下面新建子笔记。")),
                    None => {
                        target["title"] = item["data"]["title"].clone();
                        target["itemType"] = item["data"]["itemType"].clone();
                        target["confirmedInZotero"] = json!(true);
                    }
                },
                Err(error) => blocked = Some(format!("无法在 Zotero 中确认目标主条目：{error}")),
            }
            if blocked.is_none() {
                match self.zotero_children_check(&record, &draft) {
                    Ok(found) => existing = found,
                    Err(error) => blocked = Some(error),
                }
            }
        }
        let duplicate = existing["duplicateNoteKey"].is_string();
        if duplicate && blocked.is_none() {
            blocked = Some("这个总结版本的相同内容已经在 Zotero 中，不会重复创建子笔记。".into());
        }
        // Everything that stands in the way, the switch first: a Zotero that cannot take a
        // write must not hide that saving to Zotero is off.
        let disabled = (!enabled).then(|| DISABLED_REASON.to_string());
        let reasons: Vec<String> = disabled.iter().chain(blocked.iter()).cloned().collect();
        let blocked = blocked.or(disabled);
        Ok(json!({
            "summaryId":record["id"],
            "fingerprint":draft.fingerprint,
            "enabled":enabled,
            "capability":capability,
            "canWrite":blocked.is_none(),
            "blockedReason":blocked,
            "blockedReasons":reasons,
            "target":target,
            "note":{"markdown":draft.document,"tag":NOTE_TAG,"marker":draft.marker,"htmlBytes":draft.html.len()},
            "existing":existing,
            "duplicate":duplicate,
            "authorizationStored":server.as_deref().is_some_and(|id| self.secrets.exists(&secret_name(id))),
            "risks":Self::zotero_risks(&capability),
            "notice":WRITE_NOTICE,
        }))
    }

    /// Asks Zotero for a write authorization. Zotero shows its own dialog; the request stays
    /// open until the user answers. Returns the key and whether Zotero will keep honouring
    /// it, or the outcome to report.
    pub(crate) fn zotero_authorize(&self, server_id: &str) -> Result<(String, bool), Value> {
        let url = self.zotero_base().and_then(|base| base.join("api/local/authorize").map_err(|e| e.to_string())).map_err(|e| failed("config", e))?;
        let response = match self.local_http.post(url).timeout(AUTHORIZE_TIMEOUT).header("Zotero-Server-ID", server_id).json(&json!({"appName":APP_NAME})).send() {
            Ok(response) => response,
            Err(error) if error.is_timeout() => return Err(failed("authorization-timeout", "在 3 分钟内没有收到 Zotero 的授权结果。请回到 Zotero 处理授权弹窗后重试。")),
            Err(_) => return Err(failed("network", "授权请求没有送达 Zotero，请确认 Zotero 仍在运行。")),
        };
        let status = response.status().as_u16();
        let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
        let body: Value = response.json().unwrap_or(Value::Null);
        match status {
            200 => {
                let key = text(&body, "key").trim();
                if key.is_empty() || key.len() > 512 {
                    return Err(failed("authorization", "Zotero 的授权响应中没有可用的授权，未写入。"));
                }
                Ok((key.to_string(), body["remember"] == true))
            }
            403 => Err(json!({"status":"denied","message":"你在 Zotero 中拒绝了这次写入授权，没有写入任何内容。"})),
            429 => Err(json!({"status":"rate-limited","retryAfterSeconds":retry_after,"message":"Zotero 提示授权请求过于频繁，请稍后再试。没有写入任何内容。"})),
            404 | 405 | 501 => Err(json!({"status":"unsupported","reason":"no-authorize-endpoint","message":"这个 Zotero 没有提供本地写入授权接口，无法保存到 Zotero。"})),
            412 => Err(failed("library-mismatch", "Zotero 报告实例标识不一致：正在运行的不是此工作区绑定的文献库。没有写入任何内容。")),
            other => Err(failed("authorization", format!("Zotero 的授权接口返回 HTTP {other}，没有写入任何内容。"))),
        }
    }

    /// Creates the note. `Ok` is the key of the new note. `Err` is the outcome to report and
    /// whether Zotero refused the authorization itself.
    fn zotero_create_note(&self, server_id: &str, key: &str, parent_key: &str, html: &str) -> Result<String, (Value, bool)> {
        self.zotero_create_child_note(server_id, key, parent_key, html, NOTE_TAG)
    }

    /// Shared create-only transport. Callers must confirm their own immutable preview.
    pub(crate) fn zotero_create_child_note(&self, server_id: &str, key: &str, parent_key: &str, html: &str, tag: &str) -> Result<String, (Value, bool)> {
        let url = self.zotero_base().and_then(|base| base.join("api/users/0/items").map_err(|e| e.to_string())).map_err(|e| (failed("config", e), false))?;
        // A new item only: no key and no version, so nothing existing can be addressed.
        let body = json!([{"itemType":"note","parentItem":parent_key,"note":html,"tags":[{"tag":tag}]}]);
        let response = match self.local_http.post(url).timeout(WRITE_TIMEOUT).header("Zotero-API-Version", "3").header("Zotero-Server-ID", server_id).header("Zotero-API-Key", key).json(&body).send() {
            Ok(response) => response,
            Err(error) if error.is_timeout() => return Err((failed("timeout", "写入请求超时，无法确认是否已创建。请在 Zotero 中查看该条目后再决定是否重试。"), false)),
            Err(_) => return Err((failed("network", "写入请求没有送达 Zotero，没有写入任何内容。"), false)),
        };
        let status = response.status().as_u16();
        let raw = response.text().unwrap_or_default();
        let value: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let said: String = redact(raw.trim(), &[key]).chars().take(200).collect();
        match status {
            200 => {
                let rejected = &value["failed"]["0"];
                if rejected.is_object() {
                    let reason: String = redact(text(rejected, "message"), &[key]).chars().take(300).collect();
                    let reason = if reason.is_empty() { "没有给出原因" } else { reason.as_str() };
                    return Err((failed("rejected", format!("Zotero 没有创建子笔记：{reason}（代码 {}）。", rejected["code"])), false));
                }
                let created = value["successful"]["0"]["key"].as_str().or(value["success"]["0"].as_str()).filter(|created| zotero::valid_key(created));
                match created {
                    Some(created) => Ok(created.to_string()),
                    None if value["unchanged"]["0"].is_null() => Err((failed("unexpected-response", "Zotero 的响应中没有写入结果，无法确认是否已创建。请在 Zotero 中查看该条目后再决定是否重试。"), false)),
                    None => Err((failed("unchanged", "Zotero 报告没有发生变化，未创建子笔记。"), false)),
                }
            }
            401 | 403 => Err((failed("authorization-rejected", format!("Zotero 没有接受写入授权（HTTP {status}），没有写入任何内容。")), true)),
            412 => Err((failed("library-mismatch", "Zotero 报告实例标识不一致：正在运行的不是此工作区绑定的文献库。没有写入任何内容。"), false)),
            429 => Err((json!({"status":"rate-limited","message":"Zotero 提示请求过于频繁，请稍后再试。没有写入任何内容。"}), false)),
            500..=599 => Err((failed("service", format!("Zotero 处理写入时出错（HTTP {status}），无法确认是否已创建。请在 Zotero 中查看该条目后再决定是否重试。")), false)),
            other => Err((failed("rejected", format!("Zotero 拒绝了写入请求（HTTP {other}）：{}", if said.is_empty() { "没有给出原因" } else { said.as_str() })), false)),
        }
    }

    /// `{id, confirmed:true, fingerprint}`: creates one child note in Zotero for this version.
    ///
    /// `fingerprint` is the one `summaries.zotero.preview` returned, so what is written is
    /// exactly what the user saw. Without `confirmed:true`, with the feature off, or with a
    /// different fingerprint nothing is sent at all. Every other outcome is returned as data
    /// (`written`, `duplicate`, `unsupported`, `denied`, `rate-limited`, `failed`) and leaves
    /// the summary in the workbench untouched.
    pub(super) fn summary_zotero_write(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("Zotero回写：需要先预览，并在界面上逐次确认（confirmed:true）。没有发送任何请求。".into());
        }
        if !self.zotero_write_enabled() {
            return Err("Zotero回写：此功能默认关闭。请先在“总结模板”设置中开启“保存到 Zotero”。没有发送任何请求。".into());
        }
        let mut record = self.summary_record(text(args, "id"))?;
        let paper = self.paper(text(&record, "paperId"))?;
        let parent_key = text(&paper, "key").to_string();
        if !zotero::valid_key(&parent_key) {
            return Err("Zotero回写：这篇文献不是 Zotero 条目，不能保存到 Zotero。".into());
        }
        let draft = draft(&record, &parent_key);
        if text(args, "fingerprint") != draft.fingerprint {
            return Err("Zotero回写：要写入的内容与预览时不同（总结可能已被修改）。请重新预览后再确认。没有发送任何请求。".into());
        }
        let summary_id = record["id"].clone();
        let kept = |mut outcome: Value| -> CoreResult<Value> {
            outcome["summaryId"] = summary_id.clone();
            outcome["summaryKept"] = json!(true);
            Ok(outcome)
        };
        let (capability, server) = self.zotero_write_capability();
        let Some(server_id) = server else {
            return kept(json!({"status":"unsupported","reason":capability["reason"],"message":capability["message"],"version":capability["version"]}));
        };
        match self.zotero_get(&format!("items/{parent_key}")) {
            Ok((item, _)) => {
                if let Some(why) = unusable_target(&item) {
                    return kept(failed("target", format!("{why}，没有写入任何内容。")));
                }
            }
            Err(error) => return kept(failed("target", format!("无法在 Zotero 中确认目标主条目，没有写入任何内容。{error}"))),
        }
        let existing = match self.zotero_children_check(&record, &draft) {
            Ok(existing) => existing,
            Err(error) => return kept(failed("verify", error)),
        };
        if let Some(note_key) = existing["duplicateNoteKey"].as_str() {
            return kept(json!({"status":"duplicate","noteKey":note_key,"message":"这个总结版本的相同内容已经在 Zotero 中，没有重复创建子笔记。"}));
        }
        let name = secret_name(&server_id);
        let stored = self.secrets.get(&name).ok().flatten();
        let (key, authorization) = match stored {
            Some(key) => (key, "stored"),
            None => match self.zotero_authorize(&server_id) {
                Ok((key, true)) => (key, "remembered"),
                Ok((key, false)) => (key, "single-use"),
                Err(outcome) => return kept(outcome),
            },
        };
        let created = self.zotero_create_note(&server_id, &key, &parent_key, &draft.html);
        let refused = matches!(&created, Err((_, true)));
        // Problems after Zotero created the note are reported with the result; they must
        // not turn a write that happened into an error.
        let mut warnings = self.zotero_finish_authorization(&server_id, &key, authorization, refused);
        let note_key = match created {
            Ok(note_key) => note_key,
            Err((mut outcome, _)) => {
                if authorization == "stored" && refused {
                    outcome = failed("authorization-expired", "之前保存的 Zotero 写入授权已失效，已从本机清除。没有写入任何内容；请重新预览并确认，Zotero 会再次询问。");
                }
                // Whatever Zotero said is shown without the authorization in it.
                let message = redact(text(&outcome, "message"), &[&key]);
                outcome["message"] = json!(message);
                return kept(outcome);
            }
        };
        let mut writes = record["zotero"]["writes"].as_array().cloned().unwrap_or_default();
        writes.push(json!({"noteKey":note_key,"fingerprint":draft.fingerprint,"parentKey":parent_key,"writtenAt":now(),"edited":record["edited"] == true,"tag":NOTE_TAG}));
        record["zotero"] = json!({"writes":writes});
        let recorded = match self.summary_store(&record) {
            Ok(_) => true,
            Err(error) => {
                // The note carries its own marker, so a later preview still recognises it.
                warnings.push(format!("工作站没有记下这次写入（{error}）。再次预览时会按笔记中的标识识别它，不会重复创建。"));
                false
            }
        };
        // Read the children again: the cache gains the new note, and its presence is checked.
        let verified = self.zotero_attachments(text(&record, "paperId")).ok().is_some_and(|listing| listing["source"] == "zotero-local-api" && listing["notes"].as_array().is_some_and(|notes| notes.iter().any(|note| text(note, "key") == note_key)));
        let mut message = if verified { "已在 Zotero 中新建子笔记，并在重新读取时确认。" } else { "Zotero 返回了新笔记的 key，但重新读取子条目时没有看到它，请在 Zotero 中确认。" }.to_string();
        for warning in &warnings {
            message.push(' ');
            message.push_str(warning);
        }
        kept(json!({"status":"written","noteKey":note_key,"parentKey":parent_key,"verified":verified,"recorded":recorded,"authorization":authorization,"fingerprint":draft.fingerprint,"warnings":warnings,"message":message}))
    }

    /// Remember or revoke authorization without putting credentials in ordinary records.
    pub(crate) fn zotero_finish_authorization(&self, server_id: &str, key: &str, authorization: &str, refused: bool) -> Vec<String> {
        let name = secret_name(server_id);
        let mut warnings = Vec::new();
        if authorization == "stored" && refused {
            // The remembered authorization no longer works: forget it instead of retrying with it.
            let _ = self.secrets.delete(&name);
        } else if authorization == "remembered" && !refused {
            // Only an authorization Zotero accepted is worth keeping, and only in the credential store.
            match self.secrets.set(&name, &key) {
                Ok(()) => {
                    let mut servers: Vec<Value> = self.zotero_stored_servers().into_iter().filter(|id| id != server_id).map(|id| json!({"serverId":id})).collect();
                    servers.push(json!({"serverId":server_id,"storedAt":now()}));
                    if self.put_setting(AUTHORIZED_SETTING, &json!(servers)).is_err() {
                        warnings.push("授权已保存到本机凭据库，但没有记入设置；需要清除时请在“总结模板”设置中操作。".into());
                    }
                }
                Err(error) => warnings.push(format!("Zotero 的“始终允许”授权没有保存到本机凭据库（{error}）；下次写入时 Zotero 会再次询问。")),
            }
        }
        warnings
    }

    /// Removes every remembered Zotero authorization from the credential store of this
    /// computer. What Zotero itself remembers is managed in Zotero.
    pub(super) fn summary_zotero_forget(&self) -> CoreResult<Value> {
        let mut servers = self.zotero_stored_servers();
        if let Some(bound) = self.bound_server_id().filter(|id| !servers.contains(id)) {
            servers.push(bound);
        }
        let mut cleared = 0;
        for server in &servers {
            if self.secrets.delete(&secret_name(server))? {
                cleared += 1;
            }
        }
        self.put_setting(AUTHORIZED_SETTING, &json!([]))?;
        Ok(json!({"cleared":cleared,"authorizationStored":false,"note":"已清除本机保存的 Zotero 写入授权。Zotero 一侧记住的“始终允许”需要在 Zotero 中撤销。"}))
    }
}
