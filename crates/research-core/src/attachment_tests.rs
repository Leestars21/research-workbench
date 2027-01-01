//! Attachment identity, Zotero notes and MinerU cache matching against a simulated
//! Zotero Local API. These are protocol-level tests: they do not prove a real Zotero works.

use super::*;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

pub(crate) struct FakeZotero {
    pub url: String,
    pub items: Arc<Mutex<Vec<Value>>>,
    pub requests: Arc<Mutex<Vec<String>>>,
    /// When set, behaves like Zotero 10: sends `Zotero-Server-ID` and answers 412 to a
    /// request that names another instance.
    pub server_id: Arc<Mutex<Option<String>>>,
    /// Overrides only the next children response, after earlier reachability probes.
    pub next_children_response: Arc<Mutex<Option<(u16, Option<String>)>>>,
    pub next_probe_response: Arc<Mutex<Option<(u16, Option<String>)>>>,
}
impl FakeZotero {
    /// Serves `/connector/ping`, `/api/users/0/items/<key>` and `.../children` with paging.
    pub(crate) fn start(items: Vec<Value>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let items = Arc::new(Mutex::new(items));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let server_id = Arc::new(Mutex::new(None::<String>));
        let next_children_response = Arc::new(Mutex::new(None::<(u16, Option<String>)>));
        let next_probe_response = Arc::new(Mutex::new(None::<(u16, Option<String>)>));
        let (shared, log, instance) = (items.clone(), requests.clone(), server_id.clone());
        let children_response = next_children_response.clone();
        let probe_response = next_probe_response.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 2048];
                while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&buffer).to_string();
                let target = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let named = request.lines().find_map(|line| line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("zotero-server-id")).map(|(_, value)| value.trim().to_string()));
                log.lock().unwrap().push(match &named { Some(id) => format!("{target}#server-id={id}"), None => target.clone() });
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let override_response = if path.ends_with("/children") { children_response.lock().unwrap().take() } else if path == "/api/users/0/items/top" { probe_response.lock().unwrap().take() } else { None };
                let this_instance = override_response.as_ref().map(|(_, id)| id.clone()).unwrap_or_else(|| instance.lock().unwrap().clone());
                let param = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(&format!("{name}="))).and_then(|v| v.parse::<usize>().ok());
                let all = shared.lock().unwrap().clone();
                let (status, body, total) = if let Some((status, _)) = override_response.filter(|(status, _)| *status != 200) {
                    (status, "Synthetic children protocol refusal".to_string(), None)
                } else if this_instance.is_some() && named.is_some() && named != this_instance {
                    (412, "Zotero-Server-ID does not match this server".to_string(), None)
                } else if path == "/connector/ping" {
                    (200, "<html>ok</html>".to_string(), None)
                } else if path == "/api/" {
                    (200, "{}".to_string(), None)
                } else if let Some(rest) = path.strip_prefix("/api/users/0/collections/") {
                    // Top-level items of one collection, paged like the real API.
                    let key = rest.trim_end_matches("/items/top");
                    let members: Vec<Value> = all.iter().filter(|i| i["data"]["parentItem"].is_null() && i["data"]["collections"].as_array().is_some_and(|c| c.iter().any(|v| v == key))).cloned().collect();
                    let page: Vec<Value> = members.iter().skip(param("start").unwrap_or(0)).take(param("limit").unwrap_or(25)).cloned().collect();
                    (200, json!(page).to_string(), Some(members.len()))
                } else if path == "/api/users/0/collections" {
                    (200, json!([{"key":"COLL1234","version":1,"data":{"name":"UQ","parentCollection":false}}]).to_string(), Some(1))
                } else if let Some(rest) = path.strip_prefix("/api/users/0/items/") {
                    if let Some(key) = rest.strip_suffix("/file/view/url") {
                        let item = all.iter().find(|item| item["key"] == key);
                        if item.is_some_and(|item| item["testFileUrlDisconnect"] == true) {
                            continue;
                        }
                        if let Some(status) = item.and_then(|item| item["testFileUrlStatus"].as_u64()) {
                            (status as u16, "Path endpoint failed".to_string(), None)
                        } else {
                            match item.and_then(|item| item["testFileUrl"].as_str()) {
                                Some(value) => (200, value.to_string(), None),
                                None => (404, "Not found".to_string(), None),
                            }
                        }
                    } else if let Some(parent) = rest.strip_suffix("/children") {
                        let children: Vec<Value> = all.iter().filter(|i| i["data"]["parentItem"] == parent || i["testChildrenFor"] == parent).cloned().collect();
                        let start = param("start").unwrap_or(0);
                        let limit = param("limit").unwrap_or(25);
                        let page: Vec<Value> = children.iter().skip(start).take(limit).cloned().collect();
                        (200, json!(page).to_string(), Some(children.len()))
                    } else if rest == "top" {
                        let top: Vec<Value> = all.iter().filter(|i| i["data"]["parentItem"].is_null()).cloned().collect();
                        (200, json!(top).to_string(), Some(top.len()))
                    } else {
                        match all.iter().find(|i| i["key"] == rest) {
                            Some(item) => (200, item.to_string(), None),
                            None => (404, "Not found".to_string(), None),
                        }
                    }
                } else {
                    (404, "Not found".to_string(), None)
                };
                let truncated = path.strip_prefix("/api/users/0/items/").and_then(|rest| rest.strip_suffix("/file/view/url"))
                    .is_some_and(|key| all.iter().any(|item| item["key"] == key && item["testFileUrlTruncated"] == true));
                let length = body.len() + if truncated { 16 } else { 0 };
                let mut response = format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nZotero-API-Version: 3\r\nX-Zotero-Version: 10.0.8\r\nConnection: close\r\n");
                if let Some(total) = total {
                    response.push_str(&format!("Total-Results: {total}\r\n"));
                }
                if let Some(id) = &this_instance {
                    response.push_str(&format!("Zotero-Server-ID: {id}\r\n"));
                }
                response.push_str("\r\n");
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        Self { url, items, requests, server_id, next_children_response, next_probe_response }
    }
}

pub(crate) fn pdf(body: &str, pages: usize) -> Vec<u8> {
    let stream = format!("BT /F1 12 Tf 20 150 Td ({body}) Tj ET");
    let kids = (0..pages).map(|i| format!("{} 0 R", 3 + i)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"),
    ];
    for _ in 0..pages {
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {} 0 R >>", 3 + pages));
    }
    objects.push(format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()));
    let mut out = "%PDF-1.4\n".to_string();
    for (index, object) in objects.iter().enumerate() {
        out.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
    }
    out.push_str("trailer\n<< /Root 1 0 R >>\n%%EOF\n");
    out.into_bytes()
}
fn attachment(key: &str, parent: &str, filename: &str) -> Value {
    json!({"key":key,"version":7,"data":{"itemType":"attachment","parentItem":parent,"title":filename,"filename":filename,"contentType":"application/pdf","linkMode":"imported_file","dateAdded":"2026-01-01T00:00:00Z","dateModified":"2026-01-02T00:00:00Z"}})
}
fn note(key: &str, parent: &str, html: &str, tags: &[&str]) -> Value {
    json!({"key":key,"version":3,"data":{"itemType":"note","parentItem":parent,"note":html,"tags":tags.iter().map(|t|json!({"tag":t})).collect::<Vec<_>>(),"dateAdded":"2026-02-01T00:00:00Z","dateModified":"2026-02-03T00:00:00Z"}})
}
const PARENT: &str = "PAPER001";
const A: &str = "ATTACHA1";
const B: &str = "ATTACHB1";
const C: &str = "ATTACHC1";

/// Paragraphs that differ throughout, like real prose, so page probes are distinctive.
pub(crate) fn paragraphs(prefix: &str, count: usize) -> Vec<String> {
    const WORDS: [&str; 10] = ["aerodynamic", "buckling", "delamination", "fatigue", "stiffness", "torsional", "vibration", "damping", "fracture", "laminate"];
    (0..count)
        .map(|i| {
            let w = WORDS[i % WORDS.len()];
            format!("{prefix} {w} study {i}: the {w} heteroscedastic model uses a {w} Bayesian prior, a {w} calibration procedure and {w} validation of composite {w} wing structures.")
        })
        .collect()
}
/// Writes a MinerU-style cache directory.
pub(crate) fn cache(root: &Path, dir: &str, attachment_key: &str, parent_key: &str, texts: &[String], pages: usize, parsed_at: &str) -> PathBuf {
    let path = root.join(dir);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("_llm_source.json"), json!({"kind":"llm-for-zotero/mineru-cache-source","version":2,"attachmentId":dir.parse::<i64>().unwrap_or(0),"attachmentKey":attachment_key,"parentItemKey":parent_key,"sourceFilename":"original.pdf","origin":"parsed","parsedAt":parsed_at}).to_string()).unwrap();
    let mut blocks = vec![json!({"type":"text","text":"Methods","text_level":2,"page_idx":0}), json!({"type":"header","text":"Journal header","page_idx":0})];
    let mut markdown = String::from("## Methods\n\n");
    for (index, body) in texts.iter().enumerate() {
        blocks.push(json!({"type":"text","text":body,"page_idx":index % pages.max(1)}));
        markdown.push_str(body);
        markdown.push_str("\n\n");
    }
    blocks.push(json!({"type":"ref_text","text":"[1] Reference about calibration procedure.","page_idx":pages.max(1)-1}));
    fs::write(path.join("content_list.json"), json!(blocks).to_string()).unwrap();
    fs::write(path.join("full.md"), &markdown).unwrap();
    fs::write(path.join("manifest.json"), json!({"sections":[{"heading":"Methods","level":2,"page":0,"charStart":0,"charEnd":markdown.encode_utf16().count(),"sectionId":"s0","path":"Methods"}],"allFigures":[],"allTables":[],"totalPages":pages,"totalChars":markdown.encode_utf16().count(),"structure":{"version":3}}).to_string()).unwrap();
    path
}

pub(crate) struct Fixture {
    pub temp: tempfile::TempDir,
    pub core: Core,
    pub zotero: FakeZotero,
    pub paper: Value,
    pub caches: PathBuf,
}
/// One paper with an English original (A), a Chinese translation (B) and a supplement (C).
pub(crate) fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("zotero-data");
    for (key, name, body) in [(A, "original.pdf", "English original"), (B, "translation.pdf", "Chinese translation"), (C, "supplement.pdf", "Supplementary material")] {
        fs::create_dir_all(data_dir.join("storage").join(key)).unwrap();
        fs::write(data_dir.join("storage").join(key).join(name), pdf(body, 3)).unwrap();
    }
    let zotero = FakeZotero::start(vec![
        json!({"key":PARENT,"version":11,"data":{"itemType":"journalArticle","title":"Probabilistic failure prediction","creators":[{"firstName":"Ada","lastName":"Li"}],"date":"2026-03-01","publicationTitle":"Aerospace Science and Technology","volume":"170","issue":"2","pages":"113816","DOI":"10.5555/synthetic-strength-2026","abstractNote":"We calibrate a heteroscedastic model.","tags":[{"tag":"UQ"}],"collections":["COLL1234"],"language":"en"}}),
        attachment(A, PARENT, "original.pdf"),
        attachment(B, PARENT, "translation.pdf"),
        attachment(C, PARENT, "supplement.pdf"),
        note("NOTEAAA1", PARENT, "<div data-schema-version=\"9\"><h1>Reading note</h1><p>Plain <strong>note</strong> with $x_i = 2$.</p><script>alert('xss')</script><p onclick=\"steal()\">after</p></div>", &[]),
        // Shape of a note written by the AI Butler plugin: comment markers, base64url metadata, tag.
        note("NOTEBBB1", PARENT, "<!-- AI_BUTLER_LLM_BLOCK_BEGIN::v1::llm-summary-fixture::abc -->\n<!-- AI_BUTLER_LLM_META_B64URL::v1::eyJ0YXNrIjoic3VtbWFyeSIsIm1vZGVsSWQiOiJmaXh0dXJlLW1vZGVsIiwicHJvdmlkZXJOYW1lIjoiZml4dHVyZSIsImdlbmVyYXRlZEF0IjoiMjAyNi0xMS0xNVQwNzozNTo0MS4wMjZaIiwiZW5kcG9pbnRJZCI6ImVuZHBvaW50LXByaXZhdGUiLCJjb21wbGV0aW9uIjoiY29tcGxldGUifQ -->\n<div><h1>论文结构化阅读笔记</h1><table><tr><th>Item</th><th>Value</th></tr><tr><td>RMSE</td><td>0.12</td></tr></table><p><span class=\"math\">$p(\\text{FI}|\\Theta)$</span></p><img src=\"https://tracker.invalid/x.png\"></div>\n<!-- AI_BUTLER_LLM_BLOCK_END::v1::llm-summary-fixture -->", &["AI-Summary"]),
    ]);
    let core = Core::open(temp.path().join("workspace")).unwrap();
    core.put_setting("zoteroUrl", &json!(zotero.url)).unwrap();
    core.put_setting("zoteroProfileDiscovery", &json!(false)).unwrap();
    core.put_setting("zoteroDataDir", &json!(data_dir)).unwrap();
    let caches = temp.path().join("mineru");
    fs::create_dir_all(&caches).unwrap();
    core.put_setting("mineruRoot", &json!(caches)).unwrap();
    cache(&caches, "101", A, PARENT, &paragraphs("ORIGINAL", 8), 3, "2030-01-01T00:00:00Z");
    cache(&caches, "102", B, PARENT, &paragraphs("TRANSLATED", 8), 3, "2030-01-01T00:00:00Z");
    // Normal retrieval fixtures record the synthetic parser input identity. Unverified
    // cache cases construct their own mapping without this assertion.
    for (directory,key,filename) in [("101",A,"original.pdf"),("102",B,"translation.pdf")] {
        let path=caches.join(directory).join("_llm_source.json");
        let mut mapping:Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mapping["contentSha256"]=json!(hash(&fs::read(data_dir.join("storage").join(key).join(filename)).unwrap()));
        fs::write(path,mapping.to_string()).unwrap();
    }
    let paper = core.save_paper(json!({"key":PARENT,"title":"Probabilistic failure prediction","doi":"10.5555/synthetic-strength-2026","source":"zotero-local-api"})).unwrap();
    Fixture { temp, core, zotero, paper, caches }
}

#[test]
fn detail_lists_every_attachment_and_never_opens_an_arbitrary_pdf() {
    let f = fixture();
    let id = &f.paper["id"];
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(detail["paper"]["volume"], "170");
    assert_eq!(detail["paper"]["venue"], "Aerospace Science and Technology");
    assert_eq!(detail["paper"]["authors"][0], "Ada Li");
    let attachments = detail["attachments"].as_array().unwrap();
    assert_eq!(attachments.len(), 3);
    assert!(attachments.iter().all(|a| a["available"] == true && a["bytes"].as_u64().unwrap() > 0 && a["role"] == ""));
    assert_eq!(detail["attachmentChoice"]["status"], "ambiguous");
    assert_eq!(detail["zoteroNotes"].as_array().unwrap().len(), 2);
    assert_eq!(attachments.iter().find(|a| a["key"] == A).unwrap()["mineru"]["status"], "cache-found");
    assert_eq!(attachments.iter().find(|a| a["key"] == C).unwrap()["mineru"]["status"], "no-cache");
    // Opening the paper without choosing an attachment is refused instead of taking files[0].
    let refused = f.core.call("reader.load", json!({"paperId":id})).unwrap_err();
    assert!(refused.contains("附件选择") && refused.contains("3 个可打开的 PDF"), "{refused}");
    let a = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let b = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert_eq!(a["attachmentKey"], A);
    assert_eq!(b["attachmentKey"], B);
    assert_ne!(a["sha256"], b["sha256"]);
    assert!(text(&a, "path").ends_with("original.pdf") && text(&b, "path").ends_with("translation.pdf"));
    assert!(f.core.call("reader.load", json!({"paperId":id,"attachmentKey":"MISSING9"})).unwrap_err().contains("不在此文献的附件列表"));
    // A named attachment resolves to itself and says how many PDFs the paper has, so that
    // a reader tab can tell the original from its translation.
    let named = f.core.call("attachments.resolve", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert_eq!(named["status"], "resolved");
    assert_eq!(named["by"], "explicit");
    assert_eq!(named["attachment"]["key"], B);
    assert_eq!(named["pdfCount"], 3);
}

#[test]
fn child_listing_rejects_wrong_or_missing_parent_without_changing_cache() {
    let f = fixture();
    let id = text(&f.paper, "id");
    let first = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 3);
    assert_eq!(first["notes"].as_array().unwrap().len(), 2);
    let before = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
    let listing = f.core.paper_state(id).unwrap()["attachmentListing"].clone();
    for parent in [json!("OTHER001"), Value::Null] {
        let mut wrong = attachment("WRONG001", "OTHER001", "wrong.pdf");
        wrong["data"]["parentItem"] = parent;
        wrong["data"]["linkMode"] = json!("linked_file");
        wrong["testChildrenFor"] = json!(PARENT);
        f.zotero.items.lock().unwrap().push(wrong);
        let error = f.core.call("library.attachments", json!({"paperId":id})).unwrap_err();
        assert!(error.contains("父项"), "{error}");
        assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), before);
        assert_eq!(f.core.paper_state(id).unwrap()["attachmentListing"], listing);
        assert!(!f.zotero.requests.lock().unwrap().iter().any(|request| request.contains("WRONG001/file/view/url")));
        f.zotero.items.lock().unwrap().retain(|item| item["key"] != "WRONG001");
    }
    let mut wrong_note = note("WRONG002", "OTHER001", "<p>Wrong parent</p>", &[]);
    wrong_note["testChildrenFor"] = json!(PARENT);
    f.zotero.items.lock().unwrap().push(wrong_note);
    assert!(f.core.call("library.attachments", json!({"paperId":id})).unwrap_err().contains("父项"));
    assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), before);
}

#[test]
fn cached_children_require_current_library_and_parent_before_reuse() {
    let f = fixture();
    let id = text(&f.paper, "id");
    f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let original = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
    for field in ["parentKey", "libraryIdentity", "paperId"] {
        let mut bad = original["items"][0].clone();
        bad[field] = json!("OTHER001");
        f.core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE key=?2", params![bad.to_string(),text(&bad,"key")]).unwrap();
        let before = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
        assert!(f.core.attachment_listing(id, std::time::Duration::from_secs(3600)).is_err());
        assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), before);
        if field == "parentKey" {
            f.core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1")).unwrap();
            f.core.zotero_forget();
            assert!(f.core.call("library.attachments", json!({"paperId":id})).unwrap_err().contains("父项"));
            assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), before);
            f.core.put_setting("zoteroUrl", &json!(f.zotero.url)).unwrap();
            f.core.zotero_forget();
        }
        if field == "libraryIdentity" {
            bad["libraryIdentity"] = Value::Null;
            f.core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE key=?2", params![bad.to_string(),text(&bad,"key")]).unwrap();
            let unknown_before = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
            assert!(f.core.attachment_listing(id, std::time::Duration::from_secs(3600)).unwrap_err().contains("库身份缺失"));
            assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), unknown_before);
            let refreshed = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
            assert!(refreshed["items"].as_array().unwrap().iter().all(|item| item["libraryIdentity"] == refreshed["libraryIdentity"]));
        }
        let good = &original["items"][0];
        f.core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE key=?2", params![good.to_string(),text(good,"key")]).unwrap();
    }
    let mut old_paper = f.core.paper(id).unwrap();
    let good_note = original["items"].as_array().unwrap().iter().find(|item| item["itemType"] == "note").unwrap();
    let mut bad_note = good_note.clone();
    bad_note["paperId"] = json!("other-paper");
    bad_note["parentKey"] = json!("OTHER001");
    f.core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE key=?2", params![bad_note.to_string(),text(&bad_note,"key")]).unwrap();
    let bad_note_before = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
    assert!(f.core.call("library.note.images", json!({"paperId":id,"noteKey":good_note["key"]})).unwrap_err().contains("父项"));
    assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), bad_note_before);
    f.core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE key=?2", params![good_note.to_string(),text(good_note,"key")]).unwrap();
    old_paper["libraryIdentity"] = json!("zotero:OTHER001:user");
    f.core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id=?2", params![old_paper.to_string(),id]).unwrap();
    let requests = f.zotero.requests.lock().unwrap().len();
    assert!(f.core.call("library.attachments", json!({"paperId":id})).unwrap_err().contains("此前绑定"));
    assert!(f.core.attachment_listing(id, std::time::Duration::from_secs(3600)).is_err());
    assert!(f.core.call("paper.detail", json!({"paperId":id})).unwrap_err().contains("此前绑定"));
    assert!(!f.zotero.requests.lock().unwrap()[requests..].iter().any(|request| request.contains("/children")));
    assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), original);
}

#[test]
fn roles_and_preferred_attachment_survive_refresh_and_report_deletion() {
    let f = fixture();
    let id = &f.paper["id"];
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":B,"role":"translation"})).unwrap();
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"role":"original","preferred":true})).unwrap();
    assert!(f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"role":"guess"})).is_err());
    assert!(f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":"OTHER123","role":"original"})).is_err());
    // A refresh rewrites the attachment cache; the user's choices are stored separately.
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let by_key = |key: &str| detail["attachments"].as_array().unwrap().iter().find(|a| a["key"] == key).unwrap().clone();
    assert_eq!(by_key(A)["role"], "original");
    assert_eq!(by_key(A)["preferred"], true);
    assert_eq!(by_key(B)["role"], "translation");
    assert_eq!(detail["attachmentChoice"]["attachmentKey"], A);
    assert_eq!(f.core.call("reader.load", json!({"paperId":id})).unwrap()["attachmentKey"], A);
    // The preferred attachment disappears from Zotero: say so, do not switch silently.
    f.zotero.items.lock().unwrap().retain(|item| item["key"] != A);
    f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let choice = f.core.call("attachments.resolve", json!({"paperId":id})).unwrap();
    assert_eq!(choice["status"], "preferred-unavailable");
    assert_eq!(choice["candidates"].as_array().unwrap().len(), 2);
    assert!(f.core.call("reader.load", json!({"paperId":id})).unwrap_err().contains("首选阅读附件"));
    assert_eq!(f.core.call("reader.load", json!({"paperId":id,"attachmentKey":B})).unwrap()["attachmentKey"], B);
}

#[test]
fn replaced_attachment_file_is_detected_and_old_annotations_are_flagged() {
    let f = fixture();
    let id = &f.paper["id"];
    let first = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert!(first["versionChange"].is_null());
    let annotation = f.core.call("reader.annotation.save", json!({"paperId":id,"attachmentKey":A,"page":1,"text":"original wording","sourceSnapshot":first["sourceSnapshot"]})).unwrap();
    assert_eq!(annotation["attachmentSha256"], first["sha256"]);
    let legacy = f.core.call("reader.annotation.save", json!({"paperId":id,"page":2,"text":"saved before attachments were tracked"})).unwrap();
    // B never shows A's annotation; the unattributed one waits for confirmation.
    let on_b = f.core.call("reader.annotation.list", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert!(on_b["items"].as_array().unwrap().is_empty());
    assert_eq!(on_b["unassigned"][0]["id"], legacy["id"]);
    assert_eq!(on_b["unassigned"][0]["attachmentStatus"], "unconfirmed");
    assert!(f.core.call("reader.annotation.assign", json!({"paperId":id,"attachmentKey":B})).is_err());
    f.core.call("reader.annotation.assign", json!({"paperId":id,"attachmentKey":B,"ids":[legacy["id"]],"confirmed":true})).unwrap();
    assert_eq!(f.core.call("reader.annotation.list", json!({"paperId":id,"attachmentKey":B})).unwrap()["items"][0]["id"], legacy["id"]);
    // Same attachment key, different bytes.
    let file = PathBuf::from(text(&first, "path"));
    fs::write(&file, pdf("A corrected edition of the original", 5)).unwrap();
    let second = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(second["versionChange"]["previousSha256"], first["sha256"]);
    assert_ne!(second["sha256"], first["sha256"]);
    let listed = f.core.call("reader.annotation.list", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(listed["items"][0]["attachmentStatus"], "attachment-content-changed");
    let state = f.core.attachment_state(text(&f.paper, "id"), A).unwrap();
    assert_eq!(state["versionHistory"][0]["sha256"], first["sha256"]);
    assert!(state["pageCount"].is_null());
}

#[test]
fn zotero_notes_are_complete_safe_labelled_and_never_duplicated() {
    let f = fixture();
    let id = &f.paper["id"];
    {
        let mut items = f.zotero.items.lock().unwrap();
        for index in 0..230 {
            items.push(note(&format!("N{index:07}"), PARENT, &format!("<p>Bulk note {index}</p>"), &[]));
        }
    }
    let first = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let notes = first["notes"].as_array().unwrap();
    // 3 attachments + 232 notes arrive over three pages of 100.
    assert_eq!(notes.len(), 232);
    assert_eq!(first["items"].as_array().unwrap().len(), 3);
    assert_eq!(first["childCount"], 235);
    assert_eq!(first["truncated"], false);
    assert!(f.zotero.requests.lock().unwrap().iter().any(|r| r.contains("children") && r.contains("start=200")));
    let plain = notes.iter().find(|n| n["key"] == "NOTEAAA1").unwrap();
    assert_eq!(plain["title"], "Reading note");
    assert_eq!(plain["origin"]["kind"], "zotero-note");
    assert_eq!(plain["readOnly"], true);
    let markdown = text(plain, "markdown");
    assert!(markdown.contains("Plain **note** with $x_i = 2$."));
    assert!(markdown.contains("after"));
    assert!(!markdown.contains("alert") && !markdown.contains("steal") && !markdown.contains("onclick"));
    assert!(plain.get("html").is_none());
    assert!(plain["removedElements"].as_array().unwrap().contains(&json!("script")));
    let butler = notes.iter().find(|n| n["key"] == "NOTEBBB1").unwrap();
    assert_eq!(butler["origin"]["kind"], "ai-summary-note");
    assert_eq!(butler["origin"]["basis"].as_array().unwrap().len(), 2);
    assert_eq!(butler["title"], "论文结构化阅读笔记");
    assert_eq!(butler["origin"]["generation"]["model"], "fixture-model");
    assert_eq!(butler["origin"]["generation"]["generatedAt"], "2026-11-15T07:35:41.026Z");
    assert!(!butler["origin"].to_string().contains("endpoint-private"));
    assert!(text(butler, "markdown").contains("$p(\\text{FI}|\\Theta)$"));
    assert!(!text(butler, "markdown").contains("AI_BUTLER"));
    assert!(text(butler, "markdown").contains("| Item | Value |"));
    assert!(text(butler, "markdown").contains("| RMSE | 0.12 |"));
    assert!(!text(butler, "markdown").contains("tracker.invalid"));
    // Refreshing replaces rows keyed by the Zotero item key.
    f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let rows: i64 = f.core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM attachments WHERE paper_id=?1", [text(&f.paper, "id")], |r| r.get(0)).unwrap();
    assert_eq!(rows, 235);
    // A workbench note is stored separately and leaves the Zotero notes untouched.
    f.core.call("notes.save", json!({"paperId":id,"title":"我的笔记","content":"workbench only"})).unwrap();
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(detail["zoteroNotes"].as_array().unwrap().len(), 232);
    assert_eq!(detail["workbenchNotes"][0]["source"], "workbench");
    assert_eq!(detail["workbenchNotes"][0]["readOnly"], false);
    assert!(f.zotero.requests.lock().unwrap().iter().all(|r| !r.contains("/local/authorize")));
    // Offline: the cached notes remain readable and say where they come from.
    f.core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1")).unwrap();
    let offline = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    assert_eq!(offline["source"], "cache");
    assert_eq!(offline["notes"].as_array().unwrap().len(), 232);
    assert!(offline["warning"].is_string());
}

#[test]
fn library_binding_refuses_a_different_zotero_instance() {
    let f = fixture();
    let id = &f.paper["id"];
    f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let bound = f.core.call("library.binding", json!({})).unwrap();
    assert_eq!(bound["status"], "bound");
    let other = f.temp.path().join("another-zotero");
    fs::create_dir_all(other.join("storage")).unwrap();
    f.core.call("settings.set", json!({"key":"zoteroDataDir","value":other})).unwrap();
    assert_eq!(f.core.call("library.binding", json!({})).unwrap()["status"], "mismatch");
    let refused = f.core.call("library.attachments", json!({"paperId":id})).unwrap_err();
    assert!(refused.contains("Zotero库身份"), "{refused}");
    assert!(f.core.call("library.binding.rebind", json!({})).is_err());
    let rebound = f.core.call("library.binding.rebind", json!({"confirmed":true})).unwrap();
    assert_eq!(rebound["status"], "bound");
    assert!(rebound["bound"]["previousIdentity"].is_string());
}

#[test]
fn metadata_refresh_keeps_citation_enrichment() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.save_paper(json!({"title":"Probabilistic failure prediction","doi":"10.5555/synthetic-strength-2026","source":"OpenAlex","citationCount":4,"citationStatus":"fetched","citationUpdatedAt":"2026-11-20T00:00:00Z"})).unwrap();
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(detail["paper"]["key"], PARENT);
    assert_eq!(detail["citation"]["count"], 4);
    assert_eq!(detail["citation"]["retrievedAt"], "2026-11-20T00:00:00Z");
    assert_eq!(detail["paper"]["issue"], "2");
}

#[test]
fn page_count_hint_reads_plain_page_trees_only() {
    assert_eq!(attachments::pdf_page_count_hint(&pdf("x", 7)), Some(7));
    assert_eq!(attachments::pdf_page_count_hint(b"%PDF-1.7 compressed object streams only"), None);
}

#[test]
fn server_id_binds_the_workspace_to_one_zotero_instance() {
    let f = fixture();
    let id = &f.paper["id"];
    *f.zotero.server_id.lock().unwrap() = Some("INSTANCEAAAA".into());
    let first = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    assert_eq!(first["libraryIdentity"], "zotero:INSTANCEAAAA:user");
    let bound = f.core.call("library.binding", json!({})).unwrap();
    assert_eq!(bound["status"], "bound");
    assert_eq!(bound["bound"]["basis"], "zotero-server-id");
    // Later reads name the bound instance, so Zotero itself can refuse a wrong one.
    f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    assert!(f.zotero.requests.lock().unwrap().last().unwrap().ends_with("#server-id=INSTANCEAAAA"));
    // The data directory moves together with its database: still the same library.
    let moved = f.temp.path().join("moved-zotero-data");
    fs::create_dir_all(moved.join("storage")).unwrap();
    f.core.call("settings.set", json!({"key":"zoteroDataDir","value":moved})).unwrap();
    assert_eq!(f.core.call("library.binding", json!({})).unwrap()["status"], "bound");
    assert_eq!(f.core.call("library.attachments", json!({"paperId":id})).unwrap()["libraryIdentity"], "zotero:INSTANCEAAAA:user");
    // Another instance, i.e. another library, now answers on the same port.
    *f.zotero.server_id.lock().unwrap() = Some("INSTANCEBBBB".into());
    assert_eq!(f.core.call("library.binding", json!({})).unwrap()["status"], "mismatch");
    assert!(f.core.call("library.attachments", json!({"paperId":id})).unwrap_err().contains("Zotero库身份"));
    let listed = f.core.call("library.search", json!({})).unwrap();
    assert_eq!(listed["source"], "cache");
    assert!(text(&listed, "warning").contains("Zotero库身份"));
    assert!(f.core.call("library.binding.rebind", json!({})).is_err());
    let rebound = f.core.call("library.binding.rebind", json!({"confirmed":true})).unwrap();
    assert_eq!(rebound["status"], "bound");
    assert_eq!(rebound["bound"]["identity"], "zotero:INSTANCEBBBB:user");
    assert_eq!(rebound["bound"]["previousIdentity"], "zotero:INSTANCEAAAA:user");
    // Rebinding does not authorize replacing key-only legacy caches from another library.
    let error = f.core.call("library.attachments", json!({"paperId":id})).unwrap_err();
    assert!(error.contains("另一个库") || error.contains("此前绑定"), "{error}");
    assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1",text(&f.paper,"id")).unwrap()["items"].as_array().unwrap().len(),5);
    // Zotero not running: the binding is reported as such, not as a mismatch.
    f.core.call("settings.set", json!({"key":"zoteroUrl","value":"http://127.0.0.1:1"})).unwrap();
    assert_eq!(f.core.call("library.binding", json!({})).unwrap()["status"], "bound-zotero-not-running");
    assert!(f.core.call("library.binding.rebind", json!({"confirmed":true})).is_err());
}

#[test]
fn plugin_note_generations_and_unfinished_notes_are_told_apart() {
    let origin = |tags: &[&str], title: &str, html: &str| zotero::note_origin(&tags.iter().map(|t| t.to_string()).collect::<Vec<_>>(), title, title, html);
    let old = origin(&["AI-Generated"], "AI 管家 - Paper", "<h2>AI 管家 - Paper</h2>");
    assert_eq!(old["kind"], "ai-summary-note");
    assert_eq!(old["category"], "summary");
    assert_eq!(old["reusableAsSummary"], true);
    let deep = origin(&["AI-DeepRead"], "AI 精读 - Paper", "<h1>AI 精读 - Paper</h1><!-- zab:slot:s1:done -->x<!-- zab:slot:s1:end --><!-- zab:slot:s2:pending -->");
    assert_eq!(deep["category"], "deep-read");
    assert_eq!(deep["complete"], false);
    assert_eq!(deep["reusableAsSummary"], false);
    let finished = origin(&["AI-DeepRead"], "AI Deep Reading - Paper", "<!-- zab:slot:s1:done -->x<!-- zab:slot:s1:end -->");
    assert_eq!(finished["reusableAsSummary"], true);
    let partial = origin(&["AI-Summary", "AI-Incomplete"], "AI 总结 - Paper", "");
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["reusableAsSummary"], false);
    let chat = origin(&["AI-Butler-Chat"], "对话", "");
    assert_eq!(chat["kind"], "ai-plugin-note");
    assert_eq!(chat["reusableAsSummary"], false);
    // A note the user wrote about AI is not mistaken for generated content.
    assert_eq!(origin(&["UQ"], "AI 的局限", "<p>AI 的局限与 AI 总结的问题</p>")["kind"], "zotero-note");
}

#[test]
fn note_images_are_read_only_when_they_belong_to_the_note() {
    let f = fixture();
    let id = &f.paper["id"];
    let storage = f.temp.path().join("zotero-data").join("storage");
    for (key, name, bytes) in [("IMAGEAA1", "image.png", &b"\x89PNG\r\n\x1a\nfixture"[..]), ("IMAGEDD1", "page.html", &b"<script>alert(1)</script>"[..])] {
        fs::create_dir_all(storage.join(key)).unwrap();
        fs::write(storage.join(key).join(name), bytes).unwrap();
    }
    {
        let embedded = |key: &str, parent: &str, content_type: &str, filename: &str| json!({"key":key,"version":1,"data":{"itemType":"attachment","parentItem":parent,"contentType":content_type,"filename":filename,"linkMode":"embedded_image"}});
        let mut items = f.zotero.items.lock().unwrap();
        items.push(note("NOTEIMG1", PARENT, "<p>Figure <img data-attachment-key=\"IMAGEAA1\" alt=\"Fig 1\"> inline <img src=\"data:image/png;base64,AAAA\" alt=\"small\"> foreign <img data-attachment-key=\"IMAGEBB1\"> unsynced <img data-attachment-key=\"IMAGECC1\"> page <img data-attachment-key=\"IMAGEDD1\"> remote <img src=\"https://tracker.invalid/p.png\" alt=\"pixel\"></p>", &[]));
        items.push(embedded("IMAGEAA1", "NOTEIMG1", "image/png", "image.png"));
        // Attached to another note, not downloaded, and not an image at all.
        items.push(embedded("IMAGEBB1", "NOTEAAA1", "image/png", "image.png"));
        items.push(embedded("IMAGECC1", "NOTEIMG1", "image/png", "image.png"));
        items.push(embedded("IMAGEDD1", "NOTEIMG1", "text/html", "page.html"));
    }
    // Images are resolved from the note as it was read, never from a key alone.
    assert!(f.core.call("library.note.images", json!({"paperId":id,"noteKey":"NOTEIMG1"})).unwrap_err().contains("请先读取"));
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let listed = detail["zoteroNotes"].as_array().unwrap().iter().find(|n| n["key"] == "NOTEIMG1").unwrap().clone();
    let markdown = text(&listed, "markdown");
    assert!(markdown.contains("![Fig 1](zotero-image:IMAGEAA1)") && markdown.contains("![small](zotero-inline:2)"), "{markdown}");
    assert!(markdown.contains("未加载的外部图片：pixel") && !markdown.contains("tracker.invalid"));
    // The embedded images are children of the note, so they are not attachments of the paper.
    assert_eq!(detail["attachments"].as_array().unwrap().len(), 3);
    let loaded = f.core.call("library.note.images", json!({"paperId":id,"noteKey":"NOTEIMG1"})).unwrap();
    assert!(text(&loaded["images"], "zotero-image:IMAGEAA1").starts_with("data:image/png;base64,"));
    assert_eq!(loaded["images"]["zotero-inline:2"], "data:image/png;base64,AAAA");
    assert_eq!(loaded["images"].as_object().unwrap().len(), 2);
    let failures = loaded["failures"].as_array().unwrap();
    let reason = |reference: &str| failures.iter().find(|failure| failure["ref"] == reference).map(|failure| text(failure, "error").to_string()).unwrap_or_default();
    assert!(reason("zotero-image:IMAGEBB1").contains("不属于该笔记"), "{failures:?}");
    assert!(reason("zotero-image:IMAGECC1").contains("尚未同步"), "{failures:?}");
    assert!(reason("zotero-image:IMAGEDD1").contains("不支持的图片类型"), "{failures:?}");
    assert_eq!(failures.len(), 3);
    assert!(f.core.call("library.note.images", json!({"paperId":id,"noteKey":"../secret"})).is_err());
    assert!(f.zotero.requests.lock().unwrap().iter().all(|r| !r.contains("/local/authorize")));
}

#[test]
fn detail_keeps_working_from_the_cache_when_zotero_stops() {
    let f = fixture();
    let id = &f.paper["id"];
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":B,"role":"translation","contextExcluded":true})).unwrap();
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    let read = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    // A workbench note may carry the same title as a Zotero note; they stay two records.
    f.core.call("notes.save", json!({"paperId":id,"title":"Reading note","content":"written in the workbench"})).unwrap();
    f.core.call("triage.set", json!({"paperId":id,"status":"Reading"})).unwrap();
    let online = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(online["source"], "zotero-local-api");
    assert!(online["warning"].is_null());
    // No list view was opened before: the page reads the collection names it needs itself.
    assert_eq!(online["collections"], json!([{"key":"COLL1234","name":"UQ","path":"UQ"}]));
    let listed = f.zotero.requests.lock().unwrap().iter().filter(|r| r.starts_with("/api/users/0/collections?")).count();
    assert_eq!(listed, 1);

    f.core.call("settings.set", json!({"key":"zoteroUrl","value":"http://127.0.0.1:1"})).unwrap();
    let offline = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(offline["source"], "cache");
    assert!(text(&offline, "warning").contains("Zotero"), "{}", offline["warning"]);
    assert!(offline["cachedAt"].is_string());
    assert_eq!(offline["collections"][0]["path"], "UQ");
    assert_eq!(offline["paper"]["status"], "Reading");
    assert_eq!(offline["paper"]["venue"], "Aerospace Science and Technology");
    let by_key = |detail: &Value, key: &str| detail["attachments"].as_array().unwrap().iter().find(|a| a["key"] == key).unwrap().clone();
    assert_eq!(by_key(&offline, A)["preferred"], true);
    assert_eq!(by_key(&offline, A)["available"], true);
    assert_eq!(by_key(&offline, A)["lastReadAt"].is_string(), true);
    assert_eq!(by_key(&offline, A)["changedSinceLastRead"], false);
    assert_eq!(by_key(&offline, B)["role"], "translation");
    assert_eq!(by_key(&offline, B)["contextExcluded"], true);
    assert_eq!(by_key(&offline, C)["lastReadAt"], Value::Null);
    assert_eq!(offline["attachmentChoice"]["status"], "resolved");
    assert_eq!(offline["attachmentChoice"]["by"], "preferred");
    assert_eq!(offline["attachmentChoice"]["attachmentKey"], A);
    let zotero_notes = offline["zoteroNotes"].as_array().unwrap();
    assert_eq!(zotero_notes.len(), 2);
    assert!(zotero_notes.iter().any(|n| n["title"] == "Reading note" && n["readOnly"] == true && text(n, "markdown").contains("Plain **note**")));
    assert_eq!(offline["workbenchNotes"].as_array().unwrap().len(), 1);
    assert_eq!(offline["workbenchNotes"][0]["title"], "Reading note");
    assert_eq!(offline["workbenchNotes"][0]["content"], "written in the workbench");
    // The refusal is remembered for a moment, so the remaining reads of this operation and
    // the next ones do not each wait for the same refused connection.
    assert!(f.core.zotero_refusal_remembered());
    assert_eq!(f.core.call("attachments.resolve", json!({"paperId":id})).unwrap()["attachment"]["key"], A);

    // Files are checked on disk even without Zotero: a replaced file and a missing one are reported.
    let file = PathBuf::from(text(&read, "path"));
    fs::write(&file, pdf("A corrected edition of the original", 5)).unwrap();
    let replaced = f.core.call("paper.detail", json!({"paperId":id,"refresh":false})).unwrap();
    assert_eq!(replaced["source"], "cache");
    assert_eq!(by_key(&replaced, A)["available"], true);
    assert_eq!(by_key(&replaced, A)["changedSinceLastRead"], true);
    assert_eq!(by_key(&replaced, B)["changedSinceLastRead"], false);
    fs::remove_file(&file).unwrap();
    let missing = f.core.call("paper.detail", json!({"paperId":id,"refresh":false})).unwrap();
    assert_eq!(by_key(&missing, A)["available"], false);
    assert_eq!(missing["attachmentChoice"]["status"], "preferred-unavailable");
    assert!(text(&missing["attachmentChoice"], "message").contains("首选阅读附件"));
    assert_eq!(missing["preferredAttachmentKey"], A);

    // Zotero is back at its address: the next read is live again, without waiting.
    f.core.call("settings.set", json!({"key":"zoteroUrl","value":f.zotero.url})).unwrap();
    assert!(!f.core.zotero_refusal_remembered());
    let back = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(back["source"], "zotero-local-api");
    assert!(back["warning"].is_null());
    assert!(f.zotero.requests.lock().unwrap().iter().all(|r| !r.contains("/local/authorize")));
}

#[test]
fn detail_reports_a_file_replaced_since_it_was_last_read() {
    let f = fixture();
    let id = &f.paper["id"];
    let by_key = |detail: &Value, key: &str| detail["attachments"].as_array().unwrap().iter().find(|a| a["key"] == key).unwrap().clone();
    let never_read = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(by_key(&never_read, A)["changedSinceLastRead"], false);
    assert!(by_key(&never_read, A)["lastReadAt"].is_null());
    let read = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(by_key(&f.core.call("paper.detail", json!({"paperId":id})).unwrap(), A)["changedSinceLastRead"], false);
    fs::write(PathBuf::from(text(&read, "path")), pdf("A corrected edition of the original", 5)).unwrap();
    let changed = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(by_key(&changed, A)["changedSinceLastRead"], true);
    assert_eq!(by_key(&changed, B)["changedSinceLastRead"], false);
    // Reading the new file settles it: the detail page stops reporting a change.
    assert!(f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap()["versionChange"].is_object());
    assert_eq!(by_key(&f.core.call("paper.detail", json!({"paperId":id})).unwrap(), A)["changedSinceLastRead"], false);
}

#[test]
fn a_closed_zotero_port_is_recognised_without_a_long_wait() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    assert!(zotero::port_accepts(&address));
    drop(listener);
    let started = std::time::Instant::now();
    assert!(!zotero::port_accepts(&address));
    assert!(started.elapsed() < std::time::Duration::from_millis(1500), "{:?}", started.elapsed());
}

#[test]
fn a_zotero_started_later_is_found_by_the_next_request() {
    let f = fixture();
    // An address nothing listens on yet.
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    f.core.call("settings.set", json!({"key":"zoteroUrl","value":format!("http://{address}")})).unwrap();
    assert!(f.core.zotero_get("items/top?limit=1").unwrap_err().contains("本机连接失败"));
    assert!(f.core.zotero_refusal_remembered());
    // The requests that follow at once do not wait for the same refusal again.
    let started = std::time::Instant::now();
    for _ in 0..5 {
        assert!(f.core.zotero_get("items/top?limit=1").is_err());
    }
    assert!(started.elapsed() < std::time::Duration::from_millis(500), "{:?}", started.elapsed());
    // Later, with Zotero still closed, one short connection attempt decides.
    f.core.zotero_age_refusal();
    let started = std::time::Instant::now();
    assert!(f.core.zotero_get("items/top?limit=1").is_err());
    assert!(started.elapsed() < std::time::Duration::from_millis(1500), "{:?}", started.elapsed());
    assert!(f.core.zotero_refusal_remembered());
    // Zotero is started on that address: the next request after the window reaches it.
    let listener = std::net::TcpListener::bind(address).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
            }
            // A connection that only checks whether the port is open sends nothing.
            if !buffer.is_empty() {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nTotal-Results: 0\r\nConnection: close\r\n\r\n[]");
            }
        }
    });
    f.core.zotero_age_refusal();
    let (items, _) = f.core.zotero_get("items/top?limit=1").unwrap();
    assert_eq!(items, json!([]));
    assert!(!f.core.zotero_refusal_remembered());
}

fn linked_pdf_fixture() -> (Fixture, PathBuf) {
    let f = fixture();
    let directory = f.temp.path().join("external PDFs");
    fs::create_dir_all(&directory).unwrap();
    let file = directory.join("连续纤维 100% 研究.PDF");
    fs::write(&file, pdf("Linked original", 3)).unwrap();
    {
        let mut items = f.zotero.items.lock().unwrap();
        items.retain(|item| !matches!(text(item, "key"), B | C));
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["linkMode"] = json!("linked_file");
        item["data"]["filename"] = Value::Null;
        item["data"]["contentType"] = Value::Null;
        item["testFileUrl"] = json!(url::Url::from_file_path(&file).unwrap().to_string());
    }
    (f, file)
}

#[test]
fn linked_pdf_url_endpoint_loads_the_actual_file_and_preserves_notes() {
    let (f, file) = linked_pdf_fixture();
    let id = &f.paper["id"];
    let local = f.core.call("notes.save", json!({"paperId":id,"title":"Local note","content":"Manual $x_i$ content"})).unwrap();
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let linked = &detail["attachments"][0];
    assert_eq!(linked["key"], A);
    assert_eq!(linked["path"], json!(file));
    assert_eq!(linked["isPdf"], true);
    assert_eq!(linked["available"], true);
    let resolved = f.core.call("attachments.resolve", json!({"paperId":id})).unwrap();
    assert_eq!(resolved["attachment"]["key"], A);
    let read = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(read["sha256"], hash(&fs::read(&file).unwrap()));
    assert_eq!(PathBuf::from(text(&read,"path")), file.canonicalize().unwrap());
    let again = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(detail["zoteroNotes"], again["zoteroNotes"]);
    assert_eq!(again["zoteroNotes"].as_array().unwrap().len(), 2);
    assert!(again["zoteroNotes"].as_array().unwrap().iter().any(|note| note["origin"]["kind"] == "ai-summary-note"));
    let saved = f.core.call("notes.list", json!({"paperId":id})).unwrap();
    assert!(saved["items"].as_array().unwrap().iter().any(|note| note["id"] == local["note"]["id"]));
    let requests = f.zotero.requests.lock().unwrap();
    assert!(requests.iter().any(|request| request.ends_with("/file/view/url")));
    assert!(requests.iter().all(|request| !request.contains("/local/authorize") && !request.ends_with("/file/view")));
}

#[test]
fn linked_pdf_absolute_path_remains_usable_when_url_endpoint_is_unsupported() {
    let (f, file) = linked_pdf_fixture();
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["testFileUrl"] = Value::Null;
        item["data"]["path"] = json!(file);
    }
    let read = f.core.call("reader.load", json!({"paperId":f.paper["id"],"attachmentKey":A})).unwrap();
    assert_eq!(PathBuf::from(text(&read,"path")), file.canonicalize().unwrap());
    assert_eq!(read["sha256"], hash(&fs::read(file).unwrap()));
}

#[test]
fn linked_pdf_failed_path_endpoint_keeps_other_pdfs_and_notes_visible() {
    let f = fixture();
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["linkMode"] = json!("linked_file");
        item["testFileUrlStatus"] = json!(500);
    }
    let detail = f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
    assert_eq!(detail["zoteroNotes"].as_array().unwrap().len(), 2);
    let attachments = detail["attachments"].as_array().unwrap();
    assert_eq!(attachments.len(), 3);
    assert_eq!(attachments.iter().find(|item| item["key"] == A).unwrap()["available"], false);
    assert!(attachments.iter().filter(|item| item["key"] != A).all(|item| item["available"] == true));
    assert_eq!(f.core.call("attachments.resolve", json!({"paperId":f.paper["id"],"attachmentKey":B})).unwrap()["status"], "resolved");
}

#[test]
fn linked_pdf_transport_failure_keeps_other_pdfs_and_notes_visible() {
    for failure in ["testFileUrlDisconnect", "testFileUrlTruncated"] {
        let f = fixture();
        {
            let mut items = f.zotero.items.lock().unwrap();
            let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
            item["data"]["linkMode"] = json!("linked_file");
            item[failure] = json!(true);
        }
        let detail = f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
        assert_eq!(detail["zoteroNotes"].as_array().unwrap().len(), 2, "{failure}");
        let items = detail["attachments"].as_array().unwrap();
        let linked = items.iter().find(|item| item["key"] == A).unwrap();
        assert_eq!(linked["available"], false, "{failure}");
        assert!(!text(linked, "pathWarning").is_empty(), "{failure}");
        assert!(items.iter().filter(|item| item["key"] != A).all(|item| item["available"] == true), "{failure}");
        assert_eq!(f.core.call("attachments.resolve", json!({"paperId":f.paper["id"],"attachmentKey":B})).unwrap()["status"], "resolved", "{failure}");
    }
}

#[test]
fn linked_pdf_transport_failure_preserves_absolute_path_fallback_and_identity_refusal() {
    let (f, file) = linked_pdf_fixture();
    *f.zotero.server_id.lock().unwrap() = Some("instance-A".into());
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["path"] = json!(file);
        item["testFileUrlTruncated"] = json!(true);
    }
    let read = f.core.call("reader.load", json!({"paperId":f.paper["id"],"attachmentKey":A})).unwrap();
    assert_eq!(read["sha256"], hash(&fs::read(&file).unwrap()));
    *f.zotero.server_id.lock().unwrap() = Some("instance-B".into());
    let mut children = f.zotero.items.lock().unwrap().clone();
    assert!(f.core.resolve_zotero_file_urls(&mut children).unwrap_err().contains("Zotero库身份"));
}

#[test]
fn linked_pdf_relative_base_path_is_resolved_by_zotero_and_shared_projection() {
    let (f, file) = linked_pdf_fixture();
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["path"] = json!("attachments:research/连续纤维 100% 研究.PDF");
    }
    let mut children = f.zotero.items.lock().unwrap().clone();
    f.core.resolve_zotero_file_urls(&mut children).unwrap();
    let child = children.iter().find(|item| item["key"] == A).unwrap();
    let projected = zotero::project_child(child, text(&f.paper,"id"), "test-library", None).unwrap();
    assert_eq!(projected["path"], json!(file));
    let detail = f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
    for field in ["path", "isPdf", "available", "bytes"] {
        assert_eq!(projected[field], detail["attachments"][0][field], "{field}");
    }
}

#[test]
fn linked_pdf_missing_or_unresolved_does_not_borrow_same_named_storage_file() {
    let (f, file) = linked_pdf_fixture();
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["filename"] = json!("original.pdf");
        item["data"]["contentType"] = json!("application/pdf");
    }
    fs::remove_file(&file).unwrap();
    let listed = f.core.call("library.attachments", json!({"paperId":f.paper["id"]})).unwrap();
    assert_eq!(listed["items"][0]["path"], json!(file));
    assert_eq!(listed["items"][0]["available"], false);
    assert_eq!(f.core.call("attachments.resolve", json!({"paperId":f.paper["id"],"attachmentKey":A})).unwrap()["status"], "unavailable");
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["testFileUrl"] = Value::Null;
        item["data"]["path"] = json!("attachments:../unknown.pdf");
    }
    let unresolved = f.core.call("library.attachments", json!({"paperId":f.paper["id"]})).unwrap();
    assert!(unresolved["items"][0]["path"].is_null());
    assert_eq!(unresolved["items"][0]["available"], false);
}

#[test]
fn linked_pdf_local_file_uri_decodes_unicode_spaces_and_literal_percent() {
    let (f, file) = linked_pdf_fixture();
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["linkMode"] = json!("linked_url");
        item["data"]["url"] = item["testFileUrl"].clone();
    }
    let read = f.core.call("reader.load", json!({"paperId":f.paper["id"],"attachmentKey":A})).unwrap();
    assert_eq!(PathBuf::from(text(&read,"path")), file.canonicalize().unwrap());
    assert_eq!(read["sha256"], hash(&fs::read(file).unwrap()));
}

#[test]
fn linked_pdf_remote_url_is_unavailable_even_with_same_named_storage() {
    let (f, _) = linked_pdf_fixture();
    {
        let mut items = f.zotero.items.lock().unwrap();
        let item = items.iter_mut().find(|item| item["key"] == A).unwrap();
        item["data"]["linkMode"] = json!("linked_url");
        item["data"]["filename"] = json!("original.pdf");
        item["data"]["contentType"] = json!("application/pdf");
        item["data"]["url"] = json!("https://example.invalid/original.pdf");
    }
    let listed = f.core.call("library.attachments", json!({"paperId":f.paper["id"]})).unwrap();
    assert_eq!(listed["items"][0]["available"], false);
    assert!(listed["items"][0]["path"].is_null());
    assert_eq!(f.core.call("attachments.resolve", json!({"paperId":f.paper["id"]})).unwrap()["status"], "no-available-pdf");
}

#[test]
fn linked_pdf_old_negative_cache_refreshes_without_zotero_version_change() {
    let (f, file) = linked_pdf_fixture();
    let id = text(&f.paper, "id");
    let listing = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let mut old = listing["items"][0].clone();
    old["path"] = Value::Null;
    old["available"] = json!(false);
    old.as_object_mut().unwrap().remove("pathResolutionVersion");
    f.core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE key=?2", params![old.to_string(), A]).unwrap();
    let requests_before = f.zotero.requests.lock().unwrap().len();
    let resolved = f.core.call("attachments.resolve", json!({"paperId":id})).unwrap();
    assert_eq!(resolved["status"], "resolved");
    assert_eq!(resolved["attachment"]["path"], json!(file));
    assert_eq!(resolved["attachment"]["version"], old["version"]);
    assert!(f.zotero.requests.lock().unwrap().len() > requests_before);
}

#[test]
fn linked_pdf_cached_file_survives_offline_and_detects_missing_restored_and_changed_content() {
    let (f, file) = linked_pdf_fixture();
    let id = &f.paper["id"];
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    let first = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let notes = f.core.call("paper.detail", json!({"paperId":id})).unwrap()["zoteroNotes"].clone();
    f.core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1")).unwrap();
    let offline = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(offline["zoteroNotes"], notes);
    assert_eq!(offline["attachmentChoice"]["status"], "resolved");
    let second = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(second["sha256"], first["sha256"]);
    fs::remove_file(&file).unwrap();
    assert_eq!(f.core.call("attachments.resolve", json!({"paperId":id})).unwrap()["status"], "preferred-unavailable");
    fs::write(&file, pdf("Replaced linked original", 4)).unwrap();
    let replaced = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_ne!(replaced["sha256"], first["sha256"]);
    assert!(replaced["versionChange"].is_object());
    assert_eq!(replaced["attachmentKey"], A);
}

#[test]
fn citation_count_names_the_lookup_it_came_from_or_no_source_at_all() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    let record = json!({"title":"Probabilistic failure prediction","doi":"10.5555/synthetic-strength-2026"});
    let with = |extra: Value| {
        let mut paper = record.clone();
        for (key, value) in extra.as_object().unwrap() {
            paper[key] = value.clone();
        }
        paper
    };
    // Nothing was looked up: no count and, in particular, no zero.
    let none = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert!(none["citation"]["count"].is_null());
    assert_eq!(none["citation"]["status"], "尚未查询");
    assert!(none["citation"].get("source").is_none());
    f.core.save_paper(with(json!({"source":"OpenAlex","citationCount":4,"citationStatus":"fetched","citationUpdatedAt":"2026-11-20T00:00:00Z"}))).unwrap();
    let openalex = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(openalex["citation"], json!({"count":4,"source":"OpenAlex","retrievedAt":"2026-11-20T00:00:00Z","status":"fetched"}));
    // A later Crossref lookup delivers the count now shown; it is not attributed to OpenAlex.
    f.core.save_paper(with(json!({"source":"Crossref","citationCount":7,"citationStatus":"fetched","citationUpdatedAt":"2026-11-22T00:00:00Z"}))).unwrap();
    let crossref = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(crossref["citation"]["count"], 7);
    assert_eq!(crossref["citation"]["source"], "Crossref");
    assert_eq!(crossref["citation"]["retrievedAt"], "2026-11-22T00:00:00Z");
    // A real zero is a result of a lookup and keeps its source.
    f.core.save_paper(with(json!({"source":"OpenAlex","citationCount":0,"citationStatus":"fetched","citationUpdatedAt":"2026-11-23T00:00:00Z"}))).unwrap();
    let zero = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(zero["citation"]["count"], 0);
    assert_eq!(zero["citation"]["source"], "OpenAlex");
    // A count no lookup accounts for is shown without a source rather than with a guessed one.
    f.core.save_paper(with(json!({"citationCount":9,"citationUpdatedAt":"2026-11-24T00:00:00Z"}))).unwrap();
    let unknown = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    assert_eq!(unknown["citation"]["count"], 9);
    assert!(unknown["citation"]["source"].is_null(), "{}", unknown["citation"]);
    // The paper is still the Zotero item it was.
    assert_eq!(unknown["paper"]["key"], PARENT);
    assert_eq!(unknown["paper"]["venue"], "Aerospace Science and Technology");
}
