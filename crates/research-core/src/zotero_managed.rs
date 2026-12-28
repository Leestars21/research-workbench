//! Managed-note reads use the bound instance; production has no write transport.
use crate::{hash, text, Core, CoreResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;

pub(super) const KEY_CHARACTERS: &str = "23456789ABCDEFGHIJKLMNPQRSTUVWXYZ";
pub(super) const MAX_NOTE_BYTES: usize = 5 * 1024 * 1024;
pub(super) const WRITE_LIMITATION: &str = "当前 Zotero Local API 的版本检查与保存不在同一原子操作中，指定 key 的创建也可能转为更新。管理笔记持续写入保持关闭；本地笔记和待同步队列已保留。";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Target {
    pub workspace_id: String,
    pub library_identity: String,
    pub library_scope: String,
    pub server_id: String,
    pub parent_item_key: String,
    pub note_key: String,
    pub endpoint: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Capability {
    pub status: &'static str,
    pub write_enabled: bool,
    pub atomic_update: bool,
    pub create_only: bool,
    pub linearizable_reads: bool,
    pub evidence: &'static str,
    pub message: &'static str,
}

pub(super) fn production_capability() -> Capability {
    Capability {
        status: "capability-unverified",
        write_enabled: false,
        atomic_update: false,
        create_only: false,
        linearizable_reads: false,
        evidence: "installed-zotero-10.0.8-source-audit",
        message: WRITE_LIMITATION,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RemoteNote {
    pub key: String,
    pub parent_item_key: String,
    pub item_type: String,
    pub version: u64,
    pub html: String,
    pub server_id: String,
    pub library_identity: String,
}

impl RemoteNote {
    pub fn verify(&self, target: &Target, key: &str, note: bool) -> CoreResult<()> {
        if self.key != key
            || self.server_id != target.server_id
            || self.library_identity != target.library_identity
            || target.library_scope != "personal-users-0"
        {
            return Err("管理笔记：读回对象与已绑定的实例、库或 key 不一致，已停止核对。".into());
        }
        if note && (self.item_type != "note" || self.parent_item_key != target.parent_item_key) {
            return Err("管理笔记：读回对象不是目标文献下的笔记，已停止核对。".into());
        }
        if !note
            && matches!(
                self.item_type.as_str(),
                "note" | "attachment" | "annotation" | ""
            )
        {
            return Err("管理笔记：目标父条目不是可绑定的文献。".into());
        }
        if self.html.len() > MAX_NOTE_BYTES {
            return Err("管理笔记：远端笔记超过 5MB，未处理不完整内容。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(super) enum ReadResult {
    Found(RemoteNote),
    NotFound,
}

pub(super) trait Adapter {
    fn capability(&self) -> Capability;
    fn read(&self, target: &Target, key: &str, note: bool) -> CoreResult<ReadResult>;
    #[cfg(test)]
    fn commit(&self, _request: &SendRequest) -> SendOutcome {
        SendOutcome::Rejected(WRITE_LIMITATION.into())
    }
}

pub(super) struct ReadOnlyAdapter<'a> {
    core: &'a Core,
}

impl<'a> ReadOnlyAdapter<'a> {
    pub fn new(core: &'a Core) -> Self {
        Self { core }
    }
}

impl Adapter for ReadOnlyAdapter<'_> {
    fn capability(&self) -> Capability {
        production_capability()
    }

    fn read(&self, target: &Target, key: &str, note: bool) -> CoreResult<ReadResult> {
        if !valid_key(key) {
            return Err("管理笔记：Zotero key 无效。".into());
        }
        let base = self.core.zotero_base()?;
        if base.as_str() != target.endpoint {
            return Err("管理笔记：连接地址已变化，请切回绑定时的实例；原队列仍保留。".into());
        }
        let url = base
            .join(&format!("api/users/0/items/{key}"))
            .map_err(|error| format!("管理笔记地址：{error}"))?;
        let response = self
            .core
            .local_http
            .get(url)
            .header("Zotero-API-Version", "3")
            .header("Zotero-Server-ID", &target.server_id)
            .send()
            .map_err(|_| "管理笔记：无法连接绑定的 Zotero；本地内容和队列仍保留。")?;
        let server_id = response
            .headers()
            .get("zotero-server-id")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        if server_id != target.server_id {
            return Err("管理笔记：响应未证明来自绑定的 Zotero 实例，未采用内容。".into());
        }
        let status = response.status().as_u16();
        if status == 404 {
            return Ok(ReadResult::NotFound);
        }
        if status != 200 {
            return Err(format!(
                "管理笔记：只读核对返回 HTTP {status}；队列仍保留。"
            ));
        }
        let mut bytes = Vec::new();
        response
            .take((MAX_NOTE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "管理笔记：远端响应读取失败，未采用不完整内容。")?;
        if bytes.len() > MAX_NOTE_BYTES {
            return Err("管理笔记：远端响应超过 5MB，未处理不完整内容。".into());
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| "管理笔记：远端响应不是完整 JSON，未采用内容。")?;
        if value["library"]["type"]
            .as_str()
            .is_some_and(|kind| kind != "user")
        {
            return Err("管理笔记：响应不是已绑定的个人库，未采用内容。".into());
        }
        let version = value["version"]
            .as_u64()
            .ok_or("管理笔记：远端对象缺少有效版本，未采用内容。")?;
        let remote = RemoteNote {
            key: text(&value, "key").to_string(),
            parent_item_key: text(&value["data"], "parentItem").to_string(),
            item_type: text(&value["data"], "itemType").to_string(),
            version,
            html: if note {
                value["data"]["note"]
                    .as_str()
                    .ok_or("管理笔记：远端正文缺失，未将其视为空笔记。")?
                    .to_string()
            } else {
                String::new()
            },
            server_id: target.server_id.clone(),
            library_identity: target.library_identity.clone(),
        };
        remote.verify(target, key, note)?;
        Ok(ReadResult::Found(remote))
    }
}

pub(super) fn valid_key(key: &str) -> bool {
    key.len() == 8
        && key
            .bytes()
            .all(|character| KEY_CHARACTERS.as_bytes().contains(&character))
}

pub(super) fn reserved_key(seed: &str) -> String {
    let digest = hash(seed.as_bytes());
    (0..8)
        .map(|index| {
            let value = u16::from_str_radix(&digest[index * 4..index * 4 + 4], 16).unwrap();
            KEY_CHARACTERS.as_bytes()[usize::from(value) % KEY_CHARACTERS.len()] as char
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Selection {
    pub start: usize,
    pub end: usize,
    pub expected_html_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ManagedRange {
    pub id: String,
    pub start_marker: String,
    pub end_marker: String,
    pub selection: Option<Selection>,
}

impl ManagedRange {
    pub fn new(id: String, selection: Option<Selection>) -> Self {
        Self {
            start_marker: format!("<!-- rwb:range:{id}:start -->"),
            end_marker: format!("<!-- rwb:range:{id}:end -->"),
            id,
            selection,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Region {
    pub prefix: String,
    pub html: String,
    pub suffix: String,
}

pub(super) fn locate(html: &str, range: &ManagedRange) -> CoreResult<Region> {
    let marker_prefix = format!("rwb:range:{}:", range.id);
    if let Some(selection) = &range.selection {
        if hash(html.as_bytes()) != selection.expected_html_hash
            || selection.start > selection.end
            || selection.end > html.len()
            || !html.is_char_boundary(selection.start)
            || !html.is_char_boundary(selection.end)
            || html.contains(&marker_prefix)
        {
            return Err("管理笔记：绑定时核对的人工范围已变化，未重新解释旧位置。".into());
        }
        return Ok(Region {
            prefix: html[..selection.start].into(),
            html: html[selection.start..selection.end].into(),
            suffix: html[selection.end..].into(),
        });
    }
    if html.matches(&range.start_marker).count() != 1
        || html.matches(&range.end_marker).count() != 1
        || html.matches(&marker_prefix).count() != 2
    {
        return Err("管理笔记：管理范围已删除、改变或重复，原 HTML 已保留并暂停。".into());
    }
    let start = html.find(&range.start_marker).unwrap();
    let body_start = start + range.start_marker.len();
    let end = html.find(&range.end_marker).unwrap();
    if end < body_start {
        return Err("管理笔记：管理范围的边界顺序无效，未更新远端。".into());
    }
    let body = &html[body_start..end];
    let body = body.strip_prefix('\n').unwrap_or(body);
    let body = body.strip_suffix('\n').unwrap_or(body);
    Ok(Region {
        prefix: html[..start].into(),
        html: body.into(),
        suffix: html[end + range.end_marker.len()..].into(),
    })
}

#[cfg(test)]
pub(super) fn replace(region: &Region, range: &ManagedRange, html: &str) -> String {
    format!(
        "{}{}\n{}\n{}{}",
        region.prefix, range.start_marker, html, range.end_marker, region.suffix
    )
}

#[cfg(test)]
fn escape(content: &str) -> String {
    content
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn unescape(content: &str) -> Option<String> {
    if content.contains('<') || content.contains('>') {
        return None;
    }
    let mut output = String::new();
    let mut rest = content;
    while let Some(index) = rest.find('&') {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let end = rest.find(';')?;
        output.push(match &rest[..=end] {
            "&amp;" => '&',
            "&lt;" => '<',
            "&gt;" => '>',
            "&quot;" => '"',
            "&#39;" => '\'',
            _ => return None,
        });
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    Some(output)
}

#[cfg(test)]
pub(super) fn render(markdown: &str, operation_id: &str, revision: u64) -> String {
    format!(
        "<!-- rwb:operation:{operation_id} revision:{revision} -->\n<pre data-rwb-format=\"markdown\">{}</pre>",
        escape(markdown)
    )
}

pub(super) fn decode(html: &str) -> Option<String> {
    let mut body = html;
    if body.starts_with("<!-- rwb:operation:") {
        let end = body.find(" -->\n")?;
        let marker = &body["<!-- rwb:operation:".len()..end];
        let (operation, revision) = marker.split_once(" revision:")?;
        if !crate::reading::valid_id(operation) || revision.parse::<u64>().is_err() {
            return None;
        }
        body = &body[end + " -->\n".len()..];
    }
    let content = if let Some(content) = body.strip_prefix("<pre data-rwb-format=\"markdown\">") {
        content.strip_suffix("</pre>")?
    } else {
        body
    };
    unescape(content)
}

pub(super) fn remote_snapshot(remote: &RemoteNote, range: &ManagedRange) -> Value {
    let located = locate(&remote.html, range);
    let mut value = json!({
        "key":remote.key,"parentItemKey":remote.parent_item_key,
        "serverId":remote.server_id,"libraryIdentity":remote.library_identity,
        "version":remote.version,"html":remote.html,"hash":hash(remote.html.as_bytes()),
        "regionHtml":null,"markdown":null,"rangeValid":false,"lossless":false
    });
    match located {
        Ok(region) => {
            let markdown = decode(&region.html);
            value["regionHtml"] = json!(region.html);
            value["regionHash"] = json!(hash(region.html.as_bytes()));
            value["prefixHtml"] = json!(region.prefix);
            value["suffixHtml"] = json!(region.suffix);
            value["markdown"] = json!(markdown);
            value["rangeValid"] = json!(true);
            value["lossless"] = json!(markdown.is_some());
        }
        Err(message) => value["message"] = json!(message),
    }
    value
}

#[cfg(test)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SendRequest {
    pub operation_id: String,
    pub revision: u64,
    pub target: Target,
    pub kind: String,
    pub expected_version: Option<u64>,
    pub expected_hash: String,
    pub html: String,
    pub region_html: String,
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub(super) enum SendOutcome {
    Applied(RemoteNote),
    PreconditionFailed(RemoteNote),
    Unknown(String),
    Rejected(String),
}
