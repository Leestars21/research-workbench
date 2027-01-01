//! Diagnostics against simulated services: what each check reports for the situations a
//! user actually meets, and that no result ever carries a key.

use super::*;
use crate::attachment_tests::{cache, fixture, paragraphs};
use crate::test_support::{core, serve};
use std::sync::{Arc, Mutex};

fn run(core: &Core, args: Value) -> Value {
    core.call("diagnostics.run", args).unwrap()
}
/// One check of a fresh run.
fn check(core: &Core, id: &str, mut args: Value) -> Value {
    args["only"] = json!([id]);
    run(core, args)["items"][0].clone()
}
fn item<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["items"].as_array().unwrap().iter().find(|item| item["id"] == id).unwrap()
}
fn verdict(item: &Value) -> (&str, &str) {
    (text(item, "status"), text(item, "code"))
}

#[test]
fn a_fresh_workspace_without_zotero_says_what_is_missing_and_what_works() {
    let (_temp, core) = core();
    let report = run(&core, json!({}));
    let ids: Vec<&str> = report["items"].as_array().unwrap().iter().map(|item| text(item, "id")).collect();
    assert_eq!(ids, CHECKS);
    // Zotero is not running: a failure with the stage it failed at, not an empty library.
    let zotero = item(&report, "zotero");
    assert_eq!(zotero["status"], "failed");
    assert!(matches!(text(zotero, "code"), "offline" | "timeout"), "{zotero}");
    assert_eq!(zotero["facts"]["stage"], "ping");
    assert_eq!(zotero["facts"]["binding"]["status"], "unbound");
    // Nothing to exercise is "not run", never "verified" and never "failed".
    assert_eq!(verdict(item(&report, "attachments")), ("not-run", "no-attachments-known"));
    assert_eq!(verdict(item(&report, "mineru")), ("not-run", "root-not-found"));
    assert_eq!(verdict(item(&report, "models")), ("not-run", "no-api-service"));
    assert_eq!(item(&report, "models")["facts"]["agent"], "reported-by-desktop-shell");
    // The default translation service needs no key, and still is unproven until tested.
    assert_eq!(verdict(item(&report, "translate")), ("not-run", "not-tested"));
    assert_eq!(item(&report, "translate")["facts"]["primary"]["id"], "mymemory");
    assert_eq!(verdict(item(&report, "index")), ("not-run", "no-index"));
    // The database and the workspace directories were written to, so they are verified.
    assert_eq!(verdict(item(&report, "database")), ("verified", "ok"));
    assert_eq!(item(&report, "database")["facts"]["integrity"], "ok");
    assert_eq!(verdict(item(&report, "paths")), ("verified", "writable"));

    // Technical detail is separate from the checks: versions, stages, errors, a step log.
    let technical = &report["technical"];
    assert_eq!(technical["versions"]["core"], env!("CARGO_PKG_VERSION"));
    assert_eq!(technical["versions"]["schemaVersion"], crate::SCHEMA_VERSION);
    assert_eq!(technical["environment"]["secretStorage"], "memory");
    assert_eq!(technical["tests"].as_array().unwrap().len(), 8);
    let failing: Vec<&str> = technical["errors"].as_array().unwrap().iter().map(|error| text(error, "check")).collect();
    assert_eq!(failing, ["zotero", "attachments", "mineru", "models", "translate", "index"]);
    assert_eq!(technical["errors"][0]["stage"], "ping");
    assert!(technical["log"].as_array().unwrap().iter().any(|step| step["check"] == "paths" && step["ok"] == true));

    // Single checks can be repeated; unknown names are refused instead of ignored.
    let some = run(&core, json!({"only":["paths","database"]}));
    assert_eq!(some["items"].as_array().unwrap().iter().map(|item| text(item, "id")).collect::<Vec<_>>(), ["database", "paths"]);
    assert!(core.call("diagnostics.run", json!({"only":["database","agent"]})).unwrap_err().contains("未知的检查项"));
}

#[test]
fn only_what_was_actually_read_counts_as_verified() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    // Zotero answers a real read. Nothing was opened yet, so nothing else is proven.
    let before = run(&f.core, json!({"only":["zotero","attachments","mineru","index"]}));
    assert_eq!(verdict(item(&before, "zotero")), ("verified", "connected"));
    assert_eq!(item(&before, "zotero")["facts"]["version"], "10.0.8");
    assert_eq!(item(&before, "zotero")["facts"]["topLevelItems"], 1);
    assert_eq!(item(&before, "zotero")["facts"]["readOnly"], true);
    assert_eq!(verdict(item(&before, "attachments")), ("not-run", "no-attachments-known"));
    // Two cache directories exist; a directory that exists is not a usable cache.
    let unmatched = item(&before, "mineru");
    assert_eq!(verdict(unmatched), ("not-run", "nothing-to-match"));
    assert_eq!(unmatched["facts"]["caches"], 2);
    assert_eq!(verdict(item(&before, "index")), ("not-run", "no-index"));

    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let opened = run(&f.core, json!({"only":["zotero","attachments","mineru","index"]}));
    assert_eq!(item(&opened, "zotero")["facts"]["binding"]["status"], "bound");
    let attachments = item(&opened, "attachments");
    assert_eq!(verdict(attachments), ("verified", "all-readable"));
    assert_eq!(attachments["facts"]["known"], 3);
    assert_eq!(attachments["facts"]["readable"], 3);
    // Both matched caches were parsed just now; the third attachment simply has none.
    let mineru = item(&opened, "mineru");
    assert_eq!(verdict(mineru), ("verified", "usable"));
    assert_eq!(mineru["facts"]["sampled"], 2);
    assert_eq!(mineru["facts"]["sampledUsable"], 2);
    assert_eq!(mineru["facts"]["knownAttachmentsWithoutCache"], 1);
    assert!(mineru["facts"]["samples"][0]["chunks"].as_u64().unwrap() > 0);
    // Reading a cache does not build an index.
    assert_eq!(verdict(item(&opened, "index")), ("not-run", "no-index"));
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":"ATTACHA1"})).unwrap();
    let index = check(&f.core, "index", json!({}));
    assert_eq!(verdict(&index), ("verified", "searchable"));
    assert_eq!(index["facts"]["mineruIndexedAttachments"], 1);
    assert!(index["facts"]["searchHits"].as_u64().unwrap() > 0);

    // One cache loses its text: part works. Both unusable: the check fails.
    fs::remove_file(f.caches.join("102/full.md")).unwrap();
    let partial = check(&f.core, "mineru", json!({"rescan":true}));
    assert_eq!(verdict(&partial), ("partial", "some-unreadable"));
    assert!(partial["facts"]["samples"].as_array().unwrap().iter().any(|sample| sample["usable"] == false && sample["stage"] == "incomplete-cache"));
    fs::write(f.caches.join("101/full.md"), "   ").unwrap();
    assert_eq!(verdict(&check(&f.core, "mineru", json!({"rescan":true}))), ("failed", "unreadable"));

    // A deleted file and a file that is not a PDF are found by opening them.
    let storage = f.temp.path().join("zotero-data/storage");
    fs::remove_file(storage.join("ATTACHC1/supplement.pdf")).unwrap();
    fs::write(storage.join("ATTACHB1/translation.pdf"), "not a pdf at all").unwrap();
    let damaged = check(&f.core, "attachments", json!({}));
    assert_eq!(verdict(&damaged), ("partial", "some-unreadable"));
    assert_eq!(damaged["facts"]["readable"], 1);
    assert_eq!(damaged["facts"]["missing"], 1);
    assert_eq!(damaged["facts"]["unreadable"], 1);
    let problems: Vec<&str> = damaged["facts"]["problems"].as_array().unwrap().iter().map(|problem| text(problem, "problem")).collect();
    assert!(problems.contains(&"missing") && problems.contains(&"unreadable"));
    fs::remove_file(storage.join("ATTACHA1/original.pdf")).unwrap();
    fs::remove_file(storage.join("ATTACHB1/translation.pdf")).unwrap();
    assert_eq!(verdict(&check(&f.core, "attachments", json!({}))), ("failed", "none-readable"));

    // Diagnostics only ever read from Zotero, and never talk to a plugin endpoint.
    assert!(f.zotero.requests.lock().unwrap().iter().all(|request| !request.contains("mcp") && !request.contains("authorize")));
}

#[test]
fn caches_and_files_are_checked_without_waiting_for_zotero() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":"ATTACHA1"})).unwrap();
    // The stored attachment lists are old by now, as they are on any later day.
    f.core.db.lock().unwrap().execute("UPDATE attachments SET cached_at='2020-01-01T00:00:00.000Z'", []).unwrap();
    let asked = || f.zotero.requests.lock().unwrap().len();
    let before = asked();
    let report = run(&f.core, json!({"only":["attachments","mineru","index","database","paths"],"rescan":true}));
    assert_eq!(asked(), before, "only the Zotero check contacts Zotero");
    assert_eq!(verdict(item(&report, "attachments")), ("verified", "all-readable"));
    assert_eq!(verdict(item(&report, "mineru")), ("verified", "usable"));
    assert_eq!(item(&report, "mineru")["facts"]["sampledUsable"], 2);
    assert_eq!(verdict(item(&report, "index")), ("verified", "searchable"));

    // With Zotero stopped the same checks give the same answers; only the connection fails.
    f.core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1")).unwrap();
    let offline = run(&f.core, json!({}));
    assert_eq!(item(&offline, "zotero")["status"], "failed");
    assert_eq!(item(&offline, "zotero")["facts"]["cachedPapers"], 1);
    assert_eq!(item(&offline, "zotero")["facts"]["binding"]["status"], "bound-zotero-not-running");
    assert_eq!(verdict(item(&offline, "attachments")), ("verified", "all-readable"));
    assert_eq!(verdict(item(&offline, "mineru")), ("verified", "usable"));
    assert_eq!(verdict(item(&offline, "index")), ("verified", "searchable"));
    // An attachment whose file is gone is still reported, from the disk, without Zotero.
    fs::remove_file(f.temp.path().join("zotero-data/storage/ATTACHA1/original.pdf")).unwrap();
    let missing = check(&f.core, "mineru", json!({}));
    assert_eq!(verdict(&missing), ("partial", "some-unreadable"));
    assert!(missing["facts"]["samples"].as_array().unwrap().iter().any(|sample| sample["usable"] == false && sample["stage"] == "unavailable"));
}

#[test]
fn unclaimed_parse_reuses_known_listing_without_contacting_zotero() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();

    // Keep the parser's parent and real PDF SHA, but remove its attachment claim.
    let mapping_path = f.caches.join("101/_llm_source.json");
    let mut mapping: Value =
        serde_json::from_slice(&fs::read(&mapping_path).unwrap()).unwrap();
    assert_eq!(mapping["parentItemKey"], f.paper["key"]);
    let pdf_sha = crate::hash(
        &fs::read(f.temp.path().join("zotero-data/storage/ATTACHA1/original.pdf")).unwrap(),
    );
    assert_eq!(mapping["contentSha256"], pdf_sha);
    assert!(mapping.as_object_mut().unwrap().remove("attachmentKey").is_some());
    let parser_bytes = mapping.to_string().into_bytes();
    fs::write(&mapping_path, &parser_bytes).unwrap();
    f.core.mineru_catalog(true).unwrap();

    // A normal short-window lookup would refresh this list and fail the assertion.
    f.core.db.lock().unwrap().execute(
        "UPDATE attachments SET cached_at='2020-01-01T00:00:00.000Z'", [],
    ).unwrap();
    let before = f.zotero.requests.lock().unwrap().clone();
    let resolution = f.core.mineru_resolve_within(&id, "ATTACHA1", KNOWN_LISTINGS).unwrap();
    assert_eq!(resolution["status"], "matched", "{resolution}");
    assert_eq!(resolution["attachmentKey"], "ATTACHA1");
    assert_eq!(resolution["matchedBy"], "auto-sha256", "{resolution}");
    assert_eq!(resolution["contentVerification"], "sha256-verified");
    assert_eq!(resolution["sourceContentSha256"], pdf_sha);
    assert_eq!(
        f.zotero.requests.lock().unwrap().as_slice(), before.as_slice(),
        "automatic matching must use the known listing without contacting Zotero",
    );

    // Exercise the complete validation entry point used by diagnostics.
    let validation = f.core.mineru_validate_within(
        &json!({"paperId":id,"attachmentKey":"ATTACHA1"}), KNOWN_LISTINGS,
    ).unwrap();
    assert_eq!(validation["stage"], "parsed", "{validation}");
    assert_eq!(validation["usable"], true, "{validation}");
    assert!(validation["chunks"].as_u64().unwrap_or(0) > 0);
    assert_eq!(
        f.zotero.requests.lock().unwrap().as_slice(), before.as_slice(),
        "cache validation must remain offline even for an unclaimed parse",
    );
    assert_eq!(fs::read(&mapping_path).unwrap(), parser_bytes);
}

#[test]
fn linked_pdf_diagnostics_never_borrow_storage_or_contact_zotero() {
    for mode in ["linked_file", "linked_url"] {
        let f = fixture();
        f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
        let requested = f.zotero.requests.lock().unwrap().len();
        f.core.db.lock().unwrap().execute(
            "UPDATE attachments SET data=json_set(data,'$.linkMode',?1,'$.path',NULL) WHERE key='ATTACHA1'", [mode]
        ).unwrap();
        let unresolved = check(&f.core, "attachments", json!({}));
        assert_eq!(unresolved["facts"]["unresolved"], 1, "{mode}");
        assert_eq!(unresolved["facts"]["readable"], 2, "the same storage PDF must not substitute for {mode}");
        let external = f.temp.path().join("external.pdf");
        fs::write(&external, crate::attachment_tests::pdf("Linked PDF", 1)).unwrap();
        f.core.db.lock().unwrap().execute(
            "UPDATE attachments SET data=json_set(data,'$.path',?1) WHERE key='ATTACHA1'", [external.to_string_lossy().as_ref()]
        ).unwrap();
        let readable = check(&f.core, "attachments", json!({}));
        assert_eq!(readable["facts"]["readable"], 3, "{mode}");
        fs::remove_file(external).unwrap();
        let missing = check(&f.core, "attachments", json!({}));
        assert_eq!(missing["facts"]["missing"], 1, "{mode}");
        assert_eq!(missing["facts"]["readable"], 2, "{mode}");
        assert_eq!(f.zotero.requests.lock().unwrap().len(), requested, "diagnostics must remain offline for {mode}");
    }
}

#[test]
fn linked_pdf_diagnostics_do_not_require_a_zotero_storage_directory() {
    for mode in ["linked_file", "linked_url"] {
        let (temp, core) = core();
        let value = json!({"key":"LINKED01","paperId":"PAPER001","itemType":"attachment","linkMode":mode,"filename":"linked.pdf","isPdf":true,"path":null});
        core.db.lock().unwrap().execute(
            "INSERT INTO attachments(key,paper_id,data,cached_at) VALUES('LINKED01','PAPER001',?1,'2020-01-01')", [value.to_string()]
        ).unwrap();
        let unresolved = check(&core, "attachments", json!({}));
        assert_eq!(verdict(&unresolved), ("failed", "none-readable"), "{mode}");
        assert_eq!(unresolved["facts"]["dataDirFound"], false);
        assert_eq!(unresolved["facts"]["storageUnresolved"], 0);
        let file = temp.path().join("external.pdf");
        fs::write(&file, crate::attachment_tests::pdf("External linked PDF", 1)).unwrap();
        core.db.lock().unwrap().execute(
            "UPDATE attachments SET data=json_set(data,'$.path',?1) WHERE key='LINKED01'", [file.to_string_lossy().as_ref()]
        ).unwrap();
        assert_eq!(verdict(&check(&core, "attachments", json!({}))), ("verified", "all-readable"), "{mode}");
    }
}

#[test]
fn zotero_problems_are_named_by_the_stage_that_failed() {
    // Zotero is running but its Local API is switched off.
    let (_temp, plain) = core();
    let closed_api = serve(|request| if request.starts_with("GET /connector/ping") { (200, "{}".into()) } else { (403, "\"Local API is not enabled\"".into()) });
    plain.put_setting("zoteroUrl", &json!(closed_api.url)).unwrap();
    let disabled = check(&plain, "zotero", json!({}));
    assert_eq!(verdict(&disabled), ("failed", "local-api-disabled"));
    assert_eq!(disabled["facts"]["stage"], "local-api");
    assert_eq!(disabled["facts"]["httpStatus"], 403);
    assert!(closed_api.seen.lock().unwrap().iter().all(|request| request.starts_with("GET ")));
    // Only a loopback address is ever contacted.
    plain.put_setting("zoteroUrl", &json!("http://example.com:23119")).unwrap();
    assert_eq!(verdict(&check(&plain, "zotero", json!({}))), ("failed", "invalid-address"));

    // Another Zotero instance answers on the port this workspace was bound through.
    let f = fixture();
    *f.zotero.server_id.lock().unwrap() = Some("instance-A".into());
    f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
    assert_eq!(verdict(&check(&f.core, "zotero", json!({}))), ("verified", "connected"));
    *f.zotero.server_id.lock().unwrap() = Some("instance-B".into());
    let other = check(&f.core, "zotero", json!({}));
    assert_eq!(verdict(&other), ("failed", "library-mismatch"));
    assert_eq!(other["facts"]["binding"]["bound"]["serverId"], "instance-A");
    assert_eq!(other["facts"]["serverId"], "instance-B");
}

#[test]
fn a_wrong_mineru_path_and_caches_that_match_nothing_are_told_apart() {
    let f = fixture();
    f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
    let set_root = |value: Value| f.core.call("settings.set", json!({"key":"mineruRoot","value":value})).unwrap();

    // A manual path that does not exist is an error, and no other directory is used instead.
    set_root(json!(f.temp.path().join("does-not-exist")));
    let wrong = check(&f.core, "mineru", json!({}));
    assert_eq!(verdict(&wrong), ("failed", "manual-root-invalid"));
    assert!(text(&wrong["facts"]["roots"], "message").contains("未自动改用其他目录"));
    assert!(wrong["facts"]["roots"]["effectiveRoots"].as_array().unwrap().is_empty());

    // A directory that exists and holds nothing proves nothing.
    let empty = f.temp.path().join("empty-root");
    fs::create_dir_all(&empty).unwrap();
    set_root(json!(empty));
    assert_eq!(verdict(&check(&f.core, "mineru", json!({}))), ("not-run", "no-caches"));

    // Caches exist, but none of them belongs to an attachment of this library.
    let foreign = f.temp.path().join("foreign-caches");
    cache(&foreign, "501", "OTHERAT1", "OTHERPA1", &paragraphs("FOREIGN", 4), 2, "2030-01-01T00:00:00Z");
    set_root(json!(foreign));
    let mismatch = check(&f.core, "mineru", json!({}));
    assert_eq!(verdict(&mismatch), ("failed", "no-match"));
    assert_eq!(mismatch["facts"]["caches"], 1);
    assert_eq!(mismatch["facts"]["knownPdfAttachments"], 3);
    assert_eq!(mismatch["facts"]["knownAttachmentsWithCache"], 0);
    assert_eq!(mismatch["facts"]["unmatchedMappedCaches"], 1);
    assert_eq!(mismatch["facts"]["matchedAttachments"], 0);

    // Without a manual path and without any discovered directory there is nothing to check.
    set_root(json!(""));
    assert_eq!(verdict(&check(&f.core, "mineru", json!({}))), ("not-run", "root-not-found"));
}

#[test]
fn rejected_credentials_fail_the_service_and_the_key_appears_nowhere() {
    const KEY: &str = concat!("sk-", "public-fixture-token-", "01234567890123456789012345");
    let key_tail = &KEY[KEY.len()-24..];
    let key_prefix = &KEY[3..KEY.len()-24];
    let masked_key = format!("{}****{}", &KEY[..8], &KEY[KEY.len()-4..]);
    let masked_tail = format!("****{}", &KEY[KEY.len()-4..]);
    let service_masked_key = masked_key.clone();
    let (temp, core) = core();
    let accepted = Arc::new(Mutex::new(false));
    let gate = accepted.clone();
    let service = serve(move |_| {
        if *gate.lock().unwrap() {
            // A service that echoes what it was sent, key included, inside a normal answer.
            return (200, json!({"model":"m-1","choices":[{"finish_reason":"stop","message":{"content":format!("就绪（收到 Authorization: Bearer {KEY}）")}}]}).to_string());
        }
        // The service quotes the key back: in full, masked, and as the header it received.
        (401, json!({"error":{"message":format!("Incorrect API key provided: {KEY} (shown as {service_masked_key}). Authorization was Bearer {KEY}")}}).to_string())
    });
    for (id, capability) in [("lab-chat", "chat"), ("lab-translate", "translate")] {
        core.call("providers.save", json!({"id":id,"type":"openai-compatible","name":format!("实验室 {capability}"),"baseUrl":service.url,"defaultModel":"m-1","capabilities":[capability]})).unwrap();
        core.call("providers.secret.set", json!({"id":id,"value":KEY})).unwrap();
    }
    core.call("settings.set", json!({"key":"translateProvider","value":"lab-translate"})).unwrap();

    // Configured, with a key, and still unproven: nothing was sent yet.
    let configured = run(&core, json!({"only":["models","translate"]}));
    assert_eq!(verdict(item(&configured, "models")), ("not-run", "service-not-verified"));
    assert_eq!(verdict(item(&configured, "translate")), ("not-run", "not-tested"));
    assert!(service.seen.lock().unwrap().is_empty());

    let chat = core.call("providers.test", json!({"id":"lab-chat"})).unwrap();
    let translate = core.call("providers.test", json!({"id":"lab-translate"})).unwrap();
    assert_eq!((text(&chat, "status"), text(&chat, "category")), ("failed", "auth"));
    assert_eq!((text(&translate, "status"), text(&translate, "category")), ("failed", "auth"));
    assert!(text(&chat, "message").contains("服务端说明"));
    let report = run(&core, json!({}));
    assert_eq!(verdict(item(&report, "models")), ("failed", "service-failed"));
    assert_eq!(item(&report, "models")["facts"]["services"][0]["lastTest"]["category"], "auth");
    assert_eq!(verdict(item(&report, "translate")), ("failed", "test-failed"));
    assert_eq!(item(&report, "translate")["facts"]["primary"]["lastTest"]["category"], "auth");
    // The address is reduced to its host; the key is in none of the places a user can see.
    assert!(text(&item(&report, "models")["facts"]["services"][0], "host").starts_with("127.0.0.1:"));
    let visible = format!("{report}{chat}{translate}{}{}", core.call("settings.get", json!({})).unwrap(), core.call("providers.list", json!({})).unwrap());
    for fragment in [KEY, key_tail, key_prefix, masked_key.as_str(), masked_tail.as_str()] {
        assert!(!visible.contains(fragment), "{fragment} leaked: {visible}");
    }
    // What the service said is still there to read, with the key masked.
    assert!(visible.contains("Incorrect API key provided: ***") && visible.contains("Authorization was Bearer ***"), "{visible}");

    // The same services, once they answer a real request, are verified by that request.
    *accepted.lock().unwrap() = true;
    let answered = core.call("providers.test", json!({"id":"lab-chat"})).unwrap();
    assert_eq!(answered["status"], "ok");
    // The sample answer is shown to the user; a key echoed inside it is not.
    assert!(text(&answered["result"], "result").starts_with("就绪（收到 Authorization: Bearer ***"), "{answered}");
    let answered_visible = answered.to_string();
    for fragment in [KEY, key_tail, key_prefix, masked_key.as_str(), masked_tail.as_str()] {
        assert!(!answered_visible.contains(fragment), "{fragment} leaked: {answered}");
    }
    assert_eq!(core.call("providers.test", json!({"id":"lab-translate"})).unwrap()["status"], "ok");
    let working = run(&core, json!({"only":["models","translate"]}));
    assert_eq!(verdict(item(&working, "models")), ("verified", "service-verified"));
    assert_eq!(verdict(item(&working, "translate")), ("verified", "tested-ok"));
    let remembered = &item(&working, "translate")["facts"]["primary"]["lastTest"];
    assert_eq!(remembered["fresh"], true);
    assert!(remembered.get("result").is_none(), "only the outcome is kept: {remembered}");

    // A selected service without its key cannot run; a verified fallback makes that partial.
    core.call("settings.set", json!({"key":"translateProvider","value":"deepl"})).unwrap();
    assert_eq!(verdict(&check(&core, "translate", json!({}))), ("failed", "not-configured"));
    core.call("settings.set", json!({"key":"translateFallback","value":"lab-translate"})).unwrap();
    assert_eq!(verdict(&check(&core, "translate", json!({}))), ("partial", "fallback-only"));
    core.call("settings.set", json!({"key":"translateProvider","value":"no-such-service"})).unwrap();
    assert_eq!(verdict(&check(&core, "translate", json!({}))), ("failed", "service-missing"));
    core.call("settings.set", json!({"key":"translateProvider","value":"lab-chat"})).unwrap();
    assert_eq!(verdict(&check(&core, "translate", json!({}))), ("failed", "service-unsupported"));

    // A new key, a changed configuration or an old test all end the verification.
    core.call("providers.secret.set", json!({"id":"lab-chat","value":"sk-another-key-000000"})).unwrap();
    assert_eq!(verdict(&check(&core, "models", json!({}))), ("not-run", "service-not-verified"));
    assert_eq!(core.call("providers.test", json!({"id":"lab-chat"})).unwrap()["status"], "ok");
    assert_eq!(verdict(&check(&core, "models", json!({}))), ("verified", "service-verified"));
    core.call("providers.save", json!({"id":"lab-chat","type":"openai-compatible","name":"实验室 chat","baseUrl":service.url,"defaultModel":"m-2","capabilities":["chat"]})).unwrap();
    assert!(core.call("providers.list", json!({})).unwrap()["items"].as_array().unwrap().iter().find(|p| p["id"] == "lab-chat").unwrap()["lastTest"].is_null());
    let long_ago = (chrono::Utc::now() - chrono::Duration::hours(30)).to_rfc3339();
    core.put_setting("diagnosticsProviderTests", &json!({"lab-chat":{"status":"ok","capability":"chat","testedAt":long_ago}})).unwrap();
    let stale = check(&core, "models", json!({}));
    assert_eq!(verdict(&stale), ("not-run", "service-not-verified"));
    assert_eq!(stale["facts"]["services"][0]["code"], "test-stale");

    // Nothing was written to the workspace files either.
    drop(core);
    fn holds(directory: &Path, needle: &[u8]) -> bool {
        fs::read_dir(directory).unwrap().flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() { holds(&path, needle) } else { fs::read(&path).map(|bytes| bytes.windows(needle.len()).any(|window| window == needle)).unwrap_or(false) }
        })
    }
    assert!(!holds(temp.path(), KEY.as_bytes()));
}

#[test]
fn the_index_is_verified_by_searching_and_repaired_by_rebuilding() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":"ATTACHA1"})).unwrap();
    assert_eq!(verdict(&check(&f.core, "index", json!({}))), ("verified", "searchable"));

    // Passages written before attachments were tracked still need to be rebuilt.
    f.core.db.lock().unwrap().execute("INSERT INTO chunks(id,paper_id,text,page,source,section,parser_version,fingerprint) VALUES('legacy-0',?1,'legacy calibration passage',4,'full.md','text','mineru-content-list','old')", [&id]).unwrap();
    let legacy = check(&f.core, "index", json!({}));
    assert_eq!(verdict(&legacy), ("partial", "legacy-chunks"));
    assert_eq!(legacy["facts"]["legacyChunksWithoutAttachment"], 1);
    f.core.db.lock().unwrap().execute("DELETE FROM chunks WHERE attachment_key=''", []).unwrap();

    // The search index is emptied while the passages stay: counting rows would not notice.
    f.core.db.lock().unwrap().execute("INSERT INTO chunks_fts(chunks_fts) VALUES('delete-all')", []).unwrap();
    let broken = check(&f.core, "index", json!({}));
    assert_eq!(verdict(&broken), ("failed", "search-probe-failed"));
    assert!(broken["facts"]["chunks"].as_i64().unwrap() > 0);
    assert_eq!(broken["facts"]["searchHits"], 0);
    assert!(f.core.call("diagnostics.repair", json!({"target":"fulltext-index"})).unwrap_err().contains("明确确认"));
    assert!(f.core.call("diagnostics.repair", json!({"target":"everything","confirmed":true})).is_err());
    assert_eq!(f.core.call("diagnostics.repair", json!({"target":"fulltext-index","confirmed":true})).unwrap()["status"], "rebuilt");
    assert_eq!(verdict(&check(&f.core, "index", json!({}))), ("verified", "searchable"));
    assert_eq!(f.core.call("evidence.search", json!({"query":"calibration","attachments":[{"paperId":id,"attachmentKey":"ATTACHA1"}],"limit":50})).unwrap()["items"].as_array().unwrap().len(), 8);
}

#[test]
fn the_database_and_the_directories_are_checked_by_writing_and_nothing_is_left_behind() {
    let (temp, core) = core();
    core.call("notes.save", json!({"title":"备份前","content":"内容"})).unwrap();
    core.call("backup", json!({})).unwrap();
    let database = check(&core, "database", json!({}));
    assert_eq!(verdict(&database), ("verified", "ok"));
    assert_eq!(database["facts"]["writeProbe"], "rolled-back");
    assert_eq!(database["facts"]["counts"]["notes"], 1);
    assert_eq!(database["facts"]["backups"], 1);
    assert!(text(&database["facts"], "latestBackup").starts_with("backup-"));
    assert!(core.call("settings.get", json!({})).unwrap().get("diagnosticsWriteProbe").is_none());

    let paths = check(&core, "paths", json!({}));
    assert_eq!(verdict(&paths), ("verified", "writable"));
    assert_eq!(paths["facts"]["directories"].as_array().unwrap().len(), 8);
    fn probes(directory: &Path) -> usize {
        fs::read_dir(directory).unwrap().flatten().map(|entry| if entry.path().is_dir() { probes(&entry.path()) } else { entry.file_name().to_string_lossy().starts_with(".rwb-diagnostics-") as usize }).sum()
    }
    assert_eq!(probes(temp.path()), 0);

    // A report directory that became a file: exports fail, reading and notes still work.
    fs::remove_dir_all(temp.path().join("exports")).unwrap();
    fs::write(temp.path().join("exports"), "in the way").unwrap();
    let limited = check(&core, "paths", json!({}));
    assert_eq!(verdict(&limited), ("partial", "some-unwritable"));
    let reports = limited["facts"]["directories"].as_array().unwrap().iter().find(|directory| directory["id"] == "reportsDir").unwrap();
    assert_eq!(reports["writable"], false);
    assert_eq!(reports["error"], "路径不是文件夹");
    // Without the notes directory the workspace cannot save what the user writes.
    fs::remove_dir_all(temp.path().join("vault/notes")).unwrap();
    assert_eq!(verdict(&check(&core, "paths", json!({}))), ("failed", "essential-unwritable"));
}

#[test]
fn credentials_are_masked_and_ordinary_text_is_left_alone() {
    assert_eq!(scrub("Incorrect API key provided: sk-proj-abcdefgh12345678"), "Incorrect API key provided: sk-***");
    assert_eq!(scrub("密钥sk-live_ABCDEFGH1234 无效"), "密钥sk-*** 无效");
    assert_eq!(scrub("Authorization: Bearer abcdef1234567890 was rejected"), "Authorization: Bearer *** was rejected");
    assert_eq!(scrub("header DeepL-Auth-Key 1234abcd-5678:fx refused"), "header DeepL-Auth-Key *** refused");
    assert_eq!(scrub("https://api.example.com/v1?api_key=abc123&model=x&Token=zzz"), "https://api.example.com/v1?api_key=***&model=x&Token=***");
    // Identifiers, hashes, paths and words that merely contain the letters are kept.
    for plain in ["task-12345678 finished", "attachmentKey=ATTACHA1", "risk-assessment-report", "sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", "D:/Zotero/storage/ATTACHA1/original.pdf", "sk-1 is too short", "Bearer of bad news", "附件 ATTACHA1 ← D:/caches/101（依据：attachment-key）"] {
        assert_eq!(scrub(plain), plain);
    }
    let mut value = json!({"apiKey":"abc","hasKey":true,"secretStorage":"memory","attachmentKey":"ATTACHA1","nested":[{"access_token":"t","note":"key sk-live-abcdefgh1234"}],"usage":{"totalTokens":15},"message":"sent my-stored-key-42 to the service"});
    sanitize(&mut value, &["my-stored-key-42".to_string()]);
    assert_eq!(value, json!({"apiKey":"***","hasKey":true,"secretStorage":"memory","attachmentKey":"ATTACHA1","nested":[{"access_token":"***","note":"key sk-***"}],"usage":{"totalTokens":15},"message":"sent *** to the service"}));
    // A proxy address may carry a password; only where it points is reported.
    assert_eq!(proxy_summary("http://fixture-user:fixture-pass@proxy.local:7890"), json!("http://proxy.local:7890"));
    assert_eq!(proxy_summary("  "), Value::Null);
    assert!(!proxy_summary("user:pa55word@proxy").to_string().contains("pa55word"));
}
