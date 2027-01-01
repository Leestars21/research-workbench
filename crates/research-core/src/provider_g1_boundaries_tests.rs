use crate::test_support::core;
use serde_json::{json, Value};

fn import(core:&crate::Core,path:&std::path::Path,raw:Value,action:&str)->Value {
    std::fs::write(path,raw.to_string()).unwrap();
    let preview=core.call("providers.import.preview",json!({"path":path})).unwrap();
    core.call("providers.import.confirm",json!({"path":path,"fingerprint":preview["fingerprint"],"confirmed":true,
        "selections":[{"candidateId":"candidate-0","action":action,"expectedRevision":preview["items"][0]["expectedRevision"]}]})).unwrap()
}

#[test]
fn provider_g1_role_only_env_preserves_main_model_other_aliases_and_saved_models() {
    let (temp, core) = core();
    let path = temp.path().join("roles.json");
    let first = import(&core, &path, json!({"env":{
        "ANTHROPIC_BASE_URL":"http://127.0.0.1:1/v1", "ANTHROPIC_MODEL":"main",
        "ANTHROPIC_AUTH_TOKEN":"synthetic-role-binding", "ANTHROPIC_DEFAULT_OPUS_MODEL":"deep",
        "ANTHROPIC_DEFAULT_SONNET_MODEL":"read", "ANTHROPIC_DEFAULT_HAIKU_MODEL":"fast"
    }}), "add");
    let provider_id = first["items"][0]["id"].as_str().unwrap();
    let second = import(&core, &path, json!({"env":{"ANTHROPIC_DEFAULT_SONNET_MODEL":"new-read"}}), "update");
    let item = &second["items"][0];
    assert_eq!(item["id"], provider_id);
    assert_eq!(item["defaultModel"], "main");
    assert_eq!(item["models"], json!(["main", "deep", "read", "fast", "new-read"]));
    assert_eq!(item["modelAliases"], json!({"opus":"deep", "sonnet":"new-read", "haiku":"fast"}));
    assert_eq!(item["authMode"], "bearer");
    assert_eq!(core.provider_key(provider_id).unwrap().as_deref(), Some("synthetic-role-binding"));
    std::fs::write(&path, json!({"env":{"ANTHROPIC_DEFAULT_HAIKU_MODEL":"new-read"}}).to_string()).unwrap();
    let preview = core.call("providers.import.preview", json!({"path":path})).unwrap();
    assert_eq!(preview["items"][0]["status"], "conflict", "a changed role alias is not a duplicate even if the model list is unchanged");
}

#[test]
fn provider_g1_partial_env_does_not_clear_existing_fields_or_change_authentication() {
    let (temp,core)=core();let path=temp.path().join("env.json");
    let first=import(&core,&path,json!({"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:1/v1","ANTHROPIC_MODEL":"first","ANTHROPIC_AUTH_TOKEN":"synthetic-env-binding"}}),"add");
    let id=first["items"][0]["id"].as_str().unwrap();let mut named=core.provider(id).unwrap();named["name"]=json!("原有别名");core.call("providers.save",named).unwrap();
    let second=import(&core,&path,json!({"env":{"ANTHROPIC_MODEL":"second"}}),"update");
    assert_eq!(second["items"][0]["baseUrl"],"http://127.0.0.1:1/v1");assert_eq!(second["items"][0]["authMode"],"bearer");assert_eq!(second["items"][0]["name"],"原有别名");assert_eq!(core.provider_key(id).unwrap().as_deref(),Some("synthetic-env-binding"));
    let third=import(&core,&path,json!({"env":{"ANTHROPIC_AUTH_TOKEN":"synthetic-env-replacement"}}),"update");
    assert_eq!(third["items"][0]["models"],second["items"][0]["models"]);assert_eq!(third["items"][0]["defaultModel"],"second");assert_eq!(third["items"][0]["baseUrl"],second["items"][0]["baseUrl"]);
}

#[test]
fn provider_g1_revision_refuses_stale_diagnostic_even_if_cache_clear_fails() {
    let (_temp,core)=core();core.call("providers.save",json!({"id":"cache","type":"openai-compatible","name":"合成缓存","baseUrl":"http://127.0.0.1:1/v1","defaultModel":"m","capabilities":["chat"]})).unwrap();
    core.call("providers.secret.set",json!({"id":"cache","value":"synthetic-old-cache-binding"})).unwrap();let old=core.provider("cache").unwrap();
    core.remember_provider_test("cache",Some(json!({"status":"ok","revision":old["revision"],"testedAt":crate::now()})));
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER g1_cache_clear_fail BEFORE UPDATE ON settings WHEN NEW.key='diagnosticsProviderTests' BEGIN SELECT RAISE(ABORT,'synthetic clear failure'); END;").unwrap();
    core.call("providers.secret.set",json!({"id":"cache","value":"synthetic-new-cache-binding"})).unwrap();
    assert_eq!(core.get_setting("diagnosticsProviderTests").unwrap().unwrap()["cache"]["revision"],old["revision"]);assert!(core.provider("cache").unwrap()["lastTest"].is_null());
    for key in ["apiProviders","providerTargetTests","providerProbeBatches","diagnosticsProviderTests","providerModelCapabilities:cache"]{assert!(core.call("settings.set",json!({"key":key,"value":[]})).is_err());}
}

#[test]
fn provider_g1_builtin_defaults_preserve_bindings_until_reset_and_never_reuse_legacy_generation() {
    let (_temp,core)=core();core.secrets.set("provider:youdao","synthetic-legacy-binding").unwrap();assert_eq!(core.provider("youdao").unwrap()["hasKey"],true);
    core.call("providers.save",json!({"id":"youdao","name":"有道本地别名","appId":"synthetic-app"})).unwrap();assert_eq!(core.provider_key("youdao").unwrap().as_deref(),Some("synthetic-legacy-binding"));
    core.call("providers.delete",json!({"id":"youdao"})).unwrap();let reset=core.provider("youdao").unwrap();assert_eq!(reset["hasKey"],false);assert_ne!(reset["revision"],"legacy");assert_eq!(reset["name"],"有道智云");
    core.remember_provider_test("youdao",Some(json!({"status":"ok","testedAt":crate::now()})));assert!(core.provider("youdao").unwrap()["lastTest"].is_null());
}

#[test]
fn provider_g1_old_default_test_and_discovery_refuse_late_success_after_rotation() {
    for operation in ["providers.test","providers.models"] {
        let (_temp,core)=core();let (arrived_tx,arrived_rx)=std::sync::mpsc::channel();let (release_tx,release_rx)=std::sync::mpsc::channel();
        let service=crate::test_support::serve(move |_| {arrived_tx.send(()).unwrap();release_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            (200,if operation=="providers.models" {json!({"data":[{"id":"m"}]}).to_string()} else {json!({"choices":[{"finish_reason":"stop","message":{"content":"synthetic ready"}}]}).to_string()})});
        core.call("providers.save",json!({"id":"late","type":"openai-compatible","name":"合成迟回执","baseUrl":service.url,"defaultModel":"m","capabilities":["chat"]})).unwrap();
        core.call("providers.secret.set",json!({"id":"late","value":"synthetic-old-binding"})).unwrap();
        std::thread::scope(|scope|{let worker=scope.spawn(||core.call(operation,json!({"id":"late"})));arrived_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            core.call("providers.secret.set",json!({"id":"late","value":"synthetic-new-binding"})).unwrap();release_tx.send(()).unwrap();
            let late=worker.join().unwrap();if operation=="providers.models" {assert!(late.is_err());}else{assert_eq!(late.unwrap()["status"],"superseded");}
        });assert!(core.provider("late").unwrap()["lastTest"].is_null());assert!(core.get_setting("providerModelCapabilities:late").unwrap().unwrap().is_null());assert_eq!(service.seen.lock().unwrap().len(),1);
    }
}
