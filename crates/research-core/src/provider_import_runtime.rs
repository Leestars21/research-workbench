use crate::{id, text, Core, CoreResult};
use serde_json::{json, Value};
use std::path::Path;

fn comparable(provider: &Value) -> Value {
    let mut value = json!({});
    for key in ["type", "name", "baseUrl", "models", "defaultModel", "modelAliases", "authMode", "capabilities"] {
        value[key] = provider[key].clone();
    }
    value
}
fn merged_configuration(candidate: &crate::provider_import::ImportCandidate, existing: &Option<Value>, format: &str) -> CoreResult<Value> {
    let mut configuration=existing.clone().unwrap_or(json!({}));
    for (key,value) in candidate.configuration.as_object().into_iter().flatten() {
        if existing.is_some() && format == "claude-settings-env-subset" {
            if key == "defaultModel" && !candidate.explicit_default_model { continue; }
            if key == "models" {
                let mut models = configuration[key].as_array().cloned().unwrap_or_default();
                for model in value.as_array().into_iter().flatten() {
                    if !models.contains(model) { models.push(model.clone()); }
                }
                if models.len() > 50 { return Err("合并后的模型列表超过 50 项，请先明确整理原模型；未截断或保存。".into()); }
                configuration[key] = json!(models);
                continue;
            }
            if key == "modelAliases" {
                let mut aliases = configuration[key].as_object().cloned().unwrap_or_default();
                for (role, model) in value.as_object().into_iter().flatten() { aliases.insert(role.clone(), model.clone()); }
                configuration[key] = json!(aliases);
                continue;
            }
        }
        if existing.is_some() && format=="claude-settings-env-subset" &&
            (key=="name" || key=="authMode" && candidate.credential.is_none() ||
                matches!(key.as_str(),"baseUrl"|"defaultModel") && value.as_str()==Some("") ||
                key=="models" && value.as_array().is_some_and(Vec::is_empty) || key=="modelAliases" && value.as_object().is_some_and(serde_json::Map::is_empty)) { continue; }
        configuration[key]=value.clone();
    }
    Ok(configuration)
}

impl Core {
    fn import_existing(&self, format: &str, external_id: &str) -> Option<Value> {
        self.stored_providers().into_iter().find(|item| text(item, "importFormat") == format && text(item, "externalId") == external_id)
            .and_then(|item| self.provider(text(&item, "id")).ok())
    }

    pub(crate) fn provider_import_preview(&self, args: &Value) -> CoreResult<Value> {
        let path = text(args, "path");
        let parsed = crate::provider_import::read_import(Path::new(path))?;
        let mut items = Vec::new();
        for (index, candidate) in parsed.candidates.iter().enumerate() {
            let existing = self.import_existing(&parsed.format, &candidate.external_id);
            let local_id = existing.as_ref().map(|item| text(item, "id").to_string()).unwrap_or_else(|| id("import"));
            let mut configuration = merged_configuration(candidate,&existing,&parsed.format)?;
            configuration["id"] = json!(local_id);
            let prepared = self.prepare_provider(&configuration)?;
            let same = existing.as_ref().is_some_and(|item| comparable(item) == comparable(&prepared));
            let same_key = candidate.credential.as_ref().map(|key| self.provider_key(&local_id).ok().flatten().as_ref() == Some(key)).unwrap_or(true);
            let status = if existing.is_none() { "add" } else if same && same_key { "duplicate" } else { "conflict" };
            let current_binding=existing.as_ref().is_some_and(|item|self.same_provider_destination(item,&prepared) && item["hasKey"]==true);
            let has_key = candidate.credential.is_some() || current_binding;
            let mut missing = Vec::new();
            if !has_key { missing.push("凭据"); }
            if text(&prepared, "defaultModel").is_empty() { missing.push("模型"); }
            if text(&prepared, "baseUrl").is_empty() { missing.push("API地址"); }
            items.push(json!({"candidateId":format!("candidate-{index}"),"externalId":candidate.external_id,
                "name":prepared["name"],"protocol":crate::providers::protocol(&prepared),"baseUrl":prepared["baseUrl"],
                "models":prepared["models"],"authMode":prepared["authMode"],"status":status,"missing":missing,
                "hasImportedCredential":candidate.credential.is_some(),"hasCurrentCredential":current_binding,"existingId":existing.as_ref().map(|item| item["id"].clone()),
                "existingBaseUrl":existing.as_ref().map(|item|item["baseUrl"].clone()),"existingProtocol":existing.as_ref().map(|item|crate::providers::protocol(item)),
                "expectedRevision":existing.as_ref().map(|item| item["revision"].clone())}));
        }
        Ok(json!({"path":path,"fingerprint":parsed.fingerprint,"format":parsed.format,"items":items,"warnings":parsed.warnings,
            "compatibility":"Workbench v1 / 已验证 Claude settings env 子集；未验证 CC Switch 整库格式","networkRequests":0}))
    }

    pub(crate) fn provider_import_confirm(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true { return Err("请先检查脱敏预览并确认所选供应商。".into()); }
        let parsed = crate::provider_import::read_import(Path::new(text(args, "path")))?;
        if text(args, "fingerprint") != parsed.fingerprint { return Err("导入文件已变化，请重新预览；原配置保持。".into()); }
        let selections = args["selections"].as_array().ok_or("请选择要保存的供应商。")?;
        if selections.len() > parsed.candidates.len() { return Err("导入选择无效。".into()); }
        let _lock = self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
        let mut stored = self.stored_providers();
        let mut prepared = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut skipped = 0;
        // Validate every selected row before changing either settings or credentials.
        for selection in selections {
            let candidate_id = text(selection, "candidateId");
            if !seen.insert(candidate_id) { return Err("同一导入项不能重复保存。".into()); }
            let index = candidate_id.strip_prefix("candidate-").and_then(|value| value.parse::<usize>().ok()).ok_or("导入选择无效。")?;
            let candidate = parsed.candidates.get(index).ok_or("导入选择无效。")?;
            let action = text(selection, "action");
            if action == "skip" { skipped += 1; continue; }
            let existing = self.import_existing(&parsed.format, &candidate.external_id);
            match (action, &existing) {
                ("add", None) => {},
                ("update", Some(item)) if selection["expectedRevision"] == item["revision"] => {},
                ("update", Some(_)) => return Err("本地供应商已变化，请重新预览后确认冲突。".into()),
                _ => return Err("导入项的新增或更新状态已变化，请重新预览。".into()),
            }
            let local_id = existing.as_ref().map(|item| text(item, "id").to_string()).unwrap_or_else(|| id("import"));
            let mut configuration = merged_configuration(candidate,&existing,&parsed.format)?;
            configuration["id"] = json!(local_id);
            let mut record = self.prepare_provider(&configuration)?;
            record["importFormat"] = json!(parsed.format);
            record["externalId"] = json!(candidate.external_id);
            record["revision"] = json!(id("provider-generation"));
            let keep = existing.as_ref().is_some_and(|item| self.same_provider_destination(item, &record));
            record["credentialRef"] = if keep { existing.as_ref().unwrap().get("credentialRef").cloned().unwrap_or(json!(format!("provider:{local_id}"))) } else { json!("") };
            prepared.push((record, candidate.credential.clone()));
        }
        let mut staged_references: Vec<String> = Vec::new();
        for (record, credential) in &mut prepared {
            if let Some(credential) = credential {
                let reference = id("provider-binding");
                if let Err(error) = self.secrets.set(&reference, credential) {
                    for staged in &staged_references { let _ = self.secrets.delete(staged); }
                    return Err(format!("导入凭据保存失败，本次配置未保存：{error}"));
                }
                record["credentialRef"] = json!(reference);
                staged_references.push(reference);
            }
            stored.retain(|item| item["id"] != record["id"]);
            stored.push(record.clone());
        }
        if let Err(error) = self.put_setting("apiProviders", &json!(stored)) {
            for staged in &staged_references { let _ = self.secrets.delete(staged); }
            return Err(format!("导入未保存，原配置与凭据保持：{error}"));
        }
        for (record, _) in &prepared { self.remember_provider_test(text(record, "id"), None); }
        Ok(json!({"saved":prepared.len(),"skipped":skipped,"items":prepared.iter().filter_map(|(record,_)| self.provider(text(record,"id")).ok()).collect::<Vec<_>>(),"networkRequests":0}))
    }
}
