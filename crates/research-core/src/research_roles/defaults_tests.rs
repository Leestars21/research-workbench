use super::*;
use crate::test_support::core;

fn rows(core: &Core) -> Vec<(String, String)> {
    let db = core.db.lock().unwrap();
    let mut stmt = db.prepare("SELECT key,value FROM settings ORDER BY key").unwrap();
    let result = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    result
}
fn runs(core: &Core) -> i64 {
    core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM discovery_runs", [], |r| r.get(0)).unwrap()
}
fn roles(core: &Core, archived: bool) -> Value {
    let response = core.call("research.roles.list", json!({"includeArchived":archived})).unwrap();
    assert_eq!(response["schedulesChanged"], false);
    assert_eq!(response["scheduledExecutionEnabled"], false);
    response["items"].clone()
}
fn exact_saved(visible: &Value, saved: &Value) {
    let mut item = visible.clone();
    let fingerprint = item.as_object_mut().unwrap().remove("configFingerprint").unwrap();
    assert_eq!(fingerprint, json!(crate::config_targets::config_fingerprint(saved)));
    assert_eq!(&item, saved);
}
#[test]
fn approved_generic_defaults_fresh_projection_and_extension_quota() {
    let defaults = crate::release_defaults::bundled().unwrap();
    let (_dir, core) = core();
    assert_eq!(core.secrets.backend(), "memory");
    let before = rows(&core);
    let run_count = runs(&core);
    let listed = roles(&core, false);
    let main = &listed[0];
    let extra = &listed[1];
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert_eq!(main["id"], defaults.profile["main_role"]["id"]);
    assert_eq!(extra["id"], defaults.extension["role"]["id"]);
    assert_eq!(main["name"], defaults.profile["main_role"]["name"]);
    assert_eq!(main["analysisFocus"], defaults.profile["main_role"]["analysis_focus"]);
    assert_eq!(extra["name"], defaults.extension["role"]["name"]);
    assert_eq!(extra["question"], defaults.extension["role"]["question"]);
    for role in listed.as_array().unwrap() {
        validate_role(role).unwrap();
        assert_eq!(role["sourceSchedule"]["registered"], false);
        assert_eq!(role["sourceSchedule"]["status"], "PAUSED");
        assert_eq!(role["sourceWorkspace"], "");
        assert_eq!(role["diaryPath"], "");
        assert_eq!(role["localResources"], json!([]));
    }
    for (projected, template) in [("minimumTargets","minimum_targets"),("maximumDisplay","maximum_display")] {
        assert_eq!(extra[projected], json!({"XA":defaults.extension[template]["A"],"XB":defaults.extension[template]["B"],"XC":defaults.extension[template]["C"]}));
    }
    let mut candidates = vec![json!({"roleGrade":"XA","screeningStatus":"included","noveltyVerified":true,"title":"synthetic","year":2025})];
    let selected = scoring::select(&mut candidates, extra);
    assert_eq!(selected["counts"]["XA"], 1);
    assert_eq!(selected["counts"]["XB"], 0);
    assert_eq!(selected["missing"][0]["grade"], "XB");
    assert_eq!(candidates[0]["selected"], true);
    let mut disabled = defaults;
    disabled.extension["enabled"] = json!(false);
    assert_eq!(bundled_roles_from_defaults(&disabled)[1]["enabled"], false);
    assert_eq!(rows(&core), before);
    assert_eq!(runs(&core), run_count);
}

#[test]
fn approved_generic_defaults_saved_overlays_reopen_and_disabled_preview_guard() {
    let (dir, core) = core();
    let listed = roles(&core, false);
    let mut disabled = listed[0].clone();
    disabled["enabled"] = json!(false);
    disabled["name"] = json!("Synthetic disabled");
    let result = core.call("research.roles.save", json!({"role":disabled,"expectedVersion":1})).unwrap();
    let mut disabled = result["role"].clone();
    disabled.as_object_mut().unwrap().remove("configFingerprint");
    let mut deleted = listed[1].clone();
    deleted.as_object_mut().unwrap().remove("configFingerprint");
    deleted["archived"] = json!(true);
    deleted["deleted"] = json!(true);
    deleted["enabled"] = json!(false);
    let mut custom = disabled.clone();
    custom["id"] = json!("synthetic-custom");
    custom["name"] = json!("Synthetic legacy custom");
    custom["legacyField"] = json!({"retained":true});
    custom.as_object_mut().unwrap().remove("enabled");
    let mut archived = custom.clone();
    archived["id"] = json!("synthetic-archived");
    archived["archived"] = json!(true);
    let saved = vec![disabled,deleted,custom,archived];
    core.put_setting(ROLE_SETTING, &json!({"items":saved})).unwrap();
    let before = rows(&core);
    let run_count = runs(&core);
    let visible = roles(&core,false);
    assert_eq!(visible.as_array().unwrap().len(),2);
    exact_saved(&visible[0],&saved[0]);
    exact_saved(&visible[1],&saved[2]);
    assert!(visible[1].get("enabled").is_none());
    let all = roles(&core,true);
    assert_eq!(all.as_array().unwrap().len(),4);
    for (actual,expected) in all.as_array().unwrap().iter().zip(saved.iter()) { exact_saved(actual,expected); }
    for index in [0, 1, 3] {
        let id = saved[index]["id"].as_str().unwrap();
        assert!(all.as_array().unwrap().iter().any(|role| role["id"] == id));
        assert!(core.call("research.roles.run.preview",json!({"roleId":id})).is_err());
    }
    assert_eq!(rows(&core),before);
    assert_eq!(runs(&core),run_count);
    drop(core);
    let reopened = Core::open(dir.path()).unwrap();
    assert_eq!(roles(&reopened,true),all);
    assert_eq!(rows(&reopened),before);
    assert_eq!(runs(&reopened),run_count);
    let (_fresh, fresh_core) = crate::test_support::core();
    assert_eq!(roles(&fresh_core,true).as_array().unwrap().len(),2);
}

#[test]
fn approved_generic_defaults_explicit_import_retains_legacy_semantics_and_input_bytes() {
    let (_dir, core) = core();
    let data = crate::release_defaults::bundled().unwrap();
    let source = tempfile::tempdir().unwrap();
    let config = source.path().join("data/config");
    fs::create_dir_all(&config).unwrap();
    let mut extension = data.extension;
    // Test explicit imports separately from bundled normalization.
    extension["minimum_targets"] = json!({"XA":1,"XB":1,"XC":0});
    extension["maximum_display"] = json!({"XA":2,"XB":1,"XC":1});
    extension["enabled"] = json!(false);
    let values = [data.profile,data.groups,data.journals,extension];
    let raw: Vec<Vec<u8>> = values.iter().map(|v|serde_json::to_vec(v).unwrap()).collect();
    for (name,bytes) in SOURCE_FILES.iter().zip(raw.iter()) {fs::write(config.join(name),bytes).unwrap();}
    let run_count = runs(&core);
    let imported = core.call("research.roles.import",json!({"path":source.path()})).unwrap();
    let expected = roles_from_source(&values[0], &values[1], &values[2], &values[3], &imported["origin"]);
    let items = imported["items"].as_array().unwrap();
    assert_eq!(items.len(),2);
    for (actual,old) in items.iter().zip(expected.iter()) {
        for key in ["name","question","analysisFocus","minimumTargets","maximumDisplay"] {
            assert_eq!(actual[key],old[key]);
        }
    }
    assert!(items[0].get("enabled").is_none());
    assert_eq!(items[1]["enabled"], false);
    assert_eq!(items[1]["minimumTargets"], json!({"XA":1,"XB":1,"XC":0}));
    assert_eq!(items[1]["maximumDisplay"], json!({"XA":2,"XB":1,"XC":1}));
    assert_eq!(imported["sourceWorkspaceModified"],false);
    assert_eq!(imported["schedulesChanged"],false);
    for (name,bytes) in SOURCE_FILES.iter().zip(raw.iter()) {assert_eq!(&fs::read(config.join(name)).unwrap(),bytes);}
    assert_eq!(runs(&core),run_count);
}

#[test]
fn imported_role_mapping_respects_configured_values_mixed_quota_aliases_and_safe_missing_fields() {
    let data = crate::release_defaults::bundled().unwrap();
    let mut profile = data.profile.clone();
    let mut extension = data.extension.clone();
    let origin = json!({"kind":"synthetic-explicit-source"});
    profile["main_role"]["analysis_focus"] = json!("Synthetic explicit main analysis focus");
    extension["role"]["question"] = json!("Synthetic explicit extension question");
    extension["enabled"] = json!(false);
    extension["minimum_targets"] = json!({"A":3,"XA":0,"B":2,"XC":1});
    extension["maximum_display"] = json!({"A":4,"XA":2,"XB":3,"B":1,"C":1});
    let projected = roles_from_source(&profile,&data.groups,&data.journals,&extension,&origin);
    assert_eq!(projected[0]["analysisFocus"], profile["main_role"]["analysis_focus"]);
    assert_eq!(projected[1]["question"], extension["role"]["question"]);
    assert_eq!(projected[1]["enabled"], false);
    assert_eq!(projected[1]["minimumTargets"], json!({"XA":0,"XB":2,"XC":1}));
    assert_eq!(projected[1]["maximumDisplay"], json!({"XA":2,"XB":3,"XC":1}));
    for role in &projected { validate_role(role).unwrap(); }
    let mut rows = vec![
        json!({"roleGrade":"XA","screeningStatus":"included","noveltyVerified":true,"title":"synthetic XA","year":2025}),
        json!({"roleGrade":"XB","screeningStatus":"included","noveltyVerified":true,"title":"synthetic XB","year":2025})
    ];
    let quota = scoring::select(&mut rows,&projected[1]);
    assert_eq!(quota["counts"]["XA"],1);
    assert_eq!(quota["counts"]["XB"],1);
    assert_eq!(quota["missing"][0]["grade"],"XB");
    profile["main_role"].as_object_mut().unwrap().remove("analysis_focus");
    extension["role"].as_object_mut().unwrap().remove("question");
    extension.as_object_mut().unwrap().remove("enabled");
    extension.as_object_mut().unwrap().remove("minimum_targets");
    extension.as_object_mut().unwrap().remove("maximum_display");
    let fallback = roles_from_source(&profile,&data.groups,&data.journals,&extension,&origin);
    assert_eq!(fallback[0]["analysisFocus"],data.profile["main_role"]["analysis_focus"]);
    assert_eq!(fallback[1]["question"],data.extension["role"]["question"]);
    assert_eq!(fallback[1]["enabled"],false);
    assert_eq!(fallback[1]["minimumTargets"],json!({"XA":data.extension["minimum_targets"]["A"],"XB":data.extension["minimum_targets"]["B"],"XC":data.extension["minimum_targets"]["C"]}));
    assert_eq!(fallback[1]["maximumDisplay"],json!({"XA":data.extension["maximum_display"]["A"],"XB":data.extension["maximum_display"]["B"],"XC":data.extension["maximum_display"]["C"]}));
    for role in &fallback { validate_role(role).unwrap(); }
}
