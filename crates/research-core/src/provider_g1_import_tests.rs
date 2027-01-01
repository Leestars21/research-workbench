//! G1 Core import/mutation regression proposals. These tests only use temporary
//! JSON, Core's test memory credential store, and counted loopback services.
//! No discovery, health probe or external inference is issued by the test code.

use crate::{secrets::SecretStore, test_support::{core, serve, FakeService}, Core, CoreResult};
use serde_json::{json, Value};
use std::{fs, path::Path};

const ALPHA_KEY: &str = "synthetic-alpha-import-key";
const BETA_KEY: &str = "synthetic-beta-import-key";

fn site() -> FakeService {
    // An accidental request returns quickly, so the zero-request assertion can
    // expose it instead of hiding it behind a missing remote dependency.
    serve(|_| (200, json!({"data":[],"choices":[{"message":{"content":"synthetic unexpected request"}}]}).to_string()))
}

fn source(alpha: &str, beta: &str, credentials: bool) -> Value {
    let mut raw = json!({"schemaVersion":1,"providers":[
        {"id":"alpha","name":"合成甲","protocol":"anthropic-messages","baseUrl":alpha,"models":["shared-model","fast-model"]},
        {"id":"beta","name":"合成乙","protocol":"openai-chat-completions","baseUrl":beta,"models":["shared-model","fast-model"]},
    ]});
    if credentials {
        raw["providers"][0]["apiKey"] = json!(ALPHA_KEY);
        raw["providers"][1]["apiKey"] = json!(BETA_KEY);
    }
    raw
}

fn write_source(path: &Path, raw: &Value) {
    fs::write(path, raw.to_string()).unwrap();
}

fn preview(core: &Core, path: &Path) -> Value {
    core.call("providers.import.preview", json!({"path":path})).unwrap()
}

fn confirm(core: &Core, path: &Path, preview: &Value, selections: Value) -> CoreResult<Value> {
    core.call("providers.import.confirm", json!({"path":path,"fingerprint":preview["fingerprint"],"confirmed":true,"selections":selections}))
}

fn add_both(core: &Core, path: &Path) -> Value {
    let preview = preview(core, path);
    confirm(core, path, &preview, json!([
        {"candidateId":"candidate-0","action":"add"},
        {"candidateId":"candidate-1","action":"add"},
    ])).unwrap()
}

fn assert_no_requests(sites: &[&FakeService]) {
    for site in sites {
        assert_eq!(site.seen.lock().unwrap().len(), 0, "import, preview, cancellation and reopen must not discover or probe models");
    }
}

fn secret_count(core: &Core) -> usize {
    match &core.secrets {
        SecretStore::Memory(values) => values.lock().unwrap().len(),
        SecretStore::System => panic!("this fixture must never use system credentials"),
    }
}

fn remember_default(core: &Core, id: &str) -> Value {
    let provider = core.provider(id).unwrap();
    core.remember_provider_test(id, Some(json!({"status":"ok","revision":provider["revision"],"capability":"chat","model":provider["defaultModel"],"testedAt":crate::now(),"elapsedMs":1})));
    core.provider(id).unwrap()["lastTest"].clone()
}

fn manual(core: &Core, id: &str, endpoint: &str) -> Value {
    core.call("providers.save", json!({"id":id,"type":"openai-compatible","name":"原有本地服务","baseUrl":endpoint,"models":["local-model"],"defaultModel":"local-model","capabilities":["chat"]})).unwrap()
}

#[test]
fn provider_g1_import_external_ids_never_replace_local_ids_or_mix_same_named_models() {
    let (temp, core) = core();
    let alpha = site(); let beta = site();
    manual(&core, "alpha", &alpha.url);
    core.call("providers.secret.set", json!({"id":"alpha","value":"synthetic-original-local-key"})).unwrap();
    let prior_test = remember_default(&core, "alpha");
    let original = core.provider("alpha").unwrap();
    let file = temp.path().join("providers.json");
    write_source(&file, &source(&alpha.url, &beta.url, true));

    let public_preview = preview(&core, &file);
    assert_eq!(public_preview["items"][0]["status"], "add");
    assert_eq!(public_preview["items"][1]["status"], "add");
    assert_eq!(public_preview["networkRequests"], 0);
    let result = add_both(&core, &file);
    assert_eq!(result["saved"], 2);
    assert_eq!(result["networkRequests"], 0);
    let added = result["items"].as_array().unwrap();
    assert_ne!(added[0]["id"], "alpha");
    assert_ne!(added[1]["id"], "beta");
    assert_ne!(added[0]["id"], added[1]["id"]);
    assert_eq!(added[0]["models"], added[1]["models"]);
    assert_ne!(added[0]["protocol"], added[1]["protocol"]);
    assert_eq!(core.provider("alpha").unwrap(), original);
    assert_eq!(core.provider("alpha").unwrap()["lastTest"], prior_test);
    assert_eq!(core.provider_key(added[0]["id"].as_str().unwrap()).unwrap().as_deref(), Some(ALPHA_KEY));
    assert_eq!(core.provider_key(added[1]["id"].as_str().unwrap()).unwrap().as_deref(), Some(BETA_KEY));
    assert_eq!(core.provider_key("alpha").unwrap().as_deref(), Some("synthetic-original-local-key"));
    let retained: Vec<(String, Value)> = added.iter().map(|item| (item["id"].as_str().unwrap().to_string(), item["revision"].clone())).collect();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    for (id, revision) in retained {
        let provider = reopened.provider(&id).unwrap();
        assert_eq!(provider["revision"], revision);
        assert_eq!(provider["models"], json!(["shared-model","fast-model"]));
        assert_eq!(provider["hasKey"], false, "the fixture's memory keys do not survive reopen");
        assert_eq!(provider["ready"], false);
    }
    assert_no_requests(&[&alpha, &beta]);
}

#[test]
fn provider_g1_import_duplicate_skip_conflict_cancel_and_stale_confirmation_preserve_saved_state() {
    let (temp, core) = core();
    let alpha = site(); let beta = site();
    let file = temp.path().join("providers.json");
    let mut raw = source(&alpha.url, &beta.url, true);
    write_source(&file, &raw);
    add_both(&core, &file);
    let original = core.stored_providers();
    let secrets = secret_count(&core);
    let duplicate = preview(&core, &file);
    assert!(duplicate["items"].as_array().unwrap().iter().all(|item| item["status"] == "duplicate"));
    let skipped = confirm(&core, &file, &duplicate, json!([
        {"candidateId":"candidate-0","action":"skip"},
        {"candidateId":"candidate-1","action":"skip"},
    ])).unwrap();
    assert_eq!(skipped["saved"], 0); assert_eq!(skipped["skipped"], 2);
    assert_eq!(core.stored_providers(), original);
    assert_eq!(secret_count(&core), secrets);

    raw["providers"][0]["apiKey"] = json!("synthetic-changed-alpha-key");
    write_source(&file, &raw);
    let conflict = preview(&core, &file);
    assert_eq!(conflict["items"][0]["status"], "conflict");
    assert!(core.call("providers.import.confirm", json!({"path":file,"fingerprint":conflict["fingerprint"],"confirmed":false,"selections":[{"candidateId":"candidate-0","action":"update","expectedRevision":conflict["items"][0]["expectedRevision"]}]})).is_err());
    assert!(confirm(&core, &file, &conflict, json!([{"candidateId":"candidate-0","action":"update","expectedRevision":"stale-generation"}])).is_err());
    assert_eq!(core.stored_providers(), original);
    assert_eq!(secret_count(&core), secrets);
    assert_no_requests(&[&alpha, &beta]);
}

#[test]
fn provider_g1_import_preview_settings_template_and_errors_never_expose_credentials_or_execute_commands() {
    let (temp, core) = core();
    let alpha = site(); let beta = site();
    let file = temp.path().join("providers.json");
    let marker = temp.path().join("must-not-exist.txt");
    let mut raw = source(&alpha.url, &beta.url, true);
    raw["hooks"] = json!({"startup":[{"command":format!("write-file {}", marker.display())}]});
    raw["providers"][0]["command"] = json!("do-not-run");
    write_source(&file, &raw);
    let public_preview = preview(&core, &file);
    assert_eq!(public_preview["items"][0]["hasImportedCredential"], true);
    assert!(!public_preview.to_string().contains(ALPHA_KEY));
    assert!(!public_preview.to_string().contains(BETA_KEY));
    let result = add_both(&core, &file);
    let settings = core.call("settings.get", json!({})).unwrap();
    let exported = core.call("providers.export.template", json!({})).unwrap();
    let listed = core.call("providers.list", json!({})).unwrap();
    for public in [&public_preview, &result, &settings, &exported, &listed] {
        assert!(!public.to_string().contains(ALPHA_KEY));
        assert!(!public.to_string().contains(BETA_KEY));
    }
    assert_eq!(exported["schemaVersion"], 1);
    assert_eq!(exported["providers"].as_array().unwrap().len(), 2);
    assert!(exported["providers"].as_array().unwrap().iter().all(|item| item.get("apiKey").is_none()));
    raw["providers"][1]["models"] = json!([concat!("sk-", "public-fixture-token-", "01234567890123456789012345")]);
    write_source(&file, &raw);
    let error = core.call("providers.import.preview", json!({"path":file})).err().unwrap();
    assert!(!error.contains(concat!("sk-", "public-fixture-token-", "01234567890123456789012345")));
    assert!(!error.contains(ALPHA_KEY) && !error.contains(BETA_KEY));
    assert!(!marker.exists());
    assert_no_requests(&[&alpha, &beta]);
}

#[test]
fn provider_g1_import_changed_file_and_invalid_later_selection_save_no_earlier_row() {
    let (temp, core) = core();
    let alpha = site(); let beta = site();
    manual(&core, "old", &alpha.url);
    core.call("providers.secret.set", json!({"id":"old","value":"synthetic-original-key"})).unwrap();
    let before = core.stored_providers(); let secrets = secret_count(&core);
    let file = temp.path().join("providers.json");
    let mut raw = source(&alpha.url, &beta.url, true);
    write_source(&file, &raw);
    let old_preview = preview(&core, &file);
    raw["providers"][1]["name"] = json!("已变化的合成乙");
    write_source(&file, &raw);
    let changed = confirm(&core, &file, &old_preview, json!([{"candidateId":"candidate-0","action":"add"}]));
    assert!(changed.err().unwrap().contains("文件已变化"));
    let current = preview(&core, &file);
    let invalid = confirm(&core, &file, &current, json!([
        {"candidateId":"candidate-0","action":"add"},
        {"candidateId":"candidate-1","action":"update","expectedRevision":"nonexistent"},
    ]));
    assert!(invalid.is_err());
    assert_eq!(core.stored_providers(), before);
    assert_eq!(secret_count(&core), secrets);
    assert_eq!(core.provider_key("old").unwrap().as_deref(), Some("synthetic-original-key"));
    assert_no_requests(&[&alpha, &beta]);
}

#[test]
fn provider_g1_import_failed_settings_commit_removes_new_bindings_and_keeps_original_credential_and_test() {
    let (temp, core) = core();
    let alpha = site(); let beta = site();
    let file = temp.path().join("providers.json");
    let mut raw = source(&alpha.url, &beta.url, true);
    write_source(&file, &raw);
    let initial = preview(&core, &file);
    let saved = confirm(&core, &file, &initial, json!([{"candidateId":"candidate-0","action":"add"}])).unwrap();
    let local_id = saved["items"][0]["id"].as_str().unwrap().to_string();
    let prior_test = remember_default(&core, &local_id);
    let before = core.stored_providers(); let public_before = core.provider(&local_id).unwrap();
    let secrets = secret_count(&core);
    raw["providers"][0]["apiKey"] = json!("synthetic-staged-replacement-key");
    write_source(&file, &raw);
    let conflict = preview(&core, &file);
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER g1_import_fail_api_providers BEFORE UPDATE ON settings WHEN NEW.key='apiProviders' BEGIN SELECT RAISE(ABORT, 'synthetic import commit failure'); END;").unwrap();
    let failed = confirm(&core, &file, &conflict, json!([
        {"candidateId":"candidate-0","action":"update","expectedRevision":conflict["items"][0]["expectedRevision"]},
        {"candidateId":"candidate-1","action":"add"},
    ]));
    assert!(failed.is_err());
    assert_eq!(core.stored_providers(), before);
    assert_eq!(core.provider(&local_id).unwrap(), public_before);
    assert_eq!(core.provider(&local_id).unwrap()["lastTest"], prior_test);
    assert_eq!(core.provider_key(&local_id).unwrap().as_deref(), Some(ALPHA_KEY));
    assert_eq!(secret_count(&core), secrets, "rolled-back import cannot leave either staged binding behind");
    assert_no_requests(&[&alpha, &beta]);
}

#[test]
fn provider_g1_credential_rotation_clear_delete_and_recreate_change_revision_without_hashing_keys() {
    let (temp, core) = core();
    let alpha = site();
    let initial = manual(&core, "generation", &alpha.url);
    core.call("providers.secret.set", json!({"id":"generation","value":"synthetic-first-key"})).unwrap();
    let first = core.provider("generation").unwrap();
    assert_ne!(initial["revision"], first["revision"]);
    let public_fingerprint = crate::providers::configuration_fingerprint(&first);
    remember_default(&core, "generation");
    core.call("providers.secret.set", json!({"id":"generation","value":"synthetic-second-key"})).unwrap();
    let rotated = core.provider("generation").unwrap();
    assert_ne!(first["revision"], rotated["revision"]);
    assert_eq!(public_fingerprint, crate::providers::configuration_fingerprint(&rotated));
    assert!(rotated["lastTest"].is_null());
    remember_default(&core, "generation");
    core.call("providers.secret.clear", json!({"id":"generation"})).unwrap();
    let cleared = core.provider("generation").unwrap();
    assert_ne!(rotated["revision"], cleared["revision"]);
    assert!(cleared["lastTest"].is_null()); assert_eq!(cleared["hasKey"], false);
    core.call("providers.secret.set", json!({"id":"generation","value":"synthetic-third-key"})).unwrap();
    let deleted_revision = core.provider("generation").unwrap()["revision"].clone();
    remember_default(&core, "generation");
    core.call("providers.delete", json!({"id":"generation"})).unwrap();
    assert!(core.provider("generation").is_err());
    let recreated = manual(&core, "generation", &alpha.url);
    assert_ne!(recreated["revision"], deleted_revision);
    assert_eq!(recreated["hasKey"], false); assert!(recreated["lastTest"].is_null());
    assert!(core.provider_key("generation").unwrap().is_none());
    let revision = recreated["revision"].clone();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reopened.provider("generation").unwrap()["revision"], revision);
    assert_eq!(reopened.provider("generation").unwrap()["hasKey"], false);
    assert_no_requests(&[&alpha]);
}

#[test]
fn provider_g1_destination_or_protocol_changes_require_a_new_binding_without_using_old_key() {
    let (_temp, core) = core();
    let alpha = site(); let beta = site();
    manual(&core, "destination", &alpha.url);
    core.call("providers.secret.set", json!({"id":"destination","value":"synthetic-alpha-only-key"})).unwrap();
    remember_default(&core, "destination");
    let old_revision = core.provider("destination").unwrap()["revision"].clone();
    let moved = core.call("providers.save", json!({"id":"destination","type":"openai-compatible","name":"移动后的合成服务","baseUrl":beta.url,"models":["local-model"],"defaultModel":"local-model","capabilities":["chat"]})).unwrap();
    assert_ne!(moved["revision"], old_revision);
    assert_eq!(moved["hasKey"], false); assert!(moved["lastTest"].is_null());
    assert!(core.provider_key("destination").unwrap().is_none());
    core.call("providers.secret.set", json!({"id":"destination","value":"synthetic-beta-only-key"})).unwrap();
    let changed = core.call("providers.save", json!({"id":"destination","type":"anthropic-messages","authMode":"x-api-key","name":"不同协议的合成服务","baseUrl":beta.url,"models":["local-model"],"defaultModel":"local-model","capabilities":["chat"]})).unwrap();
    assert_eq!(changed["protocol"], "anthropic-messages");
    assert_eq!(changed["hasKey"], false); assert!(core.provider_key("destination").unwrap().is_none());
    assert_no_requests(&[&alpha, &beta]);
}
