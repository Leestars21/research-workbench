//! Summaries: templates, checks, runs with a stand-in model, versions, notes and the
//! Zotero write flow against a simulated Zotero. Nothing here reaches a real model or a
//! real Zotero; these are unit and simulated-protocol tests.

use super::*;
use crate::attachment_tests::{fixture, Fixture};
use crate::test_support::{core as empty_core, serve};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

#[path = "workflow_tests.rs"]
mod workflow_tests;

const A: &str = "ATTACHA1";
const B: &str = "ATTACHB1";
const C: &str = "ATTACHC1";

fn done(answer: &str) -> Value {
    json!({"status":"done","text":answer,"model":"fake-model-1","route":"agent","truncated":false,"elapsedMs":7})
}
/// Plays the shell: answers every request of a run with `answer(request)`.
fn drive(core: &Core, started: &Value, answer: impl Fn(&Value) -> Value) -> Value {
    assert_eq!(started["status"], "started", "{started}");
    let mut next = started["next"].clone();
    let mut last = started.clone();
    while !next.is_null() {
        last = core.call("summaries.run.record", json!({"runId":next["runId"],"stepId":next["stepId"],"outcome":answer(&next)})).unwrap();
        next = last["next"].clone();
    }
    last
}
/// Replaces the cache of attachment A with a paper that has the usual sections.
fn sectioned(f: &Fixture) {
    let long = |word: &str, n: usize| (0..n).map(|i| format!("{word} sentence {i} about the heteroscedastic calibration of composite structures under uncertainty.")).collect::<Vec<_>>().join(" ");
    let blocks = json!([
        {"type":"text","text":"Abstract","text_level":2,"page_idx":0},
        {"type":"text","text":long("ABSTRACT", 3),"page_idx":0},
        {"type":"text","text":"1. Introduction","text_level":2,"page_idx":0},
        {"type":"text","text":long("INTRO", 6),"page_idx":0},
        {"type":"text","text":"2. Methodology","text_level":2,"page_idx":1},
        {"type":"text","text":long("METHOD", 6),"page_idx":1},
        {"type":"image","image_caption":["Fig. 1. Framework overview."],"page_idx":1},
        {"type":"text","text":"3. Results and discussion","text_level":2,"page_idx":2},
        {"type":"text","text":long("RESULT", 6),"page_idx":2},
        {"type":"text","text":"4. Conclusions","text_level":2,"page_idx":2},
        {"type":"text","text":long("CONCLUSION", 3),"page_idx":2},
        {"type":"text","text":"References","text_level":2,"page_idx":2},
        {"type":"ref_text","text":"[1] A reference.","page_idx":2},
        {"type":"text","text":"Declaration of competing interest","text_level":2,"page_idx":2},
        {"type":"text","text":long("DECLARATION", 2),"page_idx":2}
    ]);
    fs::write(f.caches.join("101").join("content_list.json"), blocks.to_string()).unwrap();
    fs::write(f.caches.join("101").join("full.md"), "# rewritten").unwrap();
    f.core.mineru_invalidate();
}
fn scan(dir: &std::path::Path, needle: &[u8]) -> bool {
    fs::read_dir(dir).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() { scan(&path, needle) } else { fs::read(&path).map(|bytes| bytes.windows(needle.len()).any(|w| w == needle)).unwrap_or(false) }
    })
}

#[test]
fn built_in_templates_are_valid_and_cover_the_three_modes() {
    let (_temp, core) = empty_core();
    let listed = core.call("summaries.templates.list", json!({})).unwrap();
    let items = listed["items"].as_array().unwrap();
    let names: Vec<&str> = items.iter().map(|t| text(t, "name")).collect();
    assert_eq!(names, ["快速阅读摘要", "详细论文分析", "组会文献汇报", "方法与模型拆解", "实验数据与结果提取", "优缺点和局限性分析"]);
    assert!(items.iter().all(|t| t["builtin"] == true && t["overridden"] == false && t["version"] == if matches!(text(t,"id"),"builtin-quick"|"builtin-detailed") { 2 } else { 1 } && t["issues"].as_array().unwrap().is_empty()), "{listed}");
    assert_eq!(listed["defaultId"], "builtin-quick");
    let modes: HashSet<&str> = items.iter().map(|t| text(t, "mode")).collect();
    assert_eq!(modes.len(), 3);
    assert_eq!(items.iter().find(|t| t["id"] == "builtin-journal-club").unwrap()["calls"], 4);
    assert_eq!(listed["variables"].as_array().unwrap().len(), 9);
    // Every built-in renders against sample values without leaving a placeholder behind.
    for template in items {
        let preview = core.call("summaries.templates.preview", json!({"templateId":template["id"]})).unwrap();
        assert_eq!(preview["ok"], true, "{preview}");
        assert_eq!(preview["sample"], true);
        for step in preview["steps"].as_array().unwrap() {
            let prompt = text(step, "prompt");
            assert!(!prompt.contains("{{") && prompt.contains("不得捏造") || step["kind"] == "merge" && prompt.contains("不新增"), "{prompt}");
        }
    }
}

#[test]
fn template_validation_reports_unknown_missing_overlong_and_malformed_input() {
    let (_temp, core) = empty_core();
    let codes = |template: Value| -> Vec<String> {
        let result = core.call("summaries.templates.validate", json!({"template":template})).unwrap();
        assert_eq!(result["ok"], result["errors"].as_array().unwrap().is_empty());
        result["errors"].as_array().unwrap().iter().map(|e| text(e, "code").to_string()).collect()
    };
    let single = |prompt: &str| json!({"name":"t","mode":"single","steps":[{"title":"s","prompt":prompt}]});
    assert!(codes(single("《{{title}}》 {{evidence}}")).is_empty());
    assert_eq!(codes(single("{{Title}} {{evidence}}")), ["unknown-variable"]);
    let hinted = core.call("summaries.templates.validate", json!({"template":single("{{Title}} {{evidence}}")})).unwrap();
    assert!(text(&hinted["errors"][0], "message").contains("{{title}}"), "{hinted}");
    assert_eq!(hinted["variables"]["unknown"], json!(["Title"]));
    assert_eq!(codes(single("only {{title}}")), ["missing-variable"]);
    assert_eq!(codes(single("{{title {{evidence}}")), ["format"]);
    assert_eq!(codes(single("{{}} {{evidence}}")), ["format"]);
    assert_eq!(codes(single("")), ["format"]);
    assert_eq!(codes(single(&format!("{{{{evidence}}}} {}", "长".repeat(12_001)))), ["too-long"]);
    assert_eq!(codes(single("{{evidence}} {{stageResults}}")), ["unknown-variable"]);
    // LaTeX braces are not placeholders.
    assert!(codes(single("保留公式 $\\frac{1}{\\sigma^{2}}$ 原样。{{title}} {{evidence}}")).is_empty());
    let mut too_much = single("{{title}} {{evidence}}");
    too_much["maxCharacters"] = json!(500_000);
    assert_eq!(codes(too_much), ["context-too-long"]);
    assert_eq!(codes(json!({"name":"t","mode":"staged","steps":[{"title":"only","prompt":"{{evidence}}"}]})), ["format"]);
    assert_eq!(codes(json!({"name":"t","mode":"round-robin","steps":[{"title":"s","prompt":"{{evidence}}"}]})), ["format"]);
    assert_eq!(codes(json!({"name":"","mode":"single","steps":[{"prompt":"{{evidence}}"}]})), ["format"]);
    let merge = |prompt: &str| json!({"name":"t","mode":"staged-merge","steps":[{"title":"a","prompt":"{{evidence}}"},{"title":"b","prompt":"{{evidence}}","focus":["method"]}],"merge":{"prompt":prompt}});
    assert!(codes(merge("整合《{{title}}》：{{stageResults}}")).is_empty());
    assert_eq!(codes(merge("整合：{{title}}")), ["missing-variable"]);
    assert_eq!(codes(merge("{{stageResults}} {{evidence}}")), ["unknown-variable"]);
    assert_eq!(codes(json!({"name":"t","mode":"single","steps":[{"title":"s","prompt":"{{evidence}}","focus":["everything"]}]})), ["format"]);
    // A pasted key is refused; a hyphenated phrase is not mistaken for one.
    assert_eq!(codes(single(concat!("{{evidence}} 使用 sk-proj-", "public-fixture-token-", "01234567890123456789012345 访问"))), ["secret"]);
    assert!(codes(single("{{title}} {{evidence}} risk-informed-decision-making-framework")).is_empty());
    assert!(core.call("summaries.templates.save", json!({"template":single("no variables")})).unwrap_err().contains("缺少必要变量"));
    assert_eq!(core.call("summaries.templates.validate", json!({"template":single("{{evidence}}")})).unwrap()["warnings"][0]["code"], "recommended-variable");
}

#[test]
fn custom_templates_and_overrides_are_kept_exported_and_restorable() {
    let (temp, core) = empty_core();
    let body = json!({"name":"我的模板","description":"自用","mode":"single","language":"English","maxCharacters":30000,"steps":[{"title":"要点","prompt":"Summarise {{title}}.\n{{evidence}}"}]});
    let created = core.call("summaries.templates.save", json!({"template":body})).unwrap();
    let custom_id = text(&created, "id").to_string();
    assert!(custom_id.starts_with("custom-"));
    assert_eq!(created["version"], 1);
    assert_eq!(created["builtin"], false);
    assert!(core.call("summaries.templates.save", json!({"template":{"id":"custom-missing","name":"x","steps":[{"prompt":"{{evidence}}"}]}})).unwrap_err().contains("不存在"));
    // Saving it again unchanged keeps the version; a changed prompt raises it.
    let mut edit = body.clone();
    edit["id"] = json!(custom_id);
    assert_eq!(core.call("summaries.templates.save", json!({"template":edit})).unwrap()["version"], 1);
    edit["steps"][0]["prompt"] = json!("Summarise {{title}} briefly.\n{{evidence}}");
    assert_eq!(core.call("summaries.templates.save", json!({"template":edit})).unwrap()["version"], 2);
    let copy = core.call("summaries.templates.duplicate", json!({"id":custom_id})).unwrap();
    assert_eq!(copy["name"], "我的模板 副本");
    assert_ne!(copy["id"], created["id"]);
    assert_eq!(core.call("summaries.templates.default", json!({"id":custom_id})).unwrap()["defaultId"], custom_id.as_str());
    assert_eq!(core.call("summaries.templates.get", json!({})).unwrap()["id"], custom_id.as_str());

    // A built-in can be replaced by the user's copy and restored.
    let builtin = core.call("summaries.templates.get", json!({"id":"builtin-quick"})).unwrap();
    assert_eq!(core.call("summaries.templates.save", json!({"template":builtin})).unwrap()["overridden"], false, "saving it unchanged is not a modification");
    let mut changed = builtin.clone();
    changed["steps"][0]["prompt"] = json!("我的写法：{{title}}\n{{evidence}}");
    let overridden = core.call("summaries.templates.save", json!({"template":changed})).unwrap();
    assert_eq!(overridden["id"], "builtin-quick");
    assert_eq!(overridden["builtin"], true);
    assert_eq!(overridden["overridden"], true);
    assert_ne!(overridden["fingerprint"], builtin["fingerprint"]);
    assert!(core.call("summaries.templates.delete", json!({"id":"builtin-quick"})).unwrap_err().contains("不能删除"));

    // Export holds the user's templates and nothing but template fields.
    let exported = core.call("summaries.templates.export", json!({"save":true})).unwrap();
    assert_eq!(exported["count"], 3);
    let file = fs::read_to_string(text(&exported, "path")).unwrap();
    let document: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(document["format"], "research-workbench.summary-templates");
    let allowed = ["id", "name", "description", "mode", "language", "maxCharacters", "steps", "merge", "version"];
    assert!(document["templates"].as_array().unwrap().iter().all(|t| t.as_object().unwrap().keys().all(|k| allowed.contains(&k.as_str()))), "{file}");

    // Import: unknown fields (a key someone put in the file) are not stored; clashes are renamed.
    let mut hostile = document.clone();
    let hostile_api_key = concat!("sk-", "public-fixture-token-", "01234567890123456789012345");
    let hostile_authorization = "Bearer should-never-be-stored-1234567890";
    hostile["templates"][0]["apiKey"] = json!(hostile_api_key);
    hostile["templates"][0]["steps"][0]["headers"] = json!({"Authorization":hostile_authorization});
    let imported = core.call("summaries.templates.import", json!({"text":hostile.to_string()})).unwrap();
    assert_eq!(imported["imported"].as_array().unwrap().len(), 3, "{imported}");
    assert!(imported["imported"].as_array().unwrap().iter().all(|t| text(t, "name").ends_with("（导入）")));
    let again = core.call("summaries.templates.import", json!({"text":file,"onConflict":"skip"})).unwrap();
    assert_eq!(again["skipped"].as_array().unwrap().len(), 3, "same id or same content is not imported twice: {again}");
    assert!(again["imported"].as_array().unwrap().is_empty());
    let bad = core.call("summaries.templates.import", json!({"text":json!([{"name":"坏模板","steps":[{"prompt":"{{nope}}"}]}]).to_string()})).unwrap();
    assert_eq!(bad["rejected"][0]["name"], "坏模板");
    assert!(bad["imported"].as_array().unwrap().is_empty());
    assert!(core.call("summaries.templates.import", json!({"text":"not json"})).unwrap_err().contains("JSON"));
    assert!(core.call("summaries.templates.import", json!({"text":"{\"format\":\"other\",\"templates\":[]}"})).unwrap_err().contains("不受支持"));

    // Restoring defaults drops the override and leaves the user's own templates alone.
    let restored = core.call("summaries.templates.reset", json!({"all":true})).unwrap();
    assert_eq!(restored["restored"], 1);
    assert_eq!(core.call("summaries.templates.get", json!({"id":"builtin-quick"})).unwrap()["overridden"], false);
    drop(core);
    assert!(!scan(temp.path(), hostile_api_key.as_bytes()));
    assert!(!scan(temp.path(), b"public-fixture-token-"));
    assert!(!scan(temp.path(), hostile_authorization.as_bytes()));
    assert!(!scan(temp.path(), b"should-never-be-stored"));
    let reopened = Core::open(temp.path()).unwrap();
    let kept = reopened.call("summaries.templates.list", json!({})).unwrap();
    assert_eq!(kept["items"].as_array().unwrap().iter().filter(|t| t["builtin"] == false).count(), 5);
    assert_eq!(kept["defaultId"], custom_id.as_str());
    assert_eq!(reopened.call("summaries.templates.get", json!({"id":custom_id})).unwrap()["version"], 2);
    // Deleting the default falls back to the built-in default.
    reopened.call("summaries.templates.delete", json!({"id":custom_id})).unwrap();
    assert_eq!(reopened.call("summaries.templates.list", json!({})).unwrap()["defaultId"], "builtin-quick");
    // An edited copy of a built-in that a later version no longer ships stays available as
    // the user's own template instead of disappearing.
    let retired = json!({"name":"旧版内置模板（我改过）","mode":"single","steps":[{"id":"s1","title":"总结","prompt":"{{title}}\n{{evidence}}","focus":[]}],"version":3,"basedOnBuiltinVersion":1});
    reopened.db.lock().unwrap().execute("INSERT INTO summary_templates(id,data,updated_at) VALUES('builtin-retired',?1,'2026-01-01T00:00:00Z')", [retired.to_string()]).unwrap();
    let kept = reopened.call("summaries.templates.get", json!({"id":"builtin-retired"})).unwrap();
    assert_eq!(kept["builtin"], false);
    assert_eq!(kept["version"], 3);
    assert!(kept["issues"].as_array().unwrap().is_empty());
    assert_eq!(reopened.call("summaries.templates.reset", json!({"all":true})).unwrap()["restored"], 0, "restoring built-ins does not touch it");
    assert_eq!(reopened.call("summaries.templates.delete", json!({"id":"builtin-retired"})).unwrap()["deleted"], true);
}

#[test]
fn checks_report_existing_summaries_full_text_cache_attachment_and_abstract() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    let check = |args: Value| f.core.call("summaries.prepare", args).unwrap()["items"][0].clone();
    // The note a Zotero plugin wrote counts as an existing summary: nothing is regenerated by default.
    let reused = check(json!({"papers":[{"paperId":id,"attachmentKey":A}]}));
    assert_eq!(reused["decision"], "existing");
    assert!(text(&reused, "message").contains("Zotero 插件"), "{reused}");
    assert_eq!(reused["existing"]["pluginNotes"][0]["key"], "NOTEBBB1");
    assert_eq!(reused["existing"]["pluginNotes"][0]["reusable"], true);
    assert_eq!(reused["existing"]["pluginNotes"][0]["model"], "fixture-model");
    assert!(reused["existing"]["pluginNotes"][0].get("markdown").is_none());
    // Three PDFs and no decision: the user has to choose; nothing is picked.
    let ambiguous = check(json!({"papers":[id],"regenerate":true}));
    assert_eq!(ambiguous["decision"], "needs-attachment");
    assert_eq!(ambiguous["attachment"]["status"], "ambiguous");
    assert_eq!(ambiguous["attachment"]["candidates"].as_array().unwrap().len(), 3);
    // An attachment with a cache is expected to be read as full text; the cache is not parsed yet.
    let ready = check(json!({"papers":[{"paperId":id,"attachmentKey":A,"regenerate":true}]}));
    assert_eq!(ready["decision"], "ready");
    assert_eq!(ready["expectedLevel"], "fulltext-mineru");
    assert_eq!(ready["fulltext"]["mineru"], "cache-found");
    assert_eq!(ready["attachment"]["by"], "explicit");
    // No cache, no text layer and no abstract yet: nothing to summarise.
    assert_eq!(check(json!({"papers":[{"paperId":id,"attachmentKey":C}],"regenerate":true}))["decision"], "unavailable");
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let abstract_only = check(json!({"papers":[{"paperId":id,"attachmentKey":C}],"regenerate":true}));
    assert_eq!(abstract_only["decision"], "abstract-only");
    assert_eq!(abstract_only["abstractOnly"], true);
    assert_eq!(abstract_only["expectedLevel"], "metadata-abstract");
    let allowed = check(json!({"papers":[{"paperId":id,"attachmentKey":C}],"regenerate":true,"allowAbstractOnly":true}));
    assert_eq!(allowed["decision"], "ready");
    assert!(text(&allowed, "message").contains("仅依据摘要"));
    // Roles the user set decide the attachment; without a matching role nothing is guessed.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":B,"role":"translation"})).unwrap();
    let translation = check(json!({"papers":[id],"regenerate":true,"attachmentScope":"translation"}));
    assert_eq!(translation["attachment"]["attachmentKey"], B);
    assert_eq!(translation["attachment"]["by"], "role-translation");
    assert_eq!(translation["attachment"]["label"], "译文");
    let original = check(json!({"papers":[id],"regenerate":true,"attachmentScope":"original"}));
    assert_eq!(original["decision"], "needs-attachment");
    assert_eq!(original["attachment"]["status"], "no-role-match");
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    assert_eq!(check(json!({"papers":[id],"regenerate":true}))["attachment"]["by"], "preferred");
    assert!(f.core.call("summaries.prepare", json!({"papers":[id],"attachmentScope":"first"})).is_err());
    assert!(f.core.call("summaries.prepare", json!({"papers":[]})).is_err());
    let totals = f.core.call("summaries.prepare", json!({"papers":[id, {"paperId":id,"attachmentKey":C}, "zotero-NOSUCH99"],"regenerate":true})).unwrap();
    assert_eq!(totals["totals"], json!({"total":3,"ready":1,"existing":0,"needsAttachment":0,"abstractOnly":1,"unavailable":1}));
    assert_eq!(totals["template"]["id"], "builtin-quick");
    // Targets: explicit papers are de-duplicated, a collection is read from Zotero.
    let targets = f.core.call("summaries.targets", json!({"papers":[id, id, {"paperId":id,"attachmentKey":B}, "zotero-NOSUCH99"]})).unwrap();
    assert_eq!(targets["total"], 2);
    assert_eq!(targets["missing"][0]["paperId"], "zotero-NOSUCH99");
    let collection = f.core.call("summaries.targets", json!({"collectionKey":"COLL1234","includeSubcollections":true})).unwrap();
    assert_eq!(collection["items"][0]["paperId"], id.as_str());
    assert_eq!(collection["scope"]["name"], "UQ");
    assert!(f.core.call("summaries.targets", json!({})).is_err());
    // Checking never asks Zotero for a write authorization.
    assert!(f.zotero.requests.lock().unwrap().iter().all(|r| !r.contains("/local/authorize")));
}

#[test]
fn a_custom_template_run_is_saved_edited_kept_across_regeneration_and_reopen() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let template = f.core.call("summaries.templates.save", json!({"template":{"name":"我的模板","mode":"single","steps":[{"title":"要点","prompt":"总结《{{title}}》（{{authors}}，{{year}}，{{journal}}，{{doi}}）。问题：{{researchQuestion}}\n摘要：{{abstract}}\n{{evidence}}"}]}})).unwrap();
    let template_id = text(&template, "id").to_string();
    let request = |extra: Value| {
        let mut args = json!({"paperId":id,"attachmentKey":A,"templateId":template_id,"researchQuestion":"校准如何验证？","route":{"kind":"agent","label":"Codex（订阅）"}});
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        f.core.call("summaries.run.start", args).unwrap()
    };
    // A plugin already summarised this paper: nothing is generated unless the user asks.
    let skipped = request(json!({}));
    assert_eq!(skipped["status"], "skipped");
    assert_eq!(skipped["reason"], "existing-summary");

    let started = request(json!({"regenerate":true}));
    let next = &started["next"];
    let prompt = text(next, "prompt");
    for expected in ["《Probabilistic failure prediction》", "Ada Li", "2026", "Aerospace Science and Technology", "10.5555/synthetic-strength-2026", "校准如何验证？", "We calibrate a heteroscedastic model.", "E1 · Methods", "全文（MinerU 解析）", "original.pdf", "不得捏造", "自然、连贯", "简体中文"] {
        assert!(prompt.contains(expected), "missing {expected} in {prompt}");
    }
    assert!(!prompt.contains("{{"));
    // The passages travel as structured evidence of this attachment, not inside the prompt.
    assert!(!prompt.contains("ORIGINAL aerodynamic"));
    assert_eq!(next["purpose"], "AI 总结 · 我的模板");
    let context = &next["context"];
    let items = context["items"].as_array().unwrap();
    assert!(!items.is_empty() && items.iter().all(|i| i["attachmentKey"] == A && text(i, "quote").contains("ORIGINAL") && !text(i, "quote").contains("TRANSLATED") && i["level"] == "fulltext-mineru"));
    // Parser pages were never checked against this PDF: no page is offered as a link target.
    assert!(items.iter().all(|i| i["pageLinkable"] == false && i["page"].is_null()));
    assert_eq!(context["sources"][0]["attachmentKey"], A);
    assert_eq!(context["sources"][0]["level"], "fulltext-mineru");
    assert_eq!(started["run"]["steps"][0]["status"], "running");
    assert!(started["run"].get("evidence").is_none());

    let recorded = f.core.call("summaries.run.record", json!({"runId":next["runId"],"stepId":next["stepId"],"outcome":done("〔原文〕采用异方差校准（E1）。\n\n〔未找到〕所给证据中未找到数据集名称。")})).unwrap();
    assert!(recorded["next"].is_null());
    assert_eq!(recorded["run"]["status"], "done");
    let first = recorded["summary"].clone();
    let first_id = text(&first, "id").to_string();
    assert_eq!(first["version"], 1);
    assert_eq!(first["status"], "complete");
    assert_eq!(first["sourceLevel"], "fulltext-mineru");
    assert_eq!(first["attachmentKey"], A);
    assert_eq!(first["source"]["attachmentKey"], A);
    assert_eq!(first["source"]["attachmentFilename"], "original.pdf");
    assert_eq!(first["source"]["truncated"], false);
    assert_eq!(first["templateName"], "我的模板");
    assert_eq!(first["templateVersion"], 1);
    assert_eq!(first["model"], "fake-model-1");
    assert_eq!(first["route"], "agent");
    assert_eq!(first["routeLabel"], "Codex（订阅）");
    assert_eq!(first["coverage"]["sectionsIncluded"], 1);
    assert_eq!(first["coverage"]["sections"][0]["heading"], "Methods");
    assert_eq!(first["edited"], false);
    assert_eq!(first["latest"], true);
    assert!(first["notices"].as_array().unwrap().is_empty());
    assert_eq!(first["paper"]["title"], "Probabilistic failure prediction");
    // A step that is done cannot be recorded again, and a finished run takes no more results.
    assert!(f.core.call("summaries.run.record", json!({"runId":next["runId"],"stepId":next["stepId"],"outcome":done("overwrite")})).is_err());
    assert!(f.core.call("summaries.run.retry", json!({"runId":next["runId"]})).unwrap_err().contains("新版本"));

    // The detail page reads the same result.
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let shown = &detail["summaries"][0];
    for field in ["id", "paperId", "attachmentKey", "version", "status", "createdAt", "updatedAt", "templateId", "templateName", "templateVersion", "model", "route", "sourceLevel", "coverage", "edited", "noteId", "markdown", "preview"] {
        assert!(shown.get(field).is_some(), "paper.detail.summaries[] lost {field}");
    }
    assert_eq!(shown["id"], first_id.as_str());
    assert!(text(shown, "markdown").starts_with("〔原文〕"));
    let document = f.core.call("summaries.get", json!({"id":first_id})).unwrap();
    let markdown = text(&document, "document");
    for expected in ["# 我的模板：Probabilistic failure prediction", "AI 生成内容 · 全文（MinerU 解析）", "original.pdf（ATTACHA1）", "纳入 1/1 个正文片段", "模型：fake-model-1（Codex（订阅））", "模板：我的模板 v1", "人工修改：否", "〔原文〕采用异方差校准（E1）。"] {
        assert!(markdown.contains(expected), "missing {expected} in {markdown}");
    }

    // A human edit keeps the generated text beside it.
    let edited = f.core.call("summaries.update", json!({"id":first_id,"content":"人工改写：校准用异方差模型。","expectedUpdatedAt":first["updatedAt"]})).unwrap();
    assert_eq!(edited["edited"], true);
    assert_eq!(edited["content"], "人工改写：校准用异方差模型。");
    assert!(text(&edited, "generatedContent").starts_with("〔原文〕"));
    assert!(f.core.call("summaries.update", json!({"id":first_id,"content":"stale","expectedUpdatedAt":first["updatedAt"]})).unwrap_err().contains("重新加载"));
    assert!(f.core.call("summaries.update", json!({"id":first_id,"content":"  "})).is_err());

    // Generating again is refused by default, and with the user's request it adds a version.
    let again = request(json!({}));
    assert_eq!(again["reason"], "existing-summary");
    assert!(text(&again, "message").contains("已人工修改"), "{again}");
    let second = drive(&f.core, &request(json!({"regenerate":true})), |_| done("第二次生成的内容。"))["summary"].clone();
    assert_eq!(second["version"], 2);
    assert_ne!(second["id"], first["id"]);
    let listed = f.core.call("summaries.list", json!({"paperId":id})).unwrap();
    let versions = listed["items"].as_array().unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0]["version"], 2);
    assert_eq!(versions[0]["latest"], true);
    assert_eq!(versions[1]["id"], first_id.as_str());
    assert_eq!(versions[1]["latest"], false);
    assert_eq!(versions[1]["content"], "人工改写：校准用异方差模型。", "the edited version is not overwritten by a regeneration");
    assert_eq!(versions[1]["edited"], true);
    assert!(listed["runs"].as_array().unwrap().is_empty());
    assert_eq!(listed["pluginNotes"][0]["key"], "NOTEBBB1");
    assert!(text(&listed["pluginNotes"][0], "markdown").contains("| RMSE | 0.12 |"));
    // Another template has its own version numbers.
    let other = drive(&f.core, &f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":A,"templateId":"builtin-critique","regenerate":true})).unwrap(), |_| done("优缺点。"))["summary"].clone();
    assert_eq!(other["version"], 1);
    assert_eq!(other["templateName"], "优缺点和局限性分析");

    // Saved as a workbench note linked to the paper; a note changed by hand is never overwritten.
    let saved = f.core.call("summaries.note.save", json!({"id":first_id})).unwrap();
    assert_eq!(saved["status"], "created");
    let note_id = text(&saved, "noteId").to_string();
    let notes = f.core.call("notes.list", json!({"paperId":id})).unwrap();
    let note = notes["items"].as_array().unwrap().iter().find(|n| n["id"] == note_id.as_str()).unwrap().clone();
    assert!(text(&note, "title").starts_with("AI 总结 · 我的模板 · "));
    assert!(text(&note, "content").contains("人工改写：校准用异方差模型。") && text(&note, "content").contains("已人工修改"));
    assert_eq!(f.core.call("summaries.note.save", json!({"id":first_id})).unwrap()["status"], "unchanged");
    f.core.call("summaries.update", json!({"id":first_id,"content":"人工改写第二稿。"})).unwrap();
    assert_eq!(f.core.call("summaries.note.save", json!({"id":first_id})).unwrap()["status"], "updated", "our own unmodified copy is refreshed");
    f.core.call("notes.save", json!({"id":note_id,"paperId":id,"title":note["title"],"content":"我在笔记里手写的内容"})).unwrap();
    let conflict = f.core.call("summaries.note.save", json!({"id":first_id})).unwrap();
    assert_eq!(conflict["status"], "conflict");
    let untouched = f.core.call("notes.list", json!({"paperId":id})).unwrap();
    assert_eq!(untouched["items"].as_array().unwrap().iter().find(|n| n["id"] == note_id.as_str()).unwrap()["content"], "我在笔记里手写的内容");
    let fresh = f.core.call("summaries.note.save", json!({"id":first_id,"mode":"new"})).unwrap();
    assert_eq!(fresh["status"], "created");
    assert_ne!(fresh["noteId"], note_id.as_str());
    assert_eq!(fresh["summary"]["previousNoteIds"], json!([note_id]));
    // Appending to, or only linking, a note the user already has.
    let mine = f.core.call("notes.save", json!({"paperId":id,"title":"读书笔记","content":"我的想法"})).unwrap();
    let mine_id = text(&mine["note"], "id").to_string();
    let second_id = text(&second, "id").to_string();
    assert_eq!(f.core.call("summaries.note.save", json!({"id":second_id,"mode":"link","noteId":mine_id})).unwrap()["status"], "linked");
    let after_link = f.core.call("notes.list", json!({"paperId":id})).unwrap();
    assert_eq!(after_link["items"].as_array().unwrap().iter().find(|n| n["id"] == mine_id.as_str()).unwrap()["content"], "我的想法");
    assert_eq!(f.core.call("summaries.note.save", json!({"id":second_id,"mode":"append","noteId":mine_id})).unwrap()["status"], "appended");
    let appended = f.core.call("notes.list", json!({"paperId":id})).unwrap();
    let combined = text(appended["items"].as_array().unwrap().iter().find(|n| n["id"] == mine_id.as_str()).unwrap(), "content").to_string();
    assert!(combined.starts_with("我的想法\n\n---\n\n# 我的模板") && combined.contains("第二次生成的内容。"));
    assert!(f.core.call("summaries.note.save", json!({"id":second_id,"mode":"link","noteId":"note-missing"})).is_err());

    // Export, then reopen the workspace: versions, the edit and the notes are still there.
    let summary_output = f.temp.path().join("custom-summary-exports");
    fs::create_dir(&summary_output).unwrap();
    f.core.call("directories.outputs.set", json!({"kind":"summaries","path":summary_output})).unwrap();
    let exported = f.core.call("summaries.export", json!({"id":first_id,"save":true})).unwrap();
    assert_eq!(std::path::Path::new(text(&exported, "path")).parent().unwrap(), summary_output);
    assert!(fs::read_to_string(text(&exported, "path")).unwrap().contains("人工改写第二稿。"));
    assert!(text(&exported, "filename").ends_with("-v1.md"));
    let Fixture { temp, core, zotero: _zotero, .. } = f;
    drop(core);
    let reopened = Core::open(temp.path().join("workspace")).unwrap();
    let kept = reopened.call("summaries.list", json!({"paperId":id})).unwrap();
    assert_eq!(kept["items"].as_array().unwrap().len(), 3);
    let kept_first = reopened.call("summaries.get", json!({"id":first_id})).unwrap();
    assert_eq!(kept_first["content"], "人工改写第二稿。");
    assert_eq!(kept_first["edited"], true);
    assert_eq!(kept_first["noteId"], fresh["noteId"]);
    assert!(temp.path().join("workspace/vault/notes").join(format!("{}.md", text(&fresh, "noteId"))).is_file());
    assert_eq!(reopened.call("summaries.list", json!({})).unwrap()["items"].as_array().unwrap().len(), 3);
    // Returning to the generated text clears the edited state; deletion needs confirmation.
    let restored = reopened.call("summaries.update", json!({"id":first_id,"restoreGenerated":true})).unwrap();
    assert_eq!(restored["edited"], false);
    assert!(text(&restored, "content").starts_with("〔原文〕"));
    assert!(reopened.call("summaries.delete", json!({"id":first_id})).is_err());
    assert_eq!(reopened.call("summaries.delete", json!({"id":first_id,"confirmed":true})).unwrap()["noteKept"], fresh["noteId"]);
    assert!(reopened.call("summaries.get", json!({"id":first_id})).is_err());
}

#[test]
fn staged_runs_keep_every_step_and_retry_only_what_failed() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    sectioned(&f);
    // Keep the user's four-stage template as an override. The new default plans its
    // reading from actual source headings, while custom step identities stay stable.
    let mut four_stage = f.core.call("summaries.templates.get", json!({"id":"builtin-detailed"})).unwrap();
    four_stage["steps"][0]["prompt"] = json!(format!("{}\n保留我的四阶段安排。",text(&four_stage["steps"][0],"prompt")));
    f.core.call("summaries.templates.save",json!({"template":four_stage})).unwrap();
    let start = |template: &str| f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":A,"templateId":template,"regenerate":true})).unwrap();
    let record = |request: &Value, outcome: Value| f.core.call("summaries.run.record", json!({"runId":request["runId"],"stepId":request["stepId"],"outcome":outcome})).unwrap();
    let references = |request: &Value| request["context"]["items"].as_array().unwrap().iter().map(|i| text(i, "reference").to_string()).collect::<Vec<_>>();

    // ---- four stages, each reading only the sections it is about
    let started = start("builtin-detailed");
    assert_eq!(started["run"]["stepsTotal"], 4);
    let background = started["next"].clone();
    assert_eq!(background["purpose"], "AI 总结 · 详细论文分析 · 研究背景与问题");
    assert_eq!(references(&background), ["E1", "E2"]);
    assert!(text(&background, "prompt").contains("E2 · 1. Introduction") && !text(&background, "prompt").contains("E3 ·"));
    assert!(text(&background, "prompt").contains("正文不要以标题开头"));
    assert_eq!(background["context"]["omitted"].as_array().unwrap().iter().filter(|o| o["reason"] == "not-in-step-focus").count(), 4);
    let method = record(&background, done("背景：〔原文〕研究空白（E2）。"))["next"].clone();
    assert_eq!(method["stepId"], "method");
    assert_eq!(references(&method), ["E3"]);
    assert!(text(&method["context"]["items"][0], "quote").starts_with("METHOD sentence 0"));
    // The method stage fails; the remaining stages still run.
    let failed = record(&method, json!({"status":"failed","category":"service","message":"模型服务端出错（HTTP 502），请稍后重试。","retryable":true}));
    assert_eq!(failed["run"]["status"], "running");
    let results = failed["next"].clone();
    assert_eq!(results["stepId"], "results");
    assert_eq!(references(&results), ["E4", "E6"], "figure captions accompany the results");
    assert!(text(&results["context"]["items"][1], "quote").contains("Fig. 1. Framework overview."));
    let conclusion = record(&results, done("结果：〔原文〕RMSE 下降（E4）。"))["next"].clone();
    let ended = record(&conclusion, done("结论：〔综合〕方法有效（E4、E5）。"));
    assert!(ended["next"].is_null() && ended["summary"].is_null());
    assert_eq!(ended["run"]["status"], "failed");
    assert_eq!(ended["run"]["stepsDone"], 3);
    assert_eq!(ended["run"]["stepsFailed"], 1);
    let listed = f.core.call("summaries.list", json!({"paperId":id})).unwrap();
    assert!(listed["items"].as_array().unwrap().is_empty(), "a run with a failed step is not a result");
    let kept = &listed["runs"][0];
    assert_eq!(kept["steps"][1]["status"], "failed");
    assert_eq!(kept["steps"][1]["error"]["category"], "service");
    assert!(text(&kept["steps"][1]["error"], "message").contains("HTTP 502"));
    assert_eq!(kept["steps"][0]["model"], "fake-model-1");
    assert_eq!(kept["steps"][0]["references"], json!(["E1", "E2"]));
    assert_eq!(f.core.call("summaries.prepare", json!({"papers":[{"paperId":id,"attachmentKey":A}],"templateId":"builtin-detailed","regenerate":true})).unwrap()["items"][0]["pendingRun"]["runId"], kept["id"]);
    // It was reading attachment A: for the translation there is nothing to continue.
    assert!(f.core.call("summaries.prepare", json!({"papers":[{"paperId":id,"attachmentKey":B}],"templateId":"builtin-detailed","regenerate":true})).unwrap()["items"][0]["pendingRun"].is_null());
    let translation = f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":B,"templateId":"builtin-detailed","regenerate":true})).unwrap();
    assert!(f.core.call("summaries.run.record", json!({"runId":kept["id"],"stepId":"method","outcome":done("late")})).unwrap_err().contains("不在进行中"));

    // ---- retry: only the failed stage is asked again
    let retried = f.core.call("summaries.run.retry", json!({"runId":kept["id"]})).unwrap();
    assert_eq!(retried["retriedSteps"], 1);
    assert_eq!(retried["next"]["stepId"], "method");
    assert_eq!(retried["next"]["attempt"], 2);
    assert_eq!(retried["run"]["steps"][0]["status"], "done");
    let finished = record(&retried["next"], done("方法：〔原文〕$y = f(x)$（E3）。"));
    let summary = finished["summary"].clone();
    assert_eq!(summary["status"], "complete");
    let content = text(&summary, "content");
    let order: Vec<usize> = ["## 研究背景与问题", "背景：", "## 方法与模型", "方法：", "## 实验与结果", "结果：", "## 结论、贡献与局限", "结论："].iter().map(|part| content.find(part).unwrap_or_else(|| panic!("{part} missing in {content}"))).collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(summary["steps"].as_array().unwrap().len(), 4);
    assert_eq!(summary["steps"][1]["attempts"], 2);
    assert_eq!(summary["steps"][1]["references"], json!(["E3"]));
    assert_eq!(summary["coverage"]["sectionsTotal"], 7);
    assert_eq!(summary["coverage"]["sectionsIncluded"], 6);
    assert_eq!(summary["coverage"]["sections"][5]["reason"], "back-matter");
    assert!(text(&summary, "coverageText").contains("未纳入后置部分 1 个（Declaration of competing interest）"));
    assert!(!summary.to_string().contains("DECLARATION sentence"));
    // The finished result replaces the unfinished attempts for the same attachment only.
    let left = f.core.call("summaries.list", json!({"paperId":id})).unwrap()["runs"].clone();
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["id"], translation["run"]["id"]);
    assert_eq!(left[0]["source"]["consideredAttachmentKey"], B);
    assert_eq!(f.core.call("summaries.run.discard", json!({"runId":left[0]["id"]})).unwrap()["discarded"], true);
    assert!(f.core.call("summaries.list", json!({"paperId":id})).unwrap()["runs"].as_array().unwrap().is_empty());

    // ---- cancellation keeps what is done and resumes from the cancelled step
    let started = start("builtin-detailed");
    let second = record(&started["next"], done("背景二。"))["next"].clone();
    let cancelled = record(&second, json!({"status":"cancelled"}));
    assert_eq!(cancelled["run"]["status"], "cancelled");
    assert!(cancelled["next"].is_null());
    assert_eq!(cancelled["run"]["steps"][1]["status"], "cancelled");
    assert_eq!(cancelled["run"]["steps"][2]["status"], "pending");
    let resumed = f.core.call("summaries.run.retry", json!({"runId":cancelled["run"]["id"]})).unwrap();
    assert_eq!(resumed["next"]["stepId"], "method");
    // An answer cut off at the output limit makes the result incomplete, and says where.
    let cut = drive(&f.core, &resumed, |request| if request["stepId"] == "results" { json!({"status":"done","text":"结果写到一半","model":"fake-model-1","route":"provider","providerId":"my-api","truncated":true}) } else { done("完整的一段。") });
    let incomplete = &cut["summary"];
    assert_eq!(incomplete["version"], 2);
    assert_eq!(incomplete["status"], "incomplete");
    assert_eq!(incomplete["truncatedOutput"], true);
    assert_eq!(incomplete["route"], "agent+provider");
    assert!(text(incomplete, "content").contains("结果写到一半\n\n> 这个阶段的模型输出在长度上限处被截断"));
    assert!(incomplete["notices"][0].as_str().unwrap().starts_with("不完整"));
    let overview = f.core.call("paper.detail", json!({"paperId":id})).unwrap()["summaries"][0].clone();
    assert!(text(&overview, "markdown").starts_with("> **不完整：") && text(&overview, "preview").starts_with("> **不完整："));
    // Stopping between steps, and an empty answer.
    let started = start("builtin-detailed");
    let stopped = f.core.call("summaries.run.cancel", json!({"runId":started["run"]["id"]})).unwrap();
    assert_eq!(stopped["run"]["status"], "cancelled");
    assert_eq!(f.core.call("summaries.run.discard", json!({"runId":started["run"]["id"]})).unwrap()["discarded"], true);
    let started = start("builtin-quick");
    let empty = record(&started["next"], json!({"status":"done","text":"   ","model":"fake-model-1"}));
    assert_eq!(empty["run"]["status"], "failed");
    assert_eq!(empty["run"]["steps"][0]["error"]["category"], "empty");
    assert!(f.core.call("summaries.run.record", json!({"runId":started["next"]["runId"],"stepId":started["next"]["stepId"],"outcome":done("x")})).is_err());

    // ---- staged with a merge: the merge reads the stage results, not the paper
    let started = start("builtin-journal-club");
    let mut seen = Vec::new();
    let mut next = started["next"].clone();
    let mut last = Value::Null;
    while !next.is_null() {
        seen.push(next.clone());
        let answer = if next["kind"] == "merge" { "# 汇报提纲\n\n1. 开场（E1）".to_string() } else { format!("{}的要点（E3）。", text(&next, "title")) };
        last = record(&next, done(&answer));
        next = last["next"].clone();
    }
    assert_eq!(seen.len(), 4);
    let merge = &seen[3];
    assert_eq!(merge["kind"], "merge");
    assert!(merge["context"].is_null());
    for expected in ["### 阶段 1：背景与动机", "背景与动机的要点（E3）。", "### 阶段 3：关键结果与讨论", "【整合规则】", "不新增其中没有的事实"] {
        assert!(text(merge, "prompt").contains(expected), "missing {expected}");
    }
    assert!(!text(merge, "prompt").contains("{{"));
    let merged = &last["summary"];
    assert_eq!(merged["content"], "# 汇报提纲\n\n1. 开场（E1）");
    assert_eq!(merged["steps"].as_array().unwrap().len(), 4);
    assert_eq!(merged["steps"][0]["text"], "背景与动机的要点（E3）。");
    assert_eq!(merged["template"]["mode"], "staged-merge");
}

#[test]
fn every_result_records_the_attachment_and_level_that_were_actually_read() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let mut results = Vec::new();
    for (key, marker) in [(A, "ORIGINAL"), (B, "TRANSLATED"), (C, "We calibrate")] {
        // Without permission an abstract is not summarised at all.
        if key == C {
            let refused = f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":key,"regenerate":true})).unwrap();
            assert_eq!(refused["reason"], "abstract-only");
        }
        let started = f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":key,"regenerate":true,"allowAbstractOnly":true})).unwrap();
        let context = started["next"]["context"].clone();
        assert!(context["items"].as_array().unwrap().iter().all(|i| text(i, "quote").contains(marker)), "{key}: {context}");
        let summary = drive(&f.core, &started, |_| done(&format!("依据 {marker} 的总结。")))["summary"].clone();
        // What the model was given and what the result says it was written from agree.
        assert_eq!(summary["sourceLevel"], context["sources"][0]["level"]);
        assert_eq!(json!(text(&summary["source"], "attachmentKey")), if context["sources"][0]["attachmentKey"].is_null() { json!("") } else { context["sources"][0]["attachmentKey"].clone() });
        assert_eq!(summary["attachmentKey"], summary["source"]["attachmentKey"]);
        results.push((summary, started["next"]["prompt"].clone()));
    }
    assert_eq!(results[0].0["attachmentKey"], A);
    assert_eq!(results[1].0["attachmentKey"], B);
    assert_eq!(results[1].0["source"]["attachmentFilename"], "translation.pdf");
    // The supplement has no full text: the result is an abstract-level one and says so everywhere.
    let (abstract_only, prompt) = &results[2];
    assert_eq!(abstract_only["sourceLevel"], "metadata-abstract");
    assert_eq!(abstract_only["attachmentKey"], "");
    assert_eq!(abstract_only["source"]["consideredAttachmentKey"], C);
    assert!(text(&abstract_only["source"], "reason").contains("没有可用全文"));
    assert_eq!(abstract_only["coverage"]["abstractOnly"], true);
    assert_eq!(abstract_only["sourceLabel"], "仅依据摘要（未读取全文）");
    assert!(abstract_only["notices"][0].as_str().unwrap().starts_with("仅依据摘要"));
    let prompt = prompt.as_str().unwrap();
    assert!(prompt.contains("本次只有文献库中的摘要") && prompt.contains("来源等级：仅依据摘要（未读取全文）"), "{prompt}");
    let detail = f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let shown = detail["summaries"].as_array().unwrap().iter().find(|s| s["id"] == abstract_only["id"]).unwrap();
    assert!(text(shown, "markdown").starts_with("> **仅依据摘要：") && text(shown, "preview").starts_with("> **仅依据摘要："));
    assert_eq!(shown["content"], "依据 We calibrate 的总结。");
    let document = f.core.call("summaries.get", json!({"id":abstract_only["id"]})).unwrap();
    assert!(text(&document, "document").contains("> 仅依据摘要：这份总结只读取了文献库中的摘要") && text(&document, "document").contains("附件：未读取附件"));
    let note = f.core.call("summaries.note.save", json!({"id":abstract_only["id"]})).unwrap();
    let notes = f.core.call("notes.list", json!({"paperId":id})).unwrap();
    assert!(text(notes["items"].as_array().unwrap().iter().find(|n| n["id"] == note["noteId"]).unwrap(), "content").contains("仅依据摘要"));
    // A budget smaller than the text is reported as partial coverage.
    sectioned(&f);
    let tight = drive(&f.core, &f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":A,"regenerate":true,"maxCharacters":2000})).unwrap(), |request| {
        assert!(text(request, "prompt").contains("本步骤提供部分正文") && text(request, "prompt").contains("未提供的内容不能推断"));
        done("部分覆盖的总结。")
    })["summary"]
        .clone();
    assert_eq!(tight["coverage"]["truncated"], true);
    assert!(tight["coverage"]["sectionsPartial"].as_u64().unwrap() > 0);
    assert!(tight["notices"][0].as_str().unwrap().starts_with("部分覆盖"));
    assert_eq!(tight["status"], "complete");

    // The supplement is opened in the reader, which indexes its text layer: from then on it
    // is read as full text of that attachment, page by page, and the pages are real ones.
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":C})).unwrap();
    let page = |n: usize| json!({"page":n,"text":format!("SUPPLEMENT page {n} first paragraph about specimen preparation.\n\nSUPPLEMENT page {n} second paragraph about the test rig.")});
    let indexed = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":C,"sha256":loaded["sha256"],"pageCount":3,"pages":[page(1), page(2), page(3)]})).unwrap();
    assert_eq!(indexed["status"], "indexed");
    let check = f.core.call("summaries.prepare", json!({"papers":[{"paperId":id,"attachmentKey":C}],"templateId":"builtin-method","regenerate":true})).unwrap()["items"][0].clone();
    assert_eq!(check["decision"], "ready");
    assert_eq!(check["expectedLevel"], "fulltext-pdf-text");
    assert_eq!(check["fulltext"]["textLayer"], true);
    let started = f.core.call("summaries.run.start", json!({"paperId":id,"attachmentKey":C,"templateId":"builtin-method","regenerate":true})).unwrap();
    let request = started["next"].clone();
    let items = request["context"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|i| i["attachmentKey"] == C && i["level"] == "fulltext-pdf-text" && i["pageLinkable"] == true && text(i, "quote").starts_with("SUPPLEMENT page")));
    assert_eq!(items.iter().map(|i| i["page"].as_i64().unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
    let prompt = text(&request, "prompt");
    // Pages have no section structure: the stage that asked for the method chapters reads all of them and says so.
    assert!(prompt.contains("- E2 · 第 2 页\n") && !prompt.contains("第 2 页，第 2 页"), "{prompt}");
    assert!(prompt.contains("来源等级：全文（PDF 文本层）") && prompt.contains("没有识别到，因此读取全部可用正文范围"));
    assert_eq!(started["run"]["steps"][0]["focusFallback"], true);
    let text_layer = drive(&f.core, &started, |_| done("依据文本层的总结。"))["summary"].clone();
    assert_eq!(text_layer["sourceLevel"], "fulltext-pdf-text");
    assert_eq!(text_layer["attachmentKey"], C);
    assert_eq!(text_layer["source"]["attachmentFilename"], "supplement.pdf");
    assert_eq!(text_layer["source"]["attachmentSha256"], loaded["sha256"]);
    assert_eq!(text_layer["sourceLabel"], "全文（PDF 文本层）");
    assert_eq!(text_layer["coverage"]["sectionsIncluded"], 3);
    assert!(text_layer["notices"].as_array().unwrap().is_empty());
    assert_eq!(text_layer["steps"][0]["focusFallback"], true);
}

#[test]
fn sections_are_placed_by_the_outline_of_the_whole_document() {
    let list = |headings: &[&str]| headings.iter().map(|h| h.to_string()).collect::<Vec<String>>();
    // A numbered paper whose parent headings ("1. Introduction" ...) have no text of their own.
    let outline = list(&[
        "A study of calibrated surrogates", "a b s t r a c t", "1. Introduction", "1.1. Motivation", "1.2. Limitations of current models", "2. Methodology", "2.1. Classical procedure and its limitations",
        "3. Variational last layers", "3.1. Existing methods", "3.2. Derivation", "3.3. Verification on synthetic data", "4. Wing elements", "4.1. Parameters", "Table 3", "4.2. Limitations and future work",
        "5. Conclusion", "CRediT authorship contribution statement", "Appendix A. Extra verification", "A.1. Image regression", "Table A.5", "References",
    ]);
    let with_text: Vec<String> = outline.iter().filter(|h| !["1. Introduction", "2. Methodology", "3. Variational last layers", "References"].contains(&h.as_str())).cloned().collect();
    let placed: Vec<(&str, &str)> = with_text.iter().map(String::as_str).zip(runs::section_roles(&with_text, &outline)).collect();
    assert_eq!(placed, [
        ("A study of calibrated surrogates", "abstract"),
        ("a b s t r a c t", "abstract"),
        ("1.1. Motivation", "introduction"),
        // The section it belongs to decides, not a word in its own heading.
        ("1.2. Limitations of current models", "introduction"),
        ("2.1. Classical procedure and its limitations", "method"),
        ("3.1. Existing methods", "method"),
        // Named after the technique: body text that both the method and the results stage read.
        ("3.2. Derivation", "other"),
        ("3.3. Verification on synthetic data", "results"),
        ("4. Wing elements", "other"),
        ("4.1. Parameters", "other"),
        ("Table 3", "other"),
        ("4.2. Limitations and future work", "conclusion"),
        ("5. Conclusion", "conclusion"),
        ("CRediT authorship contribution statement", "back-matter"),
        ("Appendix A. Extra verification", "appendix"),
        ("A.1. Image regression", "appendix"),
        ("Table A.5", "appendix"),
    ]);
    // Without numbers a section stays with the last heading that says what it is.
    let plain = list(&["Calibrated surrogates", "Abstract", "Introduction", "Results", "Calibration improves accuracy", "Discussion", "Methods", "Data collection"]);
    assert_eq!(runs::section_roles(&plain, &[]), ["abstract", "abstract", "introduction", "results", "results", "results", "method", "method"]);
    // When no heading says so, the first numbered section introduces and the last concludes.
    let bare = list(&["1. Overview", "2. Setup", "3. Findings", "4. Closing remarks"]);
    assert_eq!(runs::section_roles(&bare, &[]), ["introduction", "other", "other", "conclusion"]);
    let years = list(&["2027 outlook for composites", "1 引言", "2 方法"]);
    assert_eq!(runs::section_roles(&years, &[]), ["conclusion", "introduction", "method"]);
    // The budget goes to the main text first; short sections stay whole, the longest are shortened alike.
    assert_eq!(runs::fit(&[300, 310, 580, 590, 590], &[false; 5], 2000), [300, 310, 463, 463, 463]);
    assert_eq!(runs::fit(&[1000, 2000, 5000], &[false, false, true], 4000), [1000, 2000, 1000]);
    assert_eq!(runs::fit(&[1000, 2000, 5000], &[false, false, true], 2000), [1000, 1000, 0]);
    assert_eq!(runs::fit(&[1000, 2000, 5000], &[false, false, true], 9000), [1000, 2000, 5000]);
}

#[test]
fn summary_markdown_becomes_escaped_note_html() {
    let html = zotero_write::markdown_to_html("# 标题 <script>alert(1)</script>\n\n> **仅依据摘要**\n> - 文献：A & B\n\n正文 **粗体** *斜体* `x<y` 与 $a_i < b$。\n第二行 [官网](https://example.org/a?b=1&c=2) [页码](rwb://paper/x/page/3) [坏](javascript:alert)\n\n- 一\n  - 一之一\n- 二\n\n1. 甲\n2. 乙\n\n| 指标 | 数值 |\n|---|---|\n| RMSE | 0.12 |\n\n$$\ny = f(x)\n$$\n\n```\n<b>code</b>\n```\n\n---\n", 0);
    for expected in [
        "<h1>标题 &lt;script&gt;alert(1)&lt;/script&gt;</h1>",
        "<blockquote><p><strong>仅依据摘要</strong></p>\n<ul><li>文献：A &amp; B</li></ul></blockquote>",
        "<strong>粗体</strong> <em>斜体</em> <code>x&lt;y</code> 与 <span class=\"math\">$a_i &lt; b$</span>。<br>",
        "<a href=\"https://example.org/a?b=1&amp;c=2\">官网</a> 页码 坏</p>",
        "<ul><li>一<ul><li>一之一</li></ul>\n</li><li>二</li></ul>",
        "<ol><li>甲</li><li>乙</li></ol>",
        "<table><thead><tr><th>指标</th><th>数值</th></tr></thead><tbody><tr><td>RMSE</td><td>0.12</td></tr></tbody></table>",
        "<pre class=\"math\">$$\ny = f(x)\n$$</pre>",
        "<pre>&lt;b&gt;code&lt;/b&gt;</pre>",
        "<hr>",
    ] {
        assert!(html.contains(expected), "missing {expected} in {html}");
    }
    assert!(!html.contains("<script") && !html.contains("javascript:") && !html.contains("rwb://"));
}

// ------------------------------------------------------------------ simulated Zotero 10

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}
impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
}
struct SimState {
    version: String,
    server_id: String,
    items: Vec<Value>,
    requests: Vec<Request>,
    /// How the user answers the authorization dialog, in order: "deny", "once", "always"
    /// or "throttle". With nothing queued the user allows once.
    dialog: VecDeque<&'static str>,
    /// (key, single use)
    keys: Vec<(String, bool)>,
    /// When set, the write is answered with this entry under `failed`.
    reject: Option<Value>,
    issued: usize,
    created: usize,
}
/// A stand-in for the Local API of Zotero 10: reads, the authorization dialog and item creation.
struct ZoteroSim {
    url: String,
    state: Arc<Mutex<SimState>>,
}
impl ZoteroSim {
    fn start(items: Vec<Value>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(SimState { version: "10.0.8".into(), server_id: "SIMSERVER01".into(), items, requests: Vec::new(), dialog: VecDeque::new(), keys: Vec::new(), reject: None, issued: 0, created: 0 }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                    let raw = String::from_utf8_lossy(&buffer);
                    if let Some(end) = raw.find("\r\n\r\n") {
                        let length = raw.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if buffer.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let raw = String::from_utf8_lossy(&buffer).to_string();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or("").split_whitespace();
                let method = first.next().unwrap_or("").to_string();
                let target = first.next().unwrap_or("/").to_string();
                let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
                let request = Request { method: method.clone(), path: target.clone(), headers, body: body.to_string() };
                let mut state = shared.lock().unwrap();
                let (status, answer, extra) = respond(&mut state, &request);
                let mut response = format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nX-Zotero-Version: {}\r\n", answer.len(), state.version);
                if target.starts_with("/api/") {
                    response.push_str("Zotero-API-Version: 3\r\n");
                    if !state.server_id.is_empty() {
                        response.push_str(&format!("Zotero-Server-ID: {}\r\n", state.server_id));
                    }
                }
                response.push_str(&extra);
                response.push_str("\r\n");
                state.requests.push(request);
                drop(state);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Self { url, state }
    }
    fn count(&self, method: &str, path: &str) -> usize {
        self.state.lock().unwrap().requests.iter().filter(|r| r.method == method && r.path.split('?').next() == Some(path)).count()
    }
    /// Requests other than reads, as "METHOD path".
    fn changes(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.iter().filter(|r| r.method != "GET").map(|r| format!("{} {}", r.method, r.path)).collect()
    }
    fn answer(&self, how: &'static str) {
        self.state.lock().unwrap().dialog.push_back(how);
    }
    fn notes(&self) -> Vec<Value> {
        self.state.lock().unwrap().items.iter().filter(|i| i["data"]["itemType"] == "note").cloned().collect()
    }
}
fn respond(state: &mut SimState, request: &Request) -> (u16, String, String) {
    let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    let param = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(&format!("{name}="))).and_then(|v| v.parse::<usize>().ok());
    let named = request.header("zotero-server-id");
    if path.starts_with("/api/") && named.is_some_and(|id| id != state.server_id) {
        return (412, "Zotero-Server-ID does not match this server".into(), String::new());
    }
    match (request.method.as_str(), path) {
        ("GET", "/connector/ping") => (200, "<html>ok</html>".into(), String::new()),
        ("GET", "/api/") => (200, "Nothing to see here.".into(), String::new()),
        ("GET", "/api/users/0/collections") => (200, "[]".into(), "Total-Results: 0\r\n".into()),
        ("GET", "/api/users/0/items/top") => {
            let top: Vec<Value> = state.items.iter().filter(|i| i["data"]["parentItem"].is_null()).cloned().collect();
            (200, json!(top).to_string(), format!("Total-Results: {}\r\n", top.len()))
        }
        ("GET", _) if path.starts_with("/api/users/0/items/") => {
            let rest = &path["/api/users/0/items/".len()..];
            if let Some(parent) = rest.strip_suffix("/children") {
                let children: Vec<Value> = state.items.iter().filter(|i| i["data"]["parentItem"] == parent).cloned().collect();
                let page: Vec<Value> = children.iter().skip(param("start").unwrap_or(0)).take(param("limit").unwrap_or(25)).cloned().collect();
                (200, json!(page).to_string(), format!("Total-Results: {}\r\n", children.len()))
            } else {
                match state.items.iter().find(|i| i["key"] == rest) {
                    Some(item) => (200, item.to_string(), String::new()),
                    None => (404, "Not found".into(), String::new()),
                }
            }
        }
        ("POST", "/api/local/authorize") => {
            if named.is_none() {
                return (428, "Zotero-Server-ID required".into(), String::new());
            }
            if serde_json::from_str::<Value>(&request.body).ok().and_then(|b| b["appName"].as_str().map(str::to_string)).is_none() {
                return (400, "appName required".into(), String::new());
            }
            match state.dialog.pop_front().unwrap_or("once") {
                "deny" => (403, "{}".into(), String::new()),
                "throttle" => (429, "{}".into(), "Retry-After: 30\r\n".into()),
                how => {
                    state.issued += 1;
                    let key = format!("sim-local-key-{}-{how}", state.issued);
                    state.keys.push((key.clone(), how == "once"));
                    (200, json!({"key":key,"remember":how == "always"}).to_string(), String::new())
                }
            }
        }
        ("POST", "/api/users/0/items") => {
            if named.is_none() {
                return (428, "Zotero-Server-ID required".into(), String::new());
            }
            let Some(position) = request.header("zotero-api-key").and_then(|key| state.keys.iter().position(|(known, _)| known == key)) else {
                return (401, "Invalid or missing API key".into(), String::new());
            };
            if state.keys[position].1 {
                state.keys.remove(position);
            }
            let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
            let Some(wanted) = body.as_array().and_then(|list| list.first()).cloned() else {
                return (400, "Expected an array of items".into(), String::new());
            };
            if let Some(reason) = &state.reject {
                return (200, json!({"successful":{},"success":{},"unchanged":{},"failed":{"0":reason}}).to_string(), String::new());
            }
            state.created += 1;
            let key = format!("NEWNOTE{}", state.created);
            let item = json!({"key":key,"version":1,"data":{"itemType":"note","parentItem":wanted["parentItem"],"note":wanted["note"],"tags":wanted["tags"],"dateAdded":"2026-11-23T00:00:00Z","dateModified":"2026-11-23T00:00:00Z"}});
            state.items.push(item.clone());
            (200, json!({"successful":{"0":item},"success":{"0":key},"unchanged":{},"failed":{}}).to_string(), String::new())
        }
        ("GET", _) => (404, "Not found".into(), String::new()),
        _ => (405, "Method not allowed".into(), String::new()),
    }
}

const USER_NOTE: &str = "<div data-schema-version=\"9\"><h1>我的手写笔记</h1><p>这段是我自己在 Zotero 里写的。</p></div>";

struct Writer {
    temp: tempfile::TempDir,
    core: Core,
    sim: ZoteroSim,
    paper_id: String,
    summary_id: String,
}
fn summarise(core: &Core, paper_id: &str, answer: &str) -> String {
    let started = core.call("summaries.run.start", json!({"paperId":paper_id,"allowAbstractOnly":true,"regenerate":true})).unwrap();
    text(&drive(core, &started, |_| done(answer))["summary"], "id").to_string()
}
/// A workspace bound to the simulated Zotero, with one paper and one summary of it.
fn writer() -> Writer {
    let sim = ZoteroSim::start(vec![
        json!({"key":"PAPER001","version":11,"data":{"itemType":"journalArticle","title":"Probabilistic failure prediction","creators":[{"firstName":"Ada","lastName":"Li"}],"date":"2026-03-01","abstractNote":"We calibrate a heteroscedastic model."}}),
        json!({"key":"NOTEUSER","version":4,"data":{"itemType":"note","parentItem":"PAPER001","note":USER_NOTE,"tags":[],"dateModified":"2026-02-03T00:00:00Z"}}),
    ]);
    let (temp, core) = empty_core();
    core.put_setting("zoteroUrl", &json!(sim.url)).unwrap();
    let paper = core.save_paper(json!({"key":"PAPER001","title":"Probabilistic failure prediction","abstract":"We calibrate a heteroscedastic model.","authors":["Ada Li"],"year":2026,"venue":"Aerospace Science and Technology","doi":"10.5555/synthetic-strength-2026","source":"zotero-local-api"})).unwrap();
    let paper_id = text(&paper, "id").to_string();
    // The first read binds the workspace to this Zotero instance.
    core.call("library.attachments", json!({"paperId":paper_id})).unwrap();
    assert_eq!(core.bound_server_id().as_deref(), Some("SIMSERVER01"));
    let summary_id = summarise(&core, &paper_id, "〔原文〕模型做了异方差校准（E1）。\n\n- 要点一\n- 要点二");
    Writer { temp, core, sim, paper_id, summary_id }
}
impl Writer {
    fn enable(&self) {
        self.core.call("settings.set", json!({"key":"summaryZoteroWriteEnabled","value":true})).unwrap();
    }
    fn preview(&self, summary_id: &str) -> Value {
        self.core.call("summaries.zotero.preview", json!({"id":summary_id})).unwrap()
    }
    fn write(&self, summary_id: &str) -> Value {
        let fingerprint = self.preview(summary_id)["fingerprint"].clone();
        self.core.call("summaries.zotero.write", json!({"id":summary_id,"confirmed":true,"fingerprint":fingerprint})).unwrap()
    }
}

#[test]
fn saving_to_zotero_is_off_by_default_and_needs_a_confirmed_preview() {
    let w = writer();
    let status = w.core.call("summaries.zotero.status", json!({})).unwrap();
    assert_eq!(status["enabled"], false);
    assert_eq!(status["supported"], true);
    assert_eq!(status["version"], "10.0.8");
    assert_eq!(status["authorizationStored"], false);
    assert!(text(&status["risks"][0], "message").contains("10.0.9") && text(&status["risks"][0], "message").contains("Esc"));
    assert!(!status.to_string().contains("SIMSERVER01"));
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["canWrite"], false);
    assert!(text(&preview, "blockedReason").contains("尚未开启"));
    let fingerprint = preview["fingerprint"].clone();
    // Off: refused before anything is sent, even with a confirmation.
    assert!(w.core.call("summaries.zotero.write", json!({"id":w.summary_id,"confirmed":true,"fingerprint":fingerprint})).unwrap_err().contains("默认关闭"));
    w.enable();
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["canWrite"], true, "{preview}");
    assert_eq!(preview["target"]["parentKey"], "PAPER001");
    assert_eq!(preview["target"]["confirmedInZotero"], true);
    assert_eq!(preview["target"]["title"], "Probabilistic failure prediction");
    assert_eq!(preview["existing"]["childNotes"], 1);
    assert_eq!(preview["duplicate"], false);
    assert_eq!(preview["note"]["tag"], "RWB-AI-Summary");
    assert!(text(&preview["note"], "markdown").contains("仅依据摘要") && text(&preview["note"], "markdown").contains("〔原文〕模型做了异方差校准"));
    assert!(text(&preview, "notice").contains("不会修改、覆盖或删除"));
    assert!(text(&preview["risks"][0], "message").contains("始终允许"));
    // Without the confirmation, or with another content than the one previewed, nothing is sent.
    for args in [json!({"id":w.summary_id,"fingerprint":fingerprint}), json!({"id":w.summary_id,"confirmed":"yes","fingerprint":fingerprint}), json!({"id":w.summary_id,"confirmed":true}), json!({"id":w.summary_id,"confirmed":true,"fingerprint":"0000"})] {
        let refused = w.core.call("summaries.zotero.write", args).unwrap_err();
        assert!(refused.contains("没有发送任何请求"), "{refused}");
    }
    assert!(w.sim.changes().is_empty(), "previews and refusals only read: {:?}", w.sim.changes());
}

#[test]
fn a_denied_or_throttled_authorization_writes_nothing_and_keeps_the_summary() {
    let w = writer();
    w.enable();
    w.sim.answer("deny");
    let denied = w.write(&w.summary_id);
    assert_eq!(denied["status"], "denied");
    assert_eq!(denied["summaryKept"], true);
    assert!(text(&denied, "message").contains("拒绝"));
    w.sim.answer("throttle");
    let throttled = w.write(&w.summary_id);
    assert_eq!(throttled["status"], "rate-limited");
    assert_eq!(throttled["retryAfterSeconds"], 30);
    assert_eq!(w.sim.changes(), ["POST /api/local/authorize", "POST /api/local/authorize"]);
    assert_eq!(w.sim.notes().len(), 1);
    // The result in the workbench is complete and records no write.
    let summary = w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap();
    assert!(text(&summary, "content").contains("异方差校准"));
    assert!(summary["zotero"].is_null());
    assert_eq!(w.core.call("summaries.zotero.status", json!({})).unwrap()["authorizationStored"], false);
}

#[test]
fn a_single_authorization_creates_one_child_note_and_never_a_duplicate() {
    let w = writer();
    w.enable();
    let written = w.write(&w.summary_id);
    assert_eq!(written["status"], "written", "{written}");
    assert_eq!(written["noteKey"], "NEWNOTE1");
    assert_eq!(written["verified"], true);
    assert_eq!(written["authorization"], "single-use");
    assert_eq!(w.sim.changes(), ["POST /api/local/authorize", "POST /api/users/0/items"]);
    {
        let state = w.sim.state.lock().unwrap();
        let authorize = state.requests.iter().find(|r| r.path == "/api/local/authorize").unwrap();
        assert_eq!(authorize.header("zotero-server-id"), Some("SIMSERVER01"));
        assert_eq!(serde_json::from_str::<Value>(&authorize.body).unwrap(), json!({"appName":"Research Workbench"}));
        let create = state.requests.iter().find(|r| r.method == "POST" && r.path == "/api/users/0/items").unwrap();
        assert_eq!(create.header("zotero-server-id"), Some("SIMSERVER01"));
        assert_eq!(create.header("zotero-api-key"), Some("sim-local-key-1-once"));
        let sent: Value = serde_json::from_str(&create.body).unwrap();
        assert_eq!(sent.as_array().unwrap().len(), 1);
        assert_eq!(sent[0]["itemType"], "note");
        assert_eq!(sent[0]["parentItem"], "PAPER001");
        assert_eq!(sent[0]["tags"], json!([{"tag":"RWB-AI-Summary"}]));
        // A new item only: nothing that could address an existing one.
        assert!(sent[0].get("key").is_none() && sent[0].get("version").is_none());
        let html = text(&sent[0], "note");
        assert!(html.starts_with("<h1>快速阅读摘要：Probabilistic failure prediction</h1>") && html.contains("<ul><li>要点一</li><li>要点二</li></ul>") && html.contains("仅依据摘要") && html.contains(&format!("rwb-summary/{}/", w.summary_id)));
        // Neither request looks like a browser.
        for request in [authorize, create] {
            assert!(request.header("origin").is_none() && request.header("referer").is_none());
            assert!(request.header("user-agent").is_some_and(|agent| agent.starts_with("ResearchWorkbench/") && !agent.contains("Mozilla")));
        }
    }
    // A single-use authorization is not kept anywhere.
    assert!(!w.core.secrets.exists("zotero-write:SIMSERVER01"));
    let recorded = w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap();
    assert_eq!(recorded["zotero"]["writes"][0]["noteKey"], "NEWNOTE1");
    assert!(!recorded.to_string().contains("sim-local-key"));
    // The refreshed cache shows the new note beside the user's own one.
    let detail = w.core.call("paper.detail", json!({"paperId":w.paper_id})).unwrap();
    assert_eq!(detail["zoteroNotes"].as_array().unwrap().len(), 2);

    // The same version with the same content is never written twice.
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["duplicate"], true);
    assert_eq!(preview["canWrite"], false);
    assert_eq!(preview["existing"]["duplicateNoteKey"], "NEWNOTE1");
    let again = w.write(&w.summary_id);
    assert_eq!(again["status"], "duplicate");
    assert_eq!(again["noteKey"], "NEWNOTE1");
    assert_eq!(w.sim.changes().len(), 2, "no second authorization and no second note");
    // Even if the workbench record of the write is lost, the note in Zotero is recognised.
    {
        let db = w.core.db.lock().unwrap();
        let stored: String = db.query_row("SELECT data FROM summaries WHERE id=?1", [&w.summary_id], |r| r.get(0)).unwrap();
        let mut data: Value = serde_json::from_str(&stored).unwrap();
        data.as_object_mut().unwrap().remove("zotero");
        db.execute("UPDATE summaries SET data=?1 WHERE id=?2", params![data.to_string(), w.summary_id]).unwrap();
    }
    assert!(w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap()["zotero"].is_null());
    assert_eq!(w.write(&w.summary_id)["status"], "duplicate");
    assert_eq!(w.sim.changes().len(), 2);

    // An edited summary is different content: a new child note, the earlier one untouched.
    let first_note = w.sim.notes().iter().find(|n| n["key"] == "NEWNOTE1").unwrap().clone();
    w.core.call("summaries.update", json!({"id":w.summary_id,"content":"人工改写后的总结。"})).unwrap();
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["duplicate"], false);
    assert_eq!(preview["canWrite"], true);
    let second = w.write(&w.summary_id);
    assert_eq!(second["status"], "written");
    assert_eq!(second["noteKey"], "NEWNOTE2");
    let notes = w.sim.notes();
    assert_eq!(notes.len(), 3);
    assert_eq!(notes.iter().find(|n| n["key"] == "NEWNOTE1").unwrap(), &first_note);
    assert_eq!(notes.iter().find(|n| n["key"] == "NOTEUSER").unwrap()["data"]["note"], USER_NOTE, "the user's own note is never modified");
    assert_eq!(notes.iter().find(|n| n["key"] == "NOTEUSER").unwrap()["version"], 4);
    assert!(text(&notes.iter().find(|n| n["key"] == "NEWNOTE2").unwrap()["data"], "note").contains("人工改写后的总结。"));
    // Every request that changed anything was an authorization or the creation of a new item.
    assert!(w.sim.changes().iter().all(|change| change == "POST /api/local/authorize" || change == "POST /api/users/0/items"), "{:?}", w.sim.changes());
    assert_eq!(w.sim.count("POST", "/api/users/0/items"), 2);
    let after = w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap();
    assert_eq!(after["zotero"]["writes"].as_array().unwrap().len(), 1, "the lost record is not invented; the new write is recorded");
    assert_eq!(after["zotero"]["writes"][0]["noteKey"], "NEWNOTE2");
}

#[test]
fn a_failed_entry_in_a_successful_response_is_a_failure() {
    let w = writer();
    w.enable();
    w.sim.state.lock().unwrap().reject = Some(json!({"code":400,"message":"Parent item PAPER001 cannot have child notes (key sim-local-key-1-once)"}));
    let failed = w.write(&w.summary_id);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["category"], "rejected");
    assert_eq!(failed["summaryKept"], true);
    assert!(text(&failed, "message").contains("cannot have child notes") && text(&failed, "message").contains("代码 400"));
    assert!(!failed.to_string().contains("sim-local-key"), "the authorization is not echoed: {failed}");
    assert_eq!(w.sim.notes().len(), 1);
    assert!(w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap()["zotero"].is_null());
    assert_eq!(w.preview(&w.summary_id)["duplicate"], false);
    // Once Zotero accepts it, a later confirmed attempt succeeds.
    w.sim.state.lock().unwrap().reject = None;
    assert_eq!(w.write(&w.summary_id)["status"], "written");
    assert_eq!(w.sim.notes().len(), 2);
}

#[test]
fn a_remembered_authorization_lives_only_in_the_credential_store_and_can_be_cleared() {
    let w = writer();
    w.enable();
    w.sim.answer("always");
    let first = w.write(&w.summary_id);
    assert_eq!(first["status"], "written");
    assert_eq!(first["authorization"], "remembered");
    assert_eq!(w.core.secrets.get("zotero-write:SIMSERVER01").unwrap().as_deref(), Some("sim-local-key-1-always"));
    let status = w.core.call("summaries.zotero.status", json!({})).unwrap();
    assert_eq!(status["authorizationStored"], true);
    assert_eq!(status["authorizationForThisLibrary"], true);
    assert_eq!(status["secretStorage"], "memory");
    // It is in no setting, no result and no file of the workspace.
    for visible in [status, w.core.call("settings.get", json!({})).unwrap(), w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap(), w.preview(&w.summary_id), first] {
        assert!(!visible.to_string().contains("sim-local-key"), "{visible}");
    }
    w.core.call("summaries.note.save", json!({"id":w.summary_id})).unwrap();
    w.core.call("summaries.export", json!({"id":w.summary_id,"save":true})).unwrap();
    w.core.call("backup", json!({})).unwrap();
    assert!(!scan(w.temp.path(), b"sim-local-key"));
    // The next confirmed write uses it without another dialog.
    let other = summarise(&w.core, &w.paper_id, "另一个版本的总结。");
    let second = w.write(&other);
    assert_eq!(second["status"], "written");
    assert_eq!(second["authorization"], "stored");
    assert_eq!(w.sim.count("POST", "/api/local/authorize"), 1);
    // Still nothing without a confirmation, authorization or not.
    assert!(w.core.call("summaries.zotero.write", json!({"id":other,"fingerprint":w.preview(&other)["fingerprint"]})).is_err());
    // A stored authorization Zotero no longer accepts is dropped, not retried.
    w.sim.state.lock().unwrap().keys.clear();
    let third = summarise(&w.core, &w.paper_id, "第三个版本的总结。");
    let expired = w.write(&third);
    assert_eq!(expired["status"], "failed");
    assert_eq!(expired["category"], "authorization-expired");
    assert!(!w.core.secrets.exists("zotero-write:SIMSERVER01"));
    assert_eq!(w.sim.notes().len(), 3);
    // Asking again goes through the dialog; clearing removes what was remembered.
    w.sim.answer("always");
    assert_eq!(w.write(&third)["status"], "written");
    assert!(w.core.secrets.exists("zotero-write:SIMSERVER01"));
    let cleared = w.core.call("summaries.zotero.forget", json!({})).unwrap();
    assert_eq!(cleared["cleared"], 1);
    assert!(!w.core.secrets.exists("zotero-write:SIMSERVER01"));
    assert_eq!(w.core.call("summaries.zotero.status", json!({})).unwrap()["authorizationStored"], false);
    assert_eq!(w.core.call("summaries.zotero.forget", json!({})).unwrap()["cleared"], 0);
}

#[test]
fn unsupported_or_foreign_zotero_instances_are_explained_and_never_written_to() {
    let w = writer();
    w.enable();
    // The target was moved to the trash in Zotero: a note under it would be lost with it.
    w.sim.state.lock().unwrap().items[0]["data"]["deleted"] = json!(1);
    let trashed = w.preview(&w.summary_id);
    assert_eq!(trashed["canWrite"], false);
    assert!(text(&trashed, "blockedReason").contains("回收站"), "{trashed}");
    let refused = w.core.call("summaries.zotero.write", json!({"id":w.summary_id,"confirmed":true,"fingerprint":trashed["fingerprint"]})).unwrap();
    assert_eq!(refused["status"], "failed");
    assert_eq!(refused["category"], "target");
    assert!(text(&refused, "message").contains("回收站") && text(&refused, "message").contains("没有写入任何内容"));
    w.sim.state.lock().unwrap().items[0]["data"].as_object_mut().unwrap().remove("deleted");
    assert_eq!(w.preview(&w.summary_id)["canWrite"], true);
    assert!(w.sim.changes().is_empty());
    // An older Zotero: its Local API is read-only.
    w.sim.state.lock().unwrap().version = "7.0.11".into();
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["canWrite"], false);
    assert_eq!(preview["capability"]["reason"], "version-too-old");
    assert!(text(&preview, "blockedReason").contains("7.0.11") && text(&preview, "blockedReason").contains("Zotero 10"));
    let old = w.core.call("summaries.zotero.write", json!({"id":w.summary_id,"confirmed":true,"fingerprint":preview["fingerprint"]})).unwrap();
    assert_eq!(old["status"], "unsupported");
    assert_eq!(old["reason"], "version-too-old");
    assert_eq!(old["summaryKept"], true);
    // Another instance, that is another library, answers on the port.
    {
        let mut state = w.sim.state.lock().unwrap();
        state.version = "10.0.9".into();
        state.server_id = "OTHERSERVER".into();
    }
    let foreign = w.core.call("summaries.zotero.write", json!({"id":w.summary_id,"confirmed":true,"fingerprint":preview["fingerprint"]})).unwrap();
    assert_eq!(foreign["status"], "unsupported");
    assert_eq!(foreign["reason"], "library-mismatch");
    let status = w.core.call("summaries.zotero.status", json!({})).unwrap();
    assert_eq!(status["supported"], false);
    assert_eq!(status["risks"][0]["confirmedForThisVersion"], true);
    // Zotero does not run at all.
    w.core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1")).unwrap();
    let offline = w.core.call("summaries.zotero.write", json!({"id":w.summary_id,"confirmed":true,"fingerprint":preview["fingerprint"]})).unwrap();
    assert_eq!(offline["reason"], "offline");
    assert!(w.sim.changes().is_empty(), "{:?}", w.sim.changes());
    // A service that does not say which Zotero it is gets no write either.
    let unknown = serve(|_| (200, "{}".to_string()));
    w.core.put_setting("zoteroUrl", &json!(unknown.url)).unwrap();
    let silent = w.core.call("summaries.zotero.write", json!({"id":w.summary_id,"confirmed":true,"fingerprint":preview["fingerprint"]})).unwrap();
    assert_eq!(silent["status"], "unsupported");
    assert_eq!(silent["reason"], "version-unknown");
    let seen = unknown.seen.lock().unwrap();
    assert!(!seen.is_empty() && seen.iter().all(|request| request.starts_with("GET ")), "{seen:?}");
    // The summary itself is as it was.
    assert!(text(&w.core.call("summaries.get", json!({"id":w.summary_id})).unwrap(), "content").contains("异方差校准"));
}

#[test]
fn the_preview_says_that_saving_to_zotero_is_off_whatever_else_stands_in_the_way() {
    let w = writer();
    let reasons = |preview: &Value| -> Vec<String> { preview["blockedReasons"].as_array().unwrap().iter().map(|reason| reason.as_str().unwrap().to_string()).collect() };
    // Off, with a Zotero that could take the write: the switch is the only reason.
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["enabled"], false);
    let only = reasons(&preview);
    assert_eq!(only.len(), 1, "{preview}");
    assert!(only[0].contains("默认关闭") && only[0].contains("尚未开启"), "{only:?}");
    assert_eq!(preview["blockedReason"], only[0].as_str());
    // Off, and the running Zotero does not say which instance it is: it could not take a
    // write either. Both are said, the switch first; the other reason does not hide it.
    w.sim.state.lock().unwrap().server_id = String::new();
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["enabled"], false);
    assert_eq!(preview["canWrite"], false);
    assert_eq!(preview["capability"]["reason"], "no-server-id");
    let both = reasons(&preview);
    assert_eq!(both.len(), 2, "{preview}");
    assert!(both[0].contains("默认关闭"), "{both:?}");
    assert!(both[1].contains("Zotero-Server-ID"), "{both:?}");
    assert_eq!(preview["blockedReason"], both[1].as_str());
    // The same with a Zotero whose Local API is read-only.
    {
        let mut state = w.sim.state.lock().unwrap();
        state.server_id = "SIMSERVER01".into();
        state.version = "7.0.11".into();
    }
    let both = reasons(&w.preview(&w.summary_id));
    assert!(both.len() == 2 && both[0].contains("默认关闭") && both[1].contains("7.0.11"), "{both:?}");
    // Switched on, only what really stands in the way is left.
    w.enable();
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["enabled"], true);
    let left = reasons(&preview);
    assert!(left.len() == 1 && left[0].contains("7.0.11") && !left[0].contains("默认关闭"), "{left:?}");
    w.sim.state.lock().unwrap().version = "10.0.8".into();
    let preview = w.preview(&w.summary_id);
    assert_eq!(preview["canWrite"], true, "{preview}");
    assert!(reasons(&preview).is_empty());
    assert_eq!(preview["blockedReason"], Value::Null);
    // No preview asked Zotero for an authorization or wrote anything.
    assert!(w.sim.changes().is_empty(), "{:?}", w.sim.changes());
}

#[test]
fn local_papers_cannot_be_written_to_zotero_and_new_tables_arrive_on_reopen() {
    let (temp, core) = empty_core();
    let paper = core.save_paper(json!({"title":"A paper that is not in Zotero","abstract":"Only an abstract.","doi":"10.1/local"})).unwrap();
    let summary = summarise(&core, text(&paper, "id"), "仅依据摘要的总结。");
    core.call("settings.set", json!({"key":"summaryZoteroWriteEnabled","value":true})).unwrap();
    let preview = core.call("summaries.zotero.preview", json!({"id":summary})).unwrap();
    assert_eq!(preview["canWrite"], false);
    assert!(text(&preview, "blockedReason").contains("不是 Zotero 条目"));
    assert!(core.call("summaries.zotero.write", json!({"id":summary,"confirmed":true,"fingerprint":preview["fingerprint"]})).unwrap_err().contains("不是 Zotero 条目"));
    // A workspace created before the run table existed gains it, keeping its summaries.
    core.db.lock().unwrap().execute_batch("DROP TABLE summary_runs;").unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reopened.call("summaries.list", json!({"paperId":paper["id"]})).unwrap()["items"][0]["id"], summary.as_str());
    assert!(reopened.call("summaries.run.list", json!({"paperId":paper["id"]})).unwrap()["items"].as_array().unwrap().is_empty());
}
