//! Local, bounded provider-file recognition for G1. Parsing never executes commands,
//! follows environment variables, discovers remote models or returns a key to the UI.
//! The raw-file fingerprint binds a preview to its input; it is not a credential revision.

use crate::{hash, CoreResult};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, io::Read, path::Path};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_CANDIDATES: usize = 50;
const MAX_MODELS: usize = 50;

// Deliberately no Debug/Serialize: callers must project public fields explicitly.
pub(crate) struct ImportFile {
    pub(crate) fingerprint: String,
    pub(crate) format: String,
    pub(crate) candidates: Vec<ImportCandidate>,
    pub(crate) warnings: Vec<String>,
}

pub(crate) struct ImportCandidate {
    pub(crate) external_id: String,
    pub(crate) configuration: Value,
    pub(crate) credential: Option<String>,
    pub(crate) explicit_default_model: bool,
}

pub(crate) fn template() -> Value {
    json!({"schemaVersion":1,"providers":[
        {"id":"alpha","name":"示例甲","protocol":"anthropic-messages","baseUrl":"https://alpha.invalid/v1","models":["alpha-read","alpha-fast"]},
        {"id":"beta","name":"示例乙","protocol":"openai-chat-completions","baseUrl":"https://beta.invalid/v1","models":["beta-read","beta-fast"]},
    ]})
}

pub(crate) fn read_import(path: &Path) -> CoreResult<ImportFile> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| "无法读取导入文件，请检查所选文件是否可访问。".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("导入仅支持直接选择的普通 JSON 文件，不读取目录或文件链接。".into());
    }
    if metadata.len() > MAX_BYTES {
        return Err("导入文件超过 1 MiB 上限，未截断读取。".into());
    }
    let file = fs::File::open(path).map_err(|_| "无法打开所选导入文件。".to_string())?;
    if !file.metadata().map_err(|_| "无法核对导入文件。".to_string())?.is_file() {
        return Err("导入来源已变化，请重新选择普通 JSON 文件。".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|_| "读取导入文件失败，未保存配置。".to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("导入文件超过 1 MiB 上限，未截断导入。".into());
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "导入文件不是 UTF-8，请使用 UTF-8 JSON 模板。".to_string())?;
    let raw: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "导入文件不是有效 JSON，未显示原文或敏感字段。".to_string())?;
    let mut parsed = parse_import(&raw)?;
    parsed.fingerprint = hash(&bytes);
    Ok(parsed)
}

fn parse_import(raw: &Value) -> CoreResult<ImportFile> {
    if !raw.is_object() {
        return Err(unsupported_format());
    }
    if raw.get("schemaVersion").is_some() {
        return workbench(raw);
    }
    if raw.get("env").is_some() {
        return claude_env(raw);
    }
    Err(unsupported_format())
}

fn unsupported_format() -> String {
    "无法识别导入格式。仅支持 Workbench schemaVersion:1 模板和 Claude settings 顶层 env 已验子集；CC Switch 整库格式尚无对应版本样本，未解析。".into()
}

fn interpolated(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    if chars.windows(2).any(|pair| pair[0] == '$' &&
        (pair[1] == '{' || pair[1] == '(' || pair[1] == '_' || pair[1].is_ascii_alphabetic())) {
        return true;
    }
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        rest = &rest[start + 1..];
        if let Some(end) = rest.find('%') {
            let name = &rest[..end];
            if !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
                return true;
            }
        }
    }
    false
}

fn secret_like(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with("sk-") || lower.starts_with("bearer ") || lower.starts_with("deepl-auth-key ")
}

fn public_string(raw: &Value, key: &str, limit: usize, required: bool) -> CoreResult<String> {
    let value = match raw.get(key) {
        None | Some(Value::Null) if !required => return Ok(String::new()),
        Some(Value::String(value)) => value.trim(),
        _ => return Err("导入配置的公开字段类型无效，请使用模板中的文本字段。".into()),
    };
    if (required && value.is_empty()) || value.chars().count() > limit ||
        value.chars().any(char::is_control) || interpolated(value) {
        return Err("导入配置的公开文本为空、过长或含控制字符/环境插值，未保存。".into());
    }
    if secret_like(value) {
        return Err("公开配置字段疑似含密钥；密钥只能放在指定凭据字段，未显示原值。".into());
    }
    Ok(value.to_string())
}

fn credential(raw: &Value, key: &str) -> CoreResult<Option<String>> {
    let value = match raw.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(value)) => value.trim(),
        _ => return Err("导入凭据字段须为文本，未显示原值。".into()),
    };
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 2048 || value.chars().any(char::is_control) || interpolated(value) {
        return Err("导入凭据过长或含控制字符/环境插值，未解析其内容。".into());
    }
    Ok(Some(value.to_string()))
}

fn credential_parameter(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace(['_', '-'], "");
    ["key", "token", "secret", "password", "signature", "auth"]
        .iter().any(|word| key.contains(word))
}

fn endpoint(raw: &Value, key: &str, required: bool) -> CoreResult<String> {
    let value = public_string(raw, key, 2048, required)?;
    if value.is_empty() {
        return Ok(value);
    }
    let mut parsed = url::Url::parse(&value)
        .map_err(|_| "导入的 API 地址格式无效，未显示原值。".to_string())?;
    let loopback = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"));
    if parsed.host_str().is_none() || !(parsed.scheme() == "https" || parsed.scheme() == "http" && loopback) {
        return Err("导入 API 地址须为 HTTPS；只有本机服务允许 HTTP。".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() ||
        parsed.query_pairs().any(|(key, value)| credential_parameter(&key) || secret_like(&value) || interpolated(&value)) {
        return Err("导入 API 地址含身份、密钥参数、环境插值或片段，未显示原值。".into());
    }
    let path = parsed.path().trim_end_matches('/').to_string();
    parsed.set_path(&path);
    Ok(parsed.to_string())
}

fn models(raw: &Value) -> CoreResult<Vec<String>> {
    let values = raw.get("models").and_then(Value::as_array)
        .ok_or_else(|| "Workbench v1 的 models 须为文本数组；无发现接口时可稍后手填。".to_string())?;
    if values.len() > MAX_MODELS {
        return Err("单个供应商的导入模型列表超过 50 项，未截断导入。".into());
    }
    let mut models = Vec::new();
    for value in values {
        let holder = json!({"model":value});
        let model = public_string(&holder, "model", 120, true)?;
        if model.len() > 120 {
            return Err("导入模型名称超过接口支持的 120 字节上限。".into());
        }
        if !models.contains(&model) {
            models.push(model);
        }
    }
    Ok(models)
}

fn workbench(raw: &Value) -> CoreResult<ImportFile> {
    if raw["schemaVersion"].as_u64() != Some(1) {
        return Err("Workbench 导入版本不支持；请使用 schemaVersion:1 无密钥模板。".into());
    }
    let entries = raw.get("providers").and_then(Value::as_array)
        .ok_or_else(|| "Workbench v1 缺少 providers 数组，未猜测其他配置结构。".to_string())?;
    if entries.is_empty() || entries.len() > MAX_CANDIDATES {
        return Err("Workbench v1 须包含 1～50 个供应商，未截断导入。".into());
    }
    let mut candidates = Vec::new();
    let mut external_ids = HashSet::new();
    let mut ignored = false;
    for entry in entries {
        if !entry.is_object() {
            return Err("供应商条目须为对象，未保存配置。".into());
        }
        let external_id = public_string(entry, "id", 120, true)?;
        if !external_ids.insert(external_id.clone()) {
            return Err("同一导入文件存在重复外部 ID，请先拆分或修正条目。".into());
        }
        let name = public_string(entry, "name", 200, true)?;
        let protocol = public_string(entry, "protocol", 60, true)?;
        if !matches!(protocol.as_str(), "openai-chat-completions" | "anthropic-messages") {
            return Err("导入协议未适配；仅支持 OpenAI Chat Completions 与 Anthropic Messages，Responses 需独立适配。".into());
        }
        let base_url = endpoint(entry, "baseUrl", true)?;
        let models = models(entry)?;
        let requested_default = public_string(entry, "defaultModel", 120, false)?;
        let default_model = if requested_default.is_empty() { models.first().cloned().unwrap_or_default() } else { requested_default };
        if default_model.len() > 120 || !default_model.is_empty() && !models.contains(&default_model) {
            return Err("导入默认模型须属于本条模型列表，且不超过 120 字节。".into());
        }
        let auth_mode = public_string(entry, "authMode", 40, false)?;
        let auth_mode = if auth_mode.is_empty() {
            if protocol == "anthropic-messages" { "x-api-key" } else { "bearer" }
        } else {
            auth_mode.as_str()
        };
        if !matches!(auth_mode, "bearer" | "x-api-key") || protocol == "openai-chat-completions" && auth_mode != "bearer" {
            return Err("导入鉴权方式未支持或与协议不一致，未自动更换鉴权头。".into());
        }
        let credential = credential(entry, "apiKey")?;
        ignored |= entry.as_object().is_some_and(|object| object.keys().any(|key| ![
            "id", "name", "protocol", "baseUrl", "models", "defaultModel", "apiKey", "authMode",
        ].contains(&key.as_str())));
        candidates.push(ImportCandidate { external_id, configuration: json!({
            "type":if protocol == "anthropic-messages" { "anthropic-messages" } else { "openai-compatible" }, "name":name, "protocol":protocol,
            "baseUrl":base_url, "models":models, "defaultModel":default_model,
            "authMode":auth_mode, "capabilities":["chat"],
        }), credential, explicit_default_model: true });
    }
    ignored |= raw.as_object().is_some_and(|object| object.keys().any(|key| !["schemaVersion", "providers"].contains(&key.as_str())));
    let warnings = if ignored { vec!["已忽略模板范围外的字段；命令、脚本、hooks 和其他账号配置均不执行、不导入。".into()] } else { Vec::new() };
    Ok(ImportFile { fingerprint:String::new(), format:"workbench-v1".into(), candidates, warnings })
}

fn claude_env(raw: &Value) -> CoreResult<ImportFile> {
    let env = raw.get("env").and_then(Value::as_object)
        .ok_or_else(|| "Claude settings 的顶层 env 须为对象；未读取其他账号或嵌套配置。".to_string())?;
    const KEYS: [&str; 7] = [
        "ANTHROPIC_BASE_URL", "ANTHROPIC_MODEL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY",
        "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    ];
    if !env.keys().any(|key| KEYS.contains(&key.as_str())) {
        return Err("Claude env 中没有已支持的 Anthropic 地址、模型或鉴权字段；未猜测其他格式。".into());
    }
    let env = Value::Object(env.clone());
    let token = credential(&env, "ANTHROPIC_AUTH_TOKEN")?;
    let api_key = credential(&env, "ANTHROPIC_API_KEY")?;
    if token.is_some() && api_key.is_some() {
        return Err("Claude env 同时给出 AUTH_TOKEN 与 API_KEY，鉴权存在冲突；请选择一种后重新导入，未显示凭据。".into());
    }
    let auth_mode = if token.is_some() { "bearer" } else { "x-api-key" };
    let base_url = endpoint(&env, "ANTHROPIC_BASE_URL", false)?;
    let default_model = public_string(&env, "ANTHROPIC_MODEL", 120, false)?;
    let mut models = Vec::new();
    if !default_model.is_empty() {
        if default_model.len() > 120 { return Err("Claude env 模型名称超过 120 字节。".into()); }
        models.push(default_model.clone());
    }
    let mut aliases = serde_json::Map::new();
    for (role, key) in [
        ("opus", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
        ("sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
        ("haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
    ] {
        let model = public_string(&env, key, 120, false)?;
        if model.is_empty() { continue; }
        if model.len() > 120 { return Err("Claude env 角色模型名称超过 120 字节。".into()); }
        aliases.insert(role.into(), json!(model));
        if !models.contains(&model) { models.push(model); }
    }
    let explicit_default_model = !default_model.is_empty();
    let default_model = if default_model.is_empty() { models.first().cloned().unwrap_or_default() } else { default_model };
    let mut warnings = vec!["仅识别 Claude settings 顶层 env 已验子集；单个 settings 文件不代表 CC Switch 全部供应商，也不声明其整库版本兼容。".into()];
    if base_url.is_empty() { warnings.push("此配置未提供 API 地址；保存前须手动补齐，未猜测接收端点。".into()); }
    if models.is_empty() { warnings.push("此配置未提供模型名；可手动填写，导入不会发起模型发现。".into()); }
    if token.is_none() && api_key.is_none() { warnings.push("此配置缺少凭据；需要在本机明确绑定后才能测试。".into()); }
    if raw.as_object().is_some_and(|object| object.keys().any(|key| key != "env")) ||
        env.as_object().is_some_and(|object| object.keys().any(|key| !KEYS.contains(&key.as_str()))) {
        warnings.push("已忽略 env 子集之外的字段；命令、脚本、hooks 和其他账号配置均不执行、不导入。".into());
    }
    Ok(ImportFile { fingerprint:String::new(), format:"claude-settings-env-subset".into(), candidates:vec![ImportCandidate {
        external_id:"claude-settings-env".into(), configuration:json!({
            "type":"anthropic-messages", "name":"Claude settings（env 子集）", "protocol":"anthropic-messages",
            "baseUrl":base_url, "models":models, "defaultModel":default_model,
            "authMode":auth_mode, "modelAliases":aliases, "capabilities":["chat"],
        }), credential:token.or(api_key), explicit_default_model,
    }], warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_value(raw: &Value) -> ImportFile {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("providers.json");
        fs::write(&file, raw.to_string()).unwrap();
        read_import(&file).unwrap()
    }

    #[test]
    fn workbench_template_keeps_external_ids_and_all_models_without_credentials() {
        let result = read_value(&template());
        assert_eq!(result.format, "workbench-v1");
        assert_eq!(result.candidates.len(), 2);
        assert_eq!(result.candidates[0].external_id, "alpha");
        assert_eq!(result.candidates[1].configuration["models"], json!(["beta-read","beta-fast"]));
        assert_eq!(result.candidates[0].configuration["type"], "anthropic-messages");
        assert_eq!(result.candidates[0].configuration["defaultModel"], "alpha-read");
        assert_eq!(result.candidates[1].configuration["type"], "openai-compatible");
        assert!(result.candidates.iter().all(|candidate| candidate.credential.is_none()));
        assert!(result.candidates.iter().all(|candidate| candidate.configuration.get("id").is_none()));
        assert_eq!(result.fingerprint.len(), 64);
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn credential_is_retained_only_in_the_private_candidate_and_protocol_is_explicit() {
        let mut raw = template();
        raw["providers"][0]["apiKey"] = json!("synthetic-import-key");
        raw["providers"][0]["authMode"] = json!("bearer");
        let result = read_value(&raw);
        assert_eq!(result.candidates[0].credential.as_deref(), Some("synthetic-import-key"));
        assert_eq!(result.candidates[0].configuration["authMode"], "bearer");
        assert!(!result.candidates[0].configuration.to_string().contains("synthetic-import-key"));
        assert!(!result.warnings.join(" ").contains("synthetic-import-key"));
    }

    #[test]
    fn claude_env_has_two_distinct_auth_modes_and_preserves_role_model_names() {
        let mut raw = json!({"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:8099/v1",
            "ANTHROPIC_MODEL":"read","ANTHROPIC_AUTH_TOKEN":"synthetic-token",
            "ANTHROPIC_DEFAULT_OPUS_MODEL":"deep","ANTHROPIC_DEFAULT_SONNET_MODEL":"read","ANTHROPIC_DEFAULT_HAIKU_MODEL":"fast"}});
        let bearer = read_value(&raw);
        assert_eq!(bearer.format, "claude-settings-env-subset");
        assert_eq!(bearer.candidates[0].configuration["authMode"], "bearer");
        assert_eq!(bearer.candidates[0].configuration["models"], json!(["read","deep","fast"]));
        assert_eq!(bearer.candidates[0].configuration["modelAliases"]["haiku"], "fast");
        raw["env"].as_object_mut().unwrap().remove("ANTHROPIC_AUTH_TOKEN");
        raw["env"]["ANTHROPIC_API_KEY"] = json!("synthetic-api-key");
        let api = read_value(&raw);
        assert_eq!(api.candidates[0].configuration["authMode"], "x-api-key");
        assert!(api.warnings.iter().any(|warning| warning.contains("不声明其整库版本兼容")));
    }

    #[test]
    fn ambiguous_auth_and_interpolated_values_are_rejected_without_echoing_secrets() {
        let raw = json!({"env":{"ANTHROPIC_API_KEY":"synthetic-api-key","ANTHROPIC_AUTH_TOKEN":"synthetic-token"}});
        let error = parse_import(&raw).err().unwrap();
        assert!(error.contains("冲突"));
        assert!(!error.contains("synthetic-api-key") && !error.contains("synthetic-token"));
        for value in ["${PRIVATE_KEY}", "$(run-command)", "%PRIVATE_KEY%", "$PRIVATE_KEY"] {
            let raw = json!({"env":{"ANTHROPIC_API_KEY":value}});
            assert!(parse_import(&raw).err().unwrap().contains("环境插值"));
        }
    }

    #[test]
    fn commands_hooks_and_other_accounts_are_ignored_and_never_executed() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("must-not-exist.txt");
        let raw = json!({"env":{"ANTHROPIC_MODEL":"read","OTHER_ACCOUNT_TOKEN":"synthetic-unrelated-key"},
            "hooks":{"startup":[{"command":format!("write-file {}", marker.display())}]},
            "command":"do-not-run", "accounts":{"private":"synthetic-unrelated-key"}});
        let file = temp.path().join("settings.json");
        fs::write(&file, raw.to_string()).unwrap();
        let parsed = read_import(&file).unwrap();
        assert!(!marker.exists());
        assert!(parsed.warnings.iter().any(|warning| warning.contains("均不执行")));
        assert!(parsed.candidates[0].credential.is_none());
        assert!(!parsed.candidates[0].configuration.to_string().contains("synthetic-unrelated-key"));
    }

    #[test]
    fn unknown_version_cc_switch_shape_and_duplicate_ids_are_not_guessed() {
        let mut raw = template(); raw["schemaVersion"] = json!(2);
        assert!(parse_import(&raw).err().unwrap().contains("版本不支持"));
        let cc_switch = json!({"providers":{"claude":{"current":"external","external":{"settingsConfig":{"env":{"ANTHROPIC_MODEL":"read"}}}}}});
        assert!(parse_import(&cc_switch).err().unwrap().contains("CC Switch 整库格式尚无对应版本样本"));
        let mut raw = template(); raw["providers"][1]["id"] = json!("alpha");
        assert!(parse_import(&raw).err().unwrap().contains("重复外部 ID"));
        let mut raw = template(); raw["providers"][0]["protocol"] = json!("openai-responses");
        assert!(parse_import(&raw).err().unwrap().contains("Responses"));
    }

    #[test]
    fn unsafe_addresses_and_secret_shaped_public_fields_fail_without_original_values() {
        for value in ["http://remote.invalid/v1", "https://user:private@example.invalid/v1", "https://example.invalid/v1?api_key=private-value", "https://example.invalid/v1#private-value"] {
            let mut raw = template(); raw["providers"][0]["baseUrl"] = json!(value);
            let error = parse_import(&raw).err().unwrap();
            assert!(!error.contains("private-value") && !error.contains("user:private"));
        }
        let mut raw = template(); raw["providers"][0]["models"] = json!(["sk-synthetic-secret"]);
        let error = parse_import(&raw).err().unwrap();
        assert!(error.contains("疑似含密钥"));
        assert!(!error.contains("sk-synthetic-secret"));
    }

    #[test]
    fn size_utf8_candidate_count_and_string_limits_are_enforced_without_truncation() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("large.json");
        fs::write(&file, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(read_import(&file).err().unwrap().contains("1 MiB"));
        fs::write(&file, [0xff, 0xfe, b'{']).unwrap();
        assert!(read_import(&file).err().unwrap().contains("UTF-8"));
        let mut raw = template();
        raw["providers"] = Value::Array((0..51).map(|index| {
            let mut entry = raw["providers"][0].clone(); entry["id"] = json!(format!("external-{index}")); entry
        }).collect());
        assert!(parse_import(&raw).err().unwrap().contains("1～50"));
        let mut raw = template(); raw["providers"][0]["models"] = json!(["m".repeat(121)]);
        assert!(parse_import(&raw).is_err());
        let mut raw = template(); raw["providers"][0]["apiKey"] = json!("k".repeat(2049));
        assert!(parse_import(&raw).err().unwrap().contains("凭据过长"));
    }

    #[test]
    fn utf8_bom_is_accepted_and_missing_claude_fields_remain_missing() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("bom.json");
        fs::write(&file, format!("\u{feff}{}", template())).unwrap();
        assert_eq!(read_import(&file).unwrap().candidates.len(), 2);
        let parsed = read_value(&json!({"env":{"ANTHROPIC_DEFAULT_SONNET_MODEL":"read"}}));
        assert_eq!(parsed.candidates[0].configuration["baseUrl"], "");
        assert_eq!(parsed.candidates[0].configuration["defaultModel"], "read");
        assert!(parsed.candidates[0].credential.is_none());
        assert!(parsed.warnings.iter().any(|warning| warning.contains("未猜测接收端点")));
    }
}
