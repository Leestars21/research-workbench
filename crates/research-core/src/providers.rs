//! API providers: configuration, credentials, connection tests and chat completions.
//!
//! Provider keys are read from the system credential store at call time and are never
//! returned to the UI, written to the workspace database or included in error text.
//! Translation itself lives in `translate.rs`; this module is what it and the AI features
//! (summaries, extraction) share.

use crate::{diagnostics::{sanitize, scrub}, hash, now, secrets::redact, text, Core, CoreResult};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Tables owned by this module. Additive and idempotent; see `MODULE_SCHEMAS` in lib.rs.
pub(crate) const SCHEMA: &str = "";

/// Upper bound for one chat request (all messages together), in characters.
const CHAT_MAX_CHARS: usize = 600_000;
/// Setting that keeps the outcome of the last connection test of each service: status,
/// failure category, redacted message and time. It never holds a key.
const TESTS_SETTING: &str = "diagnosticsProviderTests";
/// A test older than this no longer says how the service behaves now.
const TEST_FRESH_HOURS: i64 = 24;

/// (id, type, name, capabilities, key required, default base URL, cost and limits)
const BUILTIN: [(&str, &str, &str, &[&str], bool, &str, &str); 4] = [
    ("mymemory", "mymemory", "MyMemory", &["translate"], false, "https://api.mymemory.translated.net", "免费，无需密钥。匿名每天约 5000 字符；填写邮箱后约 50000 字符。单次请求较短，长段落会分句发送。"),
    ("free-dictionary", "free-dictionary", "Free Dictionary（英文词典）", &["dictionary"], false, "https://api.dictionaryapi.dev", "免费，无需密钥。仅英文单词；释义来自 Wiktionary（CC BY-SA）。"),
    ("deepl", "deepl", "DeepL", &["translate"], true, "", "需要 DeepL API 密钥。免费方案有字符总量上限，付费方案按字符计费；费用由 DeepL 收取。"),
    ("youdao", "youdao", "有道智云", &["translate"], true, "https://openapi.youdao.com", "需要有道智云的应用 ID 与应用密钥，按字符计费；该接口已不再返回词典数据。"),
];
const TYPES: [&str; 6] = ["mymemory", "free-dictionary", "deepl", "youdao", "openai-compatible", "anthropic-messages"];

pub(crate) fn internal_setting(key: &str) -> bool {
    matches!(key, "apiProviders" | "providerTargetTests" | "providerProbeBatches" | "diagnosticsProviderTests") || key.starts_with("providerModelCapabilities:")
}
pub(crate) fn protocol(provider: &Value) -> &str {
    if text(provider, "type") == "anthropic-messages" { "anthropic-messages" } else { "openai-chat-completions" }
}
fn credential_ref(provider: &Value) -> String {
    provider.get("credentialRef").map(|_| text(provider, "credentialRef").to_string())
        .unwrap_or_else(|| format!("provider:{}", text(provider, "id")))
}

fn loopback(url: &url::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"))
}
/// Base URL of a provider: HTTPS, or plain HTTP only for a service on this computer.
pub(crate) fn base_url(provider: &Value) -> CoreResult<url::Url> {
    let configured = text(provider, "baseUrl").trim();
    let fallback = match text(provider, "type") {
        "deepl" => "https://api.deepl.com",
        _ => text(provider, "defaultBaseUrl"),
    };
    let raw = if configured.is_empty() { fallback } else { configured };
    if raw.is_empty() {
        return Err("此服务需要填写 API 地址".into());
    }
    let parsed = url::Url::parse(raw).map_err(|_| "API 地址格式无效".to_string())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("API 地址中不能包含用户名或密码；密钥请单独填写".into());
    }
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if loopback(&parsed) => Ok(parsed),
        _ => Err("API 地址必须使用 HTTPS（本机服务可使用 http://127.0.0.1）".into()),
    }
}
pub(crate) fn join(base: &url::Url, path: &str) -> CoreResult<url::Url> {
    let mut joined = base.clone();
    let prefix = base.path().trim_end_matches('/').to_string();
    joined.set_path(&format!("{prefix}/{}", path.trim_start_matches('/')));
    Ok(joined)
}
pub(crate) fn has_capability(provider: &Value, capability: &str) -> bool {
    provider["capabilities"].as_array().is_some_and(|c| c.iter().any(|v| v == capability))
}
/// Public configuration that changes what service receives a request. Credentials never
/// enter this fingerprint or the records that use it.
pub(crate) fn configuration_fingerprint(provider:&Value)->String {
    let mut configuration=json!({"adapterVersion":"openai-compatible-v1"});
    for key in ["id","type","baseUrl","defaultBaseUrl","defaultModel","fallbackModel","timeoutSeconds","appId","email","capabilities","authMode"] {
        configuration[key]=provider[key].clone();
    }
    hash(configuration.to_string().as_bytes())
}
fn requested_generation(options:&Value)->Value {
    let options=options.get("requestedGeneration").filter(|v|v.is_object()).unwrap_or(options);
    let mut requested=json!({});
    for key in ["model","reasoningEffort","timeoutSeconds","temperature","maxTokens"] {
        if let Some(value)=options.get(key).filter(|v|!v.is_null()){requested[key]=value.clone();}
    }
    requested
}
/// Text that is shaped like a credential and therefore must not be stored as a setting.
fn looks_like_secret(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    lower.starts_with("sk-") || lower.starts_with("bearer ") || lower.starts_with("deepl-auth-key ")
}
pub(crate) fn secret_like(value: &str) -> bool { looks_like_secret(value) }
/// Query parameters that carry credentials (`?api_key=`, `?token=` ...), as opposed to
/// ordinary ones such as `api-version`.
fn credential_parameter(name: &str) -> bool {
    let name = name.to_lowercase().replace(['_', '-'], "");
    ["key", "token", "secret", "password", "signature", "auth"].iter().any(|word| name.contains(word))
}
/// Removes a key from text a service sent back, including the partly masked form some
/// services echo (`sk-abc…wxyz`), then anything else that is shaped like a credential.
fn redact_key(message: &str, key: &str) -> String {
    let mut out = redact(message, &[key]);
    let characters: Vec<char> = key.chars().collect();
    if characters.len() >= 8 {
        for length in (6..=characters.len().saturating_sub(1).min(16)).rev() {
            let prefix: String = characters[..length].iter().collect();
            if out.contains(&prefix) {
                out = out.replace(&prefix, "***");
                break;
            }
        }
        // A masked echo keeps a few characters of the key on either side of the mask.
        for length in (4..=characters.len().saturating_sub(1).min(8)).rev() {
            let head: String = characters[..length].iter().collect();
            let tail: String = characters[characters.len() - length..].iter().collect();
            for mark in ["*", "…", ".."] {
                out = out.replace(&format!("{head}{mark}"), "***");
            }
            for mark in ["*", "…", "."] {
                out = out.replace(&format!("{mark}{tail}"), "***");
            }
        }
    }
    scrub(&out)
}

/// A failed request to an external service, already phrased for the user.
/// `category` is one of: auth, quota, config, service, timeout, network, unsupported.
pub(crate) struct Failure {
    pub(crate) category: &'static str,
    pub(crate) message: String,
    pub(crate) generation: Option<Value>,
}
impl Failure {
    pub(crate) fn new(category: &'static str, message: impl Into<String>) -> Self {
        Self { category, message: message.into(), generation: None }
    }
    pub(crate) fn http(status: u16, service: &str) -> Self {
        match status {
            401 | 403 => Self::new("auth", format!("{service} 拒绝了凭据（HTTP {status}）。请检查密钥是否正确、是否已过期。")),
            429 => Self::new("quota", format!("{service} 返回请求过多或额度用尽（HTTP 429）。请稍后重试，或改用其他服务。")),
            456 => Self::new("quota", format!("{service} 的字符额度已用尽（HTTP 456）。")),
            404 => Self::new("config", format!("{service} 的接口地址不存在（HTTP 404）。请检查 API 地址。")),
            500..=599 => Self::new("service", format!("{service} 服务端出错（HTTP {status}），请稍后重试。")),
            _ => Self::new("service", format!("{service} 返回 HTTP {status}。")),
        }
    }
    pub(crate) fn transport(error: &reqwest::Error, service: &str) -> Self {
        if error.is_timeout() {
            Self::new("timeout", format!("连接 {service} 超时。请检查网络或代理设置。"))
        } else if error.is_connect() {
            Self::new("network", format!("无法连接 {service}。请检查网络、代理或防火墙设置。"))
        } else {
            Self::new("network", format!("与 {service} 通信失败。"))
        }
    }
    /// Whether trying the same request again later can reasonably succeed.
    pub(crate) fn retryable(&self) -> bool {
        matches!(self.category, "timeout" | "network" | "service" | "quota")
    }
}

impl Core {
    /// Operations of this module. Returns `None` for anything it does not own.
    pub(crate) fn provider_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "providers.list" => self.providers_list(),
            "providers.save" => self.provider_save(args),
            "providers.delete" => self.provider_delete(args),
            "providers.secret.set" => self.provider_secret(args, false),
            "providers.secret.clear" => self.provider_secret(args, true),
            "providers.test" => self.provider_test(args),
            "providers.chat" => self.provider_chat(args),
            "providers.models" => self.provider_models(args),
            "providers.import.preview" => self.provider_import_preview(args),
            "providers.import.confirm" => self.provider_import_confirm(args),
            "providers.export.template" => Ok(crate::provider_import::template()),
            "providers.probe.batch" => self.provider_probe_batch(args),
            "providers.probe.status" => self.provider_probe_status(args),
            "providers.probe.list" => self.provider_probe_list(),
            "providers.probe.save.retry" => self.provider_probe_retry_save(args),
            _ => return None,
        })
    }

    pub(crate) fn stored_providers(&self) -> Vec<Value> {
        self.get_setting("apiProviders").ok().flatten().and_then(|v| v.as_array().cloned()).unwrap_or_default()
    }
    /// Provider configuration without any secret.
    pub(crate) fn provider(&self, id: &str) -> CoreResult<Value> {
        let stored = self.stored_providers().into_iter().find(|p| text(p, "id") == id);
        let builtin = BUILTIN.iter().find(|b| b.0 == id);
        let mut provider = match (builtin, &stored) {
            (Some(b), _) => json!({"id":b.0,"type":b.1,"name":b.2,"capabilities":b.3,"keyRequired":b.4,"defaultBaseUrl":b.5,"costNote":b.6,"builtin":true}),
            (None, Some(_)) => json!({"builtin":false,"keyRequired":true,"costNote":"自定义服务：费用、限额和数据处理规则由该服务决定。"}),
            (None, None) => return Err(format!("未找到 API 服务 {id}")),
        };
        if let Some(stored) = stored {
            for (key, value) in stored.as_object().into_iter().flatten() {
                // Saving an option of a built-in service must not blank out its name.
                let blank_builtin_name = builtin.is_some() && key == "name" && value.as_str().is_some_and(|name| name.trim().is_empty());
                if !blank_builtin_name && !matches!(key.as_str(), "builtin" | "keyRequired" | "costNote" | "defaultBaseUrl") && !(builtin.is_some() && matches!(key.as_str(), "type" | "capabilities")) {
                    provider[key] = value.clone();
                }
            }
        }
        let reference = credential_ref(&provider);
        provider["hasKey"] = json!(!reference.is_empty() && self.secrets.exists(&reference));
        provider["revision"] = provider.get("revision").cloned().unwrap_or(json!("legacy"));
        provider["protocol"] = json!(protocol(&provider));
        let needs_app_id = text(&provider, "type") == "youdao";
        let needs_model = matches!(text(&provider, "type"), "openai-compatible" | "anthropic-messages");
        let mut missing = Vec::new();
        if provider["keyRequired"] == true && provider["hasKey"] != true {
            missing.push("密钥");
        }
        if needs_app_id && text(&provider, "appId").is_empty() {
            missing.push("应用 ID");
        }
        if needs_model && text(&provider, "defaultModel").is_empty() {
            missing.push("默认模型");
        }
        if needs_model && text(&provider, "baseUrl").is_empty() {
            missing.push("API 地址");
        }
        provider["ready"] = json!(missing.is_empty());
        provider["missing"] = json!(missing);
        provider["lastTest"] = self.provider_last_test(id);
        Ok(provider)
    }
    /// Outcome of the last `providers.test` of a service, or `null` when it was never tested
    /// or its configuration or key changed since. `fresh` says whether the test is recent
    /// enough to describe the service as it is now.
    pub(crate) fn provider_last_test(&self, id: &str) -> Value {
        let mut record = self.get_setting(TESTS_SETTING).ok().flatten().map(|all| all[id].clone()).unwrap_or(Value::Null);
        if !record.is_object() {
            return Value::Null;
        }
        let revision=self.stored_providers().into_iter().find(|provider|text(provider,"id")==id)
            .and_then(|provider|provider.get("revision").cloned()).unwrap_or(json!("legacy"));
        if record.get("revision").map(|value|value!=&revision).unwrap_or(revision!="legacy") { return Value::Null; }
        let fresh = chrono::DateTime::parse_from_rfc3339(text(&record, "testedAt")).ok().is_some_and(|at| {
            let age = chrono::Utc::now().signed_duration_since(at);
            age >= chrono::Duration::zero() && age < chrono::Duration::hours(TEST_FRESH_HOURS)
        });
        record["fresh"] = json!(fresh);
        record["freshForHours"] = json!(TEST_FRESH_HOURS);
        record
    }
    /// Stores (or, with `None`, forgets) the outcome of a connection test.
    pub(crate) fn remember_provider_test(&self, id: &str, record: Option<Value>) {
        let mut all = self.get_setting(TESTS_SETTING).ok().flatten().filter(Value::is_object).unwrap_or(json!({}));
        let Some(map) = all.as_object_mut() else { return };
        match record {
            Some(record) => {
                map.insert(id.to_string(), record);
            }
            None if map.remove(id).is_none() => return,
            None => {}
        }
        // Best effort: a test result that cannot be stored is simply not remembered.
        let _ = self.put_setting(TESTS_SETTING, &all);
    }
    pub(crate) fn providers_list(&self) -> CoreResult<Value> {
        let mut ids: Vec<String> = BUILTIN.iter().map(|b| b.0.to_string()).collect();
        for stored in self.stored_providers() {
            let id = text(&stored, "id").to_string();
            if !id.is_empty() && !ids.contains(&id) {
                ids.push(id);
            }
        }
        let items = ids.iter().filter_map(|id| self.provider(id).ok()).collect::<Vec<_>>();
        Ok(json!({"items":items,"types":TYPES,"secretStorage":self.secrets.backend(),"notice":"密钥保存在本机 Windows 凭据管理器中，不写入工作区数据库、笔记、日志或诊断信息，也不会回显。ChatGPT 订阅不等于 OpenAI API 额度；API 服务按各自规则另行计费。"}))
    }
    pub(crate) fn prepare_provider(&self, args: &Value) -> CoreResult<Value> {
        let id = text(args, "id").trim().to_lowercase();
        if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err("服务标识只能包含小写字母、数字和连字符（最多 40 个字符）".into());
        }
        let builtin = BUILTIN.iter().find(|b| b.0 == id);
        let kind = builtin.map(|b| b.1).unwrap_or(text(args, "type"));
        if !TYPES.contains(&kind) {
            return Err("服务类型无效".into());
        }
        if builtin.is_none() && !matches!(kind, "openai-compatible" | "anthropic-messages") {
            return Err("自定义服务支持 OpenAI Chat Completions 或 Anthropic Messages".into());
        }
        let mut record = json!({"id":id,"type":kind,"updatedAt":now()});
        for key in ["name", "baseUrl", "appId", "email", "defaultModel", "fallbackModel"] {
            let value = text(args, key).trim();
            if value.chars().count() > 300 {
                return Err(format!("{key} 过长"));
            }
            // A key pasted into a non-secret field must not end up in the settings database.
            if key != "baseUrl" && looks_like_secret(value) {
                return Err("检测到疑似密钥的内容。密钥只能填写在“密钥”一栏，保存到系统凭据管理器。".into());
            }
            record[key] = json!(value);
        }
        if builtin.is_none() && text(&record, "name").is_empty() {
            return Err("自定义服务需要名称".into());
        }
        if args["models"].as_array().into_iter().flatten().filter_map(Value::as_str).any(looks_like_secret) {
            return Err("检测到疑似密钥的内容：模型列表中有一项像是密钥。密钥只能填写在“密钥”一栏，保存到系统凭据管理器。".into());
        }
        record["models"] = json!(args["models"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|m| !m.is_empty() && m.len() <= 120).take(50).collect::<Vec<_>>());
        record["timeoutSeconds"] = json!(args["timeoutSeconds"].as_u64().unwrap_or(20).clamp(3, 600));
        let auth = args["authMode"].as_str().filter(|value| !value.is_empty()).unwrap_or(if kind == "anthropic-messages" { "x-api-key" } else { "bearer" });
        if !matches!(auth, "bearer" | "x-api-key") { return Err("鉴权方式不支持，请选择 Bearer 或 x-api-key。".into()); }
        record["authMode"] = json!(auth);
        if let Some(aliases)=args.get("modelAliases").and_then(Value::as_object) {
            let mut known=json!({});
            for (role,model) in aliases {
                let model=model.as_str().ok_or("角色模型别名须为文本")?;
                if !matches!(role.as_str(),"opus"|"sonnet"|"haiku") || model.len()>120 || model.chars().any(char::is_control) || looks_like_secret(model) {return Err("角色模型别名无效".into())};
                known[role]=json!(model);
            }
            record["modelAliases"]=known;
        }
        if builtin.is_none() {
            let allowed = ["chat", "translate"];
            let chosen: Vec<&str> = args["capabilities"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|c| allowed.contains(c)).collect();
            record["capabilities"] = json!(if chosen.is_empty() { vec!["translate"] } else { chosen });
        }
        let mut probe = record.clone();
        probe["defaultBaseUrl"] = json!(builtin.map(|b| b.5).unwrap_or(""));
        if !text(&record, "baseUrl").is_empty() {
            let address = base_url(&probe)?;
            // A key inside the address would be stored with the settings and shown in the form.
            if address.query_pairs().any(|(name, value)| credential_parameter(&name) || looks_like_secret(&value)) {
                return Err("检测到疑似密钥的内容：API 地址中带有密钥参数。请去掉该参数，密钥只能填写在“密钥”一栏。".into());
            }
        }
        Ok(record)
    }
    pub(crate) fn provider_save(&self, args: &Value) -> CoreResult<Value> {
        let _lock = self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
        let mut record = self.prepare_provider(args)?;
        if record["type"] != "mymemory" && record["type"] != "free-dictionary" && record["type"] != "deepl" && record["type"] != "youdao" && text(&record,"baseUrl").is_empty() { return Err("自定义服务需要API地址。".into()); }
        let id = text(&record, "id").to_string();
        let previous = self.provider(&id).ok();
        let keep_binding = previous.as_ref().is_some_and(|old| self.same_provider_destination(old, &record));
        record["credentialRef"] = json!(if keep_binding { credential_ref(previous.as_ref().unwrap()) } else { String::new() });
        record["revision"] = json!(crate::id("provider-generation"));
        if let Some(old) = &previous { for key in ["importFormat", "externalId", "modelAliases"] { if record.get(key).is_none() {if let Some(value) = old.get(key) { record[key] = value.clone(); }} } }
        let mut stored = self.stored_providers();
        stored.retain(|p| text(p, "id") != id);
        stored.push(record);
        self.put_setting("apiProviders", &json!(stored))?;
        // The last test described the previous configuration.
        self.remember_provider_test(&id, None);
        self.provider(&id)
    }
    pub(crate) fn provider_delete(&self, args: &Value) -> CoreResult<Value> {
        let _lock = self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
        let id = text(args, "id");
        let previous = self.provider(id)?;
        let mut stored = self.stored_providers();
        let before = stored.iter().any(|provider|text(provider,"id")==id);
        stored.retain(|p| text(p, "id") != id);
        let builtin=BUILTIN.iter().any(|entry|entry.0==id);
        if builtin { stored.push(json!({"id":id,"credentialRef":"","revision":crate::id("provider-generation")})); }
        self.put_setting("apiProviders", &json!(stored))?;
        // A new provider always starts with an explicit empty binding, even if removing
        // an old system credential fails. It can never inherit that orphaned slot.
        let reference = credential_ref(&previous);
        let secret_removed = !reference.is_empty() && self.secrets.delete(&reference).unwrap_or(false);
        self.remember_provider_test(id, None);
        if builtin { let _=self.secrets.delete(&format!("provider:{id}")); }
        Ok(json!({"id":id,"removed":before,"secretRemoved":secret_removed,"builtinKept":builtin}))
    }
    pub(crate) fn provider_secret(&self, args: &Value, clear: bool) -> CoreResult<Value> {
        let _lock = self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
        let id = text(args, "id");
        let previous = self.provider(id)?;
        let mut stored = self.stored_providers();
        let index = stored.iter().position(|item| text(item, "id") == id).unwrap_or_else(|| { stored.push(json!({"id":id})); stored.len() - 1 });
        let reference = if clear { String::new() } else { crate::id("provider-binding") };
        if !clear { self.secrets.set(&reference, text(args, "value"))?; }
        stored[index]["credentialRef"] = json!(reference);
        stored[index]["revision"] = json!(crate::id("provider-generation"));
        if let Err(error) = self.put_setting("apiProviders", &json!(stored)) {
            if !reference.is_empty() { let _ = self.secrets.delete(&reference); }
            return Err(error);
        }
        let old_reference = credential_ref(&previous);
        let removed = !old_reference.is_empty() && self.secrets.delete(&old_reference).unwrap_or(false);
        // A test made with the previous key says nothing about this one.
        self.remember_provider_test(id, None);
        self.put_setting(&format!("providerModelCapabilities:{id}"),&Value::Null)?;
        Ok(json!({"id":id,"hasKey":!clear,"removed":removed,"storage":self.secrets.backend(),"revision":self.provider(id)?["revision"]}))
    }
    pub(crate) fn provider_key(&self, id: &str) -> CoreResult<Option<String>> {
        let reference = credential_ref(&self.provider(id)?);
        if reference.is_empty() { Ok(None) } else { self.secrets.get(&reference) }
    }
    pub(crate) fn same_provider_destination(&self, before: &Value, after: &Value) -> bool {
        let auth = |value: &Value| value["authMode"].as_str().filter(|value|!value.is_empty()).unwrap_or(if protocol(value)=="anthropic-messages" {"x-api-key"} else {"bearer"}).to_string();
        let mut after = after.clone();
        if after.get("defaultBaseUrl").is_none() && after["type"] == before["type"] { after["defaultBaseUrl"] = before["defaultBaseUrl"].clone(); }
        base_url(before).ok() == base_url(&after).ok() && protocol(before) == protocol(&after) && auth(before) == auth(&after)
    }
    pub(crate) fn provider_snapshot_matches(&self, frozen: &Value) -> bool {
        self.provider(text(frozen, "id")).is_ok_and(|current| current["revision"] == frozen["revision"] && configuration_fingerprint(&current) == configuration_fingerprint(frozen))
    }

    /// Read-only model discovery. Optional parameter capabilities are accepted only when
    /// the endpoint reports them; an editable model name list proves no parameter support.
    pub(crate) fn provider_models(&self,args:&Value)->CoreResult<Value> {
        let id=text(args,"id");let provider=self.provider(id)?;
        if text(&provider,"type")!="openai-compatible"{return Err("此翻译服务不提供模型发现。".into());}
        let base=base_url(&provider)?;
        let mut builder=reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never());
        if loopback(&base) { builder=builder.no_proxy(); }
        let client=builder.build().map_err(|_| "模型发现客户端初始化失败")?;
        let mut request=client.get(join(&base,"models")?).timeout(Duration::from_secs(provider["timeoutSeconds"].as_u64().unwrap_or(20).clamp(3,120)));
        let key={let _lock=self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
            if !self.provider_snapshot_matches(&provider){return Err("配置已变化，模型发现尚未发送。".into());} self.provider_key(id)?};
        if let Some(key)=key{request=if provider["authMode"]=="x-api-key" { request.header("x-api-key",key) } else { request.bearer_auth(key) };}
        let response=request.send().map_err(|error|Failure::transport(&error,text(&provider,"name")).message)?;
        let status=response.status().as_u16();
        if status!=200{return Err(Failure::http(status,text(&provider,"name")).message);}
        let response=response.json::<Value>().map_err(|_|"模型发现响应不是有效 JSON。")?;
        if response["has_more"]==true{return Err("模型列表尚有未读取分页，未保存不完整的能力结果。".into());}
        let data=response["data"].as_array().ok_or("模型发现响应没有 data 列表。")?;
        let mut models=Vec::new();
        for entry in data.iter().take(1000){
            let model=entry["id"].as_str().or_else(||entry["model"].as_str()).unwrap_or("");
            if model.is_empty()||model.len()>120||looks_like_secret(model)||model.chars().any(char::is_control){continue;}
            let efforts=entry["supportedReasoningEfforts"].as_array().into_iter().flatten()
                .filter_map(|value|value.as_str().or_else(||value["reasoningEffort"].as_str()))
                .filter(|value|value.len()<=40&&!value.is_empty()&&!value.chars().any(char::is_control)).collect::<Vec<_>>();
            models.push(json!({"id":model,"model":model,"supportedReasoningEfforts":efforts}));
        }
        if data.len()>1000{return Err("模型列表超过读取上限，未保存不完整结果。".into());}
        let _lock=self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
        if !self.provider_snapshot_matches(&provider) { return Err("配置或凭据已变化，旧模型发现结果未保存。".into()); }
        let record=json!({"providerId":id,"revision":provider["revision"],"configurationFingerprint":configuration_fingerprint(&provider),"models":models,"discoveredAt":now(),"capabilitySource":"provider:models"});
        self.put_setting(&format!("providerModelCapabilities:{id}"),&record)?;
        Ok(record)
    }
    fn provider_reasoning_supported(&self,provider:&Value,model:&str,effort:&str)->bool {
        let record=self.get_setting(&format!("providerModelCapabilities:{}",text(provider,"id"))).ok().flatten().unwrap_or(Value::Null);
        let fresh=record["discoveredAt"].as_str().and_then(|value|chrono::DateTime::parse_from_rfc3339(value).ok())
            .is_some_and(|at|{let age=chrono::Utc::now().signed_duration_since(at).num_hours();(0..24).contains(&age)});
        fresh&&record["configurationFingerprint"]==configuration_fingerprint(provider)&&
            (record.get("revision").map(|revision|revision==&provider["revision"]).unwrap_or(provider["revision"]=="legacy"))
            &&record["models"].as_array().into_iter().flatten().any(|entry|entry["model"]==model&&entry["supportedReasoningEfforts"].as_array().into_iter().flatten().any(|value|value==effort))
    }

    /// One request to an OpenAI-compatible `chat/completions` endpoint.
    pub(crate) fn chat_once(&self, provider: &Value, model: &str, messages: &Value, options: &Value, timeout: Duration) -> Result<Value, Failure> {
        self.model_pending_guard().map_err(|message|Failure::new("pending-save",message))?;
        if model.trim().is_empty()||model.len()>120||looks_like_secret(model)||model.chars().any(char::is_control){return Err(Failure::new("config","模型名称无效，请选择公开模型名称；密钥请单独保存。"));}
        let name = text(provider, "name").to_string();
        let base = base_url(provider).map_err(|e| Failure::new("config", e))?;
        let url = join(&base, "chat/completions").map_err(|e| Failure::new("config", e))?;
        let key = {let _lock=self.provider_mutation.lock().map_err(|_| Failure::new("config","供应商保存锁失效"))?;
            let current=self.provider(text(provider,"id")).map_err(|error|Failure::new("config",error))?;
            if provider.get("revision").is_some() && current["revision"]!=provider["revision"] { return Err(Failure::new("config","配置或凭据已变化，本次请求尚未发送。")); }
            self.provider_key(text(provider,"id")).map_err(|error|Failure::new("config",error))? };
        if provider["keyRequired"] == true && key.is_none() {
            return Err(Failure::new("auth", format!("{name} 尚未填写密钥。请在设置的“API 服务”中填写。")));
        }
        let mut body = json!({"model":model,"messages":messages});
        if let Some(value)=options.get("temperature").filter(|v|!v.is_null()) {
            let temperature=value.as_f64().filter(|v|v.is_finite()&&(0.0..=2.0).contains(v)).ok_or_else(||Failure::new("config","温度须为 0～2 的数字，未发送请求。"))?;
            body["temperature"] = json!(temperature);
        }
        if let Some(value)=options.get("maxTokens").filter(|v|!v.is_null()) {
            let tokens=value.as_u64().filter(|v|(1..=200_000).contains(v)).ok_or_else(||Failure::new("config","输出上限须为 1～200000 的整数，未发送请求。"))?;
            body["max_tokens"] = json!(tokens);
        }
        if let Some(value)=options.get("reasoningEffort").filter(|v|!v.is_null()&&v.as_str()!=Some("")) {
            let effort=value.as_str().ok_or_else(||Failure::new("config","思考程度必须是文本。"))?;
            if !self.provider_reasoning_supported(provider,model,effort){return Err(Failure::new("unsupported","此服务尚未报告当前模型支持该思考程度，未发送请求。请读取模型列表，或使用服务默认值。"));}
            body["reasoning_effort"]=json!(effort);
        }
        // A model service on this computer is reached directly, never through a proxy: the
        // evidence and the key stay on the machine, and a service that is not running is
        // reported as unreachable instead of as the error page of a proxy.
        let client = if loopback(&base) { &self.local_http } else { &self.http };
        let mut request = client.post(url).timeout(timeout).json(&body);
        if let Some(key) = &key {
            request = request.bearer_auth(key);
        }
        let mut sent=json!({"model":model,"timeoutSeconds":timeout.as_secs()});
        for (key,wire) in [("temperature","temperature"),("maxTokens","max_tokens"),("reasoningEffort","reasoning_effort")] {
            if let Some(value)=body.get(wire){sent[key]=value.clone();}
        }
        let mut audit=json!({"requested":requested_generation(options),"sent":sent,
            "confirmed":{"model":Value::Null,"reasoningEffort":Value::Null,"temperature":Value::Null,"maxTokens":Value::Null},
            "configurationSource":options["configurationSource"].as_str().unwrap_or("request-or-provider-default"),
            "capabilitySource":if body.get("reasoning_effort").is_some(){"provider:models"}else{"openai-compatible:chat-completions"}});
        let response = request.send().map_err(|e|{let mut failure=Failure::transport(&e,&name);failure.generation=Some(audit.clone());failure})?;
        let status = response.status().as_u16();
        let value = response.json::<Value>().unwrap_or(Value::Null);
        if status != 200 {
            let mut failure = Failure::http(status, &name);
            // What the service says may quote the request, so it is cleaned before it is cut
            // to length (a key cut in half would no longer be recognised) and kept.
            let detail: String = redact_key(value["error"]["message"].as_str().unwrap_or(""), key.as_deref().unwrap_or("")).chars().take(300).collect();
            if !detail.is_empty() {
                failure.message.push_str(&format!(" 服务端说明：{detail}"));
            }
            failure.generation=Some(audit);
            return Err(failure);
        }
        let choice = &value["choices"][0];
        let content = match &choice["message"]["content"] {
            Value::String(content) => content.trim().to_string(),
            Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("").trim().to_string(),
            _ => String::new(),
        };
        if content.is_empty() {
            let mut failure=Failure::new("service",format!("{name} 没有返回内容。"));failure.generation=Some(audit);return Err(failure);
        }
        let usage = &value["usage"];
        let finish = text(choice, "finish_reason");
        audit["confirmed"]=json!({"model":value["model"].as_str().filter(|m|!m.is_empty()),"reasoningEffort":value["reasoning_effort"].as_str(),"temperature":value["temperature"].as_f64(),"maxTokens":value["max_tokens"].as_u64()});
        Ok(json!({
            "text":content,
            "model":value["model"].as_str().filter(|m| !m.is_empty()).unwrap_or(""),
            "generation":audit,
            "finishReason":finish,
            // The answer stopped at the output limit: callers must not present it as complete.
            "truncated":finish == "length",
            "usage":if usage.is_object() { json!({"promptTokens":usage["prompt_tokens"],"completionTokens":usage["completion_tokens"],"totalTokens":usage["total_tokens"]}) } else { Value::Null },
        }))
    }

    /// A chat completion through a provider the user configured and chose for this request.
    ///
    /// `{providerId, messages:[{role,content}], model?, temperature?, maxTokens?,
    /// timeoutSeconds?, requestId?, costAcknowledged}`. The call spends the user's own API
    /// quota, so it is refused unless the caller passes `costAcknowledged: true`, which the
    /// UI may only set after the user picked this provider for the task at hand.
    ///
    /// Returns `{status:"completed", text, model, providerId, providerName, finishReason,
    /// truncated, usage, characters, elapsedMs, fallbackUsed}`, `{status:"failed", category,
    /// message, retryable}` or `{status:"cancelled"}`. Message content is never logged.
    ///
    /// When no `model` is named and the default model is refused for a reason that another
    /// model may not share (rate limit or quota, a server error, an unknown model), the
    /// configured fallback model is tried once. `fallbackUsed` and `primaryFailure` say so.
    pub(crate) fn provider_chat(&self, args: &Value) -> CoreResult<Value> {
        self.model_pending_guard()?;
        let started = Instant::now();
        let provider = self.provider(text(args, "providerId")).map_err(|e| format!("模型服务：{e}"))?;
        let name = text(&provider, "name").to_string();
        if text(&provider, "type") != "openai-compatible" || !has_capability(&provider, "chat") {
            return Err(format!("模型服务：{name} 未启用对话能力。请在设置的“API 服务”中为它勾选“对话”。"));
        }
        if provider["ready"] != true {
            let missing = provider["missing"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("、");
            return Err(format!("模型服务：{name} 尚未配置完成，缺少{missing}。"));
        }
        if args["costAcknowledged"] != true {
            return Err(format!("模型服务：使用 {name} 会消耗该服务的 API 额度，需要先在界面中确认。"));
        }
        let mut messages = Vec::new();
        let mut characters = 0usize;
        for message in args["messages"].as_array().into_iter().flatten() {
            let (role, content) = (text(message, "role"), text(message, "content"));
            if !matches!(role, "system" | "user" | "assistant") || content.trim().is_empty() {
                return Err("模型服务：对话内容格式无效".into());
            }
            characters += content.chars().count();
            messages.push(json!({"role":role,"content":content}));
        }
        if messages.is_empty() {
            return Err("模型服务：缺少对话内容".into());
        }
        if characters > CHAT_MAX_CHARS {
            return Err(format!("模型服务：本次内容有 {characters} 个字符，超过 {CHAT_MAX_CHARS} 的上限。请缩小范围。"));
        }
        let explicit = text(args, "model").trim();
        let model = match explicit {
            "" => text(&provider, "defaultModel").to_string(),
            chosen => chosen.to_string(),
        };
        let fallback_model = text(&provider, "fallbackModel").trim().to_string();
        let token = text(args, "requestId");
        if self.cancelled(token) {
            self.cancel_finish(token);
            return Ok(json!({"status":"cancelled","providerId":provider["id"]}));
        }
        let seconds=match args.get("timeoutSeconds").filter(|v|!v.is_null()){
            Some(value)=>value.as_u64().filter(|v|(5..=600).contains(v)).ok_or("模型服务：等待时限须为 5～600 秒的整数。")?,
            None=>provider["timeoutSeconds"].as_u64().unwrap_or(20).max(120).clamp(5,600),
        };
        let timeout = Duration::from_secs(seconds);
        let key = self.provider_key(text(&provider, "id")).ok().flatten().unwrap_or_default();
        let mut outcome = self.chat_once(&provider, &model, &json!(messages), args, timeout);
        // Only an answer the service gave quickly and that another model may not share
        // leads to the fallback model; a wrong key or an unreachable host would fail again.
        let mut primary_failure = Value::Null;
        if let Err(failure) = &outcome {
            let model_specific = matches!(failure.category, "quota" | "service") || (failure.category == "config" && failure.message.contains("HTTP 404"));
            if explicit.is_empty() && model_specific && !fallback_model.is_empty() && fallback_model != model && !self.cancelled(token) {
                primary_failure = json!({"model":model,"category":failure.category,"message":redact_key(&failure.message, &key)});
                outcome = self.chat_once(&provider, &fallback_model, &json!(messages), args, timeout);
            }
        }
        let fallback_tried = primary_failure.is_object();
        // The request cannot be interrupted mid-flight; a cancelled answer is discarded.
        let cancelled = self.cancelled(token);
        self.cancel_finish(token);
        if cancelled {
            return Ok(json!({"status":"cancelled","providerId":provider["id"]}));
        }
        let elapsed = started.elapsed().as_millis() as u64;
        Ok(match outcome {
            Ok(mut done) => {
                done["status"] = json!("completed");
                done["providerId"] = provider["id"].clone();
                done["providerName"] = provider["name"].clone();
                done["characters"] = json!(characters);
                done["elapsedMs"] = json!(elapsed);
                done["fallbackUsed"] = json!(fallback_tried);
                done["requestedModel"] = json!(model);
                if fallback_tried {
                    done["primaryFailure"] = primary_failure;
                }
                done
            }
            Err(failure) => {
                let mut failed = json!({"status":"failed","category":failure.category,"retryable":failure.retryable(),"message":redact_key(&failure.message, &key),"providerId":provider["id"],"providerName":provider["name"],"elapsedMs":elapsed});
                failed["generation"]=failure.generation.unwrap_or_else(||json!({"requested":requested_generation(args),"sent":{},"confirmed":{"model":Value::Null,"reasoningEffort":Value::Null,"temperature":Value::Null,"maxTokens":Value::Null},"configurationSource":args["configurationSource"].as_str().unwrap_or("request-or-provider-default"),"capabilitySource":"provider:unverified"}));
                if fallback_tried {
                    failed["fallbackTried"] = json!(true);
                    failed["primaryFailure"] = primary_failure;
                }
                failed
            }
        })
    }

    /// Sends a fixed sample to a provider, bypassing every cache, and classifies the outcome.
    /// A provider is only reported as working when a real request returned real content.
    ///
    /// `{id, model?}`. Without `model` the default model is tested and the outcome is kept
    /// as the service's `lastTest`; naming another model (for example the fallback model)
    /// tests that model without replacing the record.
    pub(crate) fn provider_test(&self, args: &Value) -> CoreResult<Value> {
        let started = Instant::now();
        let (frozen,key) = {let _lock=self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
            let provider=self.provider(text(args,"id"))?;
            let key=self.provider_key(text(&provider,"id")).ok().flatten().unwrap_or_default(); (provider,key)};
        let mut provider = frozen.clone();
        let id = text(&provider, "id").to_string();
        let default_model = text(&provider, "defaultModel").to_string();
        let requested = text(args, "model").trim().to_string();
        let model = if requested.is_empty() { default_model.clone() } else { requested };
        let default_tested = model == default_model;
        provider["defaultModel"] = json!(model);
        let uses_model = text(&provider, "type") == "openai-compatible";
        let (capability, outcome) = if has_capability(&provider, "dictionary") {
            ("dictionary", self.dictionary_lookup(&provider, "uncertainty").and_then(|found| if found["found"] == true { Ok(json!({"sample":"uncertainty","result":found["meanings"][0]["definitions"][0]["definition"]})) } else { Err(Failure::new("service", "词典没有返回测试词条。")) }))
        } else if has_capability(&provider, "translate") {
            ("translate", self.provider_translate(&provider, "Bayesian inference quantifies uncertainty.", "en", "zh").map(|translated| json!({"sample":"Bayesian inference quantifies uncertainty.","result":translated})))
        } else if has_capability(&provider, "chat") {
            let sample = json!([{"role":"user","content":"Reply with the single word: ready"}]);
            let timeout = Duration::from_secs(provider["timeoutSeconds"].as_u64().unwrap_or(20).clamp(3, 600));
            let outcome=if text(&provider,"type")=="anthropic-messages" {
                crate::provider_stream::stream_once(&provider,&key,&sample,None,&json!({"model":model,"maxTokens":32,"timeoutSeconds":timeout.as_secs()}),&|| !self.provider_snapshot_matches(&frozen))
                    .map(|done|json!({"sample":"Reply with the single word: ready","result":done.text,"model":done.model}))
            } else {self.chat_once(&provider,&model,&sample,&json!({"maxTokens":16}),timeout).map(|done|json!({"sample":"Reply with the single word: ready","result":done["text"],"model":done["model"]}))};
            ("chat",outcome)
        } else {
            ("none", Err(Failure::new("unsupported", "此服务没有可测试的能力。")))
        };
        let elapsed = started.elapsed().as_millis() as u64;
        let tested_at = now();
        let tested_model = if uses_model { json!(model) } else { Value::Null };
        let mut result = match outcome {
            Ok(result) => json!({"id":provider["id"],"name":provider["name"],"capability":capability,"status":"ok","verified":"实际请求成功并返回了内容","result":result,"elapsedMs":elapsed,"testedAt":tested_at}),
            Err(failure) => json!({"id":provider["id"],"name":provider["name"],"capability":capability,"status":"failed","category":failure.category,"retryable":failure.retryable(),"message":redact_key(&failure.message, &key),"elapsedMs":elapsed,"testedAt":tested_at}),
        };
        // The sample answer is shown to the user: a service that echoes what it was sent
        // must not get the key onto the screen that way.
        sanitize(&mut result, &[key.clone()]);
        result["testedModel"] = tested_model.clone();
        result["recorded"] = json!(default_tested);
        result["revision"] = frozen["revision"].clone();
        let _lock=self.provider_mutation.lock().map_err(|_| "供应商保存锁失效")?;
        if !self.provider_snapshot_matches(&frozen) { result["status"]=json!("superseded"); result["recorded"]=json!(false); result["message"]=json!("配置或凭据已变化，旧测试结果不再适用。"); return Ok(result); }
        if default_tested {
            // What is kept describes the outcome, never the request, the answer or the key.
            self.remember_provider_test(&id, Some(json!({"status":result["status"],"revision":frozen["revision"],"capability":capability,"category":result["category"],"message":result["message"],"model":tested_model,"elapsedMs":elapsed,"testedAt":tested_at})));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{core, serve};

    #[test]
    fn generation_keeps_requested_sent_and_confirmed_separate(){
        let (_temp,core)=core();
        let service=serve(|request|{
            assert!(request.contains("\"model\":\"chosen-model\""));
            (200,json!({"choices":[{"finish_reason":"stop","message":{"content":"synthetic answer"}}]}).to_string())
        });
        core.call("providers.save",json!({"id":"audit-model","type":"openai-compatible","name":"合成模型","baseUrl":service.url,"defaultModel":"chosen-model","capabilities":["chat"]})).unwrap();
        core.call("providers.secret.set",json!({"id":"audit-model","value":"synthetic-test-key"})).unwrap();
        let result=core.call("providers.chat",json!({"providerId":"audit-model","messages":[{"role":"user","content":"synthetic question"}],"model":"chosen-model","temperature":0.3,"maxTokens":50,"timeoutSeconds":12,"configurationSource":"test-request","costAcknowledged":true})).unwrap();
        assert_eq!(result["model"],"");
        assert_eq!(result["generation"]["requested"]["model"],"chosen-model");
        assert_eq!(result["generation"]["sent"]["temperature"],0.3);
        assert_eq!(result["generation"]["sent"]["maxTokens"],50);
        assert_eq!(result["generation"]["sent"]["timeoutSeconds"],12);
        assert!(result["generation"]["confirmed"]["model"].is_null());
        assert!(result["generation"]["confirmed"]["temperature"].is_null());
        let count=service.seen.lock().unwrap().len();
        for bad in [json!({"temperature":4}),json!({"maxTokens":0}),json!({"reasoningEffort":"high"})]{
            let mut request=json!({"providerId":"audit-model","messages":[{"role":"user","content":"synthetic question"}],"costAcknowledged":true});
            request.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
            assert_eq!(core.call("providers.chat",request).unwrap()["status"],"failed");
        }
        assert_eq!(service.seen.lock().unwrap().len(),count,"unsupported values never issue inference");
    }

    #[test]
    fn discovered_reasoning_support_is_bound_to_the_current_service_configuration(){
        let (_temp,core)=core();
        let service=serve(|request|{
            if request.starts_with("GET /models "){return (200,json!({"data":[{"id":"chosen-model","supportedReasoningEfforts":[{"reasoningEffort":"high"}]}]}).to_string());}
            assert!(request.contains("\"reasoning_effort\":\"high\""));
            (200,json!({"model":"reported-model","choices":[{"message":{"content":"synthetic answer"}}]}).to_string())
        });
        let configuration=json!({"id":"discovered-model","type":"openai-compatible","name":"合成模型","baseUrl":service.url,"defaultModel":"chosen-model","capabilities":["chat"]});
        core.call("providers.save",configuration.clone()).unwrap();core.call("providers.secret.set",json!({"id":"discovered-model","value":"synthetic-test-key"})).unwrap();
        let discovery=core.call("providers.models",json!({"id":"discovered-model"})).unwrap();
        assert_eq!(discovery["models"][0]["supportedReasoningEfforts"],json!(["high"]));
        let request=json!({"providerId":"discovered-model","messages":[{"role":"user","content":"synthetic question"}],"reasoningEffort":"high","costAcknowledged":true});
        let answered=core.call("providers.chat",request.clone()).unwrap();assert_eq!(answered["generation"]["confirmed"]["model"],"reported-model");
        let mut changed=configuration;changed["baseUrl"]=json!(format!("{}/different",service.url));core.call("providers.save",changed).unwrap();
        assert_eq!(core.provider("discovered-model").unwrap()["hasKey"],false);
        core.call("providers.secret.set",json!({"id":"discovered-model","value":"synthetic-test-key"})).unwrap();
        assert_eq!(core.call("providers.chat",request).unwrap()["category"],"unsupported");
    }

    #[test]
    fn keys_stay_in_the_credential_store_and_out_of_everything_else() {
        let (temp, core) = core();
        let model = serve(|request| {
            assert!(request.to_lowercase().contains("authorization: bearer sk-test-secret-value"));
            assert!(request.contains("\"model\":\"small-model\""));
            (200, json!({"choices":[{"message":{"content":" 模型译文 "}}]}).to_string())
        });
        assert!(core.call("providers.save", json!({"id":"my-model","type":"openai-compatible","name":"本地模型","baseUrl":"http://example.com/v1","defaultModel":"m"})).unwrap_err().contains("HTTPS"));
        assert!(core.call("providers.save", json!({"id":"my-model","type":"openai-compatible","name":"sk-live-pasted-key","baseUrl":model.url,"defaultModel":"m"})).unwrap_err().contains("疑似密钥"));
        assert!(core.call("providers.save", json!({"id":"Bad Id","type":"openai-compatible","name":"x","baseUrl":model.url})).is_err());
        let saved = core.call("providers.save", json!({"id":"my-model","type":"openai-compatible","name":"本地模型","baseUrl":format!("{}/v1", model.url),"defaultModel":"small-model","capabilities":["translate","chat","files"]})).unwrap();
        assert_eq!(saved["ready"], false);
        assert_eq!(saved["missing"], json!(["密钥"]));
        assert_eq!(saved["capabilities"], json!(["translate", "chat"]));
        core.call("providers.secret.set", json!({"id":"my-model","value":"sk-test-secret-value"})).unwrap();
        let listed = core.call("providers.list", json!({})).unwrap();
        let entry = listed["items"].as_array().unwrap().iter().find(|p| p["id"] == "my-model").unwrap().clone();
        assert_eq!(entry["hasKey"], true);
        assert_eq!(entry["ready"], true);
        assert!(!listed.to_string().contains("sk-test-secret-value"));
        let tested = core.call("providers.test", json!({"id":"my-model"})).unwrap();
        assert_eq!(tested["status"], "ok");
        assert_eq!(tested["capability"], "translate");
        assert_eq!(tested["result"]["result"], "模型译文");
        // Neither the settings table, the settings API nor any file of the workspace holds it.
        assert!(!core.call("settings.get", json!({})).unwrap().to_string().contains("sk-test-secret-value"));
        drop(core);
        fn scan(dir: &std::path::Path, needle: &[u8]) -> bool {
            std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
                let path = entry.path();
                if path.is_dir() { scan(&path, needle) } else { std::fs::read(&path).map(|bytes| bytes.windows(needle.len()).any(|w| w == needle)).unwrap_or(false) }
            })
        }
        assert!(!scan(temp.path(), b"sk-test-secret-value"));
        let reopened = crate::Core::open(temp.path()).unwrap();
        // The in-memory test store does not persist; the provider configuration does.
        assert_eq!(reopened.call("providers.list", json!({})).unwrap()["items"].as_array().unwrap().iter().find(|p| p["id"] == "my-model").unwrap()["defaultModel"], "small-model");
        reopened.call("providers.secret.set", json!({"id":"my-model","value":"sk-test-secret-value"})).unwrap();
        assert_eq!(reopened.call("providers.secret.clear", json!({"id":"my-model"})).unwrap()["removed"], true);
        assert_eq!(reopened.call("providers.delete", json!({"id":"my-model"})).unwrap()["removed"], true);
        assert!(reopened.call("providers.delete", json!({"id":"mymemory"})).unwrap()["builtinKept"] == true);
        assert!(reopened.call("settings.set", json!({"key":"deeplApiKey","value":"x"})).is_err());
    }

    #[test]
    fn chat_needs_an_acknowledged_chat_provider_and_reports_failures_as_data() {
        let (_temp, core) = core();
        let service = serve(|request| {
            if request.contains("\"model\":\"broken\"") {
                return (429, json!({"error":{"message":"Rate limit reached for key sk-chat-secret-value"}}).to_string());
            }
            if request.contains("\"model\":\"long\"") {
                return (200, json!({"model":"long-2026","choices":[{"finish_reason":"length","message":{"content":[{"type":"text","text":"part one, "},{"type":"text","text":"part two"}]}}]}).to_string());
            }
            assert!(request.to_lowercase().contains("authorization: bearer sk-chat-secret-value"));
            (200, json!({"model":"base-2026","choices":[{"finish_reason":"stop","message":{"content":"  The answer.  "}}],"usage":{"prompt_tokens":12,"completion_tokens":3,"total_tokens":15}}).to_string())
        });
        let messages = json!([{"role":"system","content":"Answer briefly."},{"role":"user","content":"What is reported?"}]);
        // A translation-only provider is not a chat model.
        core.call("providers.save", json!({"id":"words","type":"openai-compatible","name":"仅翻译","baseUrl":service.url,"defaultModel":"base","capabilities":["translate"]})).unwrap();
        assert!(core.call("providers.chat", json!({"providerId":"words","messages":messages,"costAcknowledged":true})).unwrap_err().contains("未启用对话能力"));
        assert!(core.call("providers.chat", json!({"providerId":"deepl","messages":messages,"costAcknowledged":true})).unwrap_err().contains("未启用对话能力"));
        core.call("providers.save", json!({"id":"chat","type":"openai-compatible","name":"对话模型","baseUrl":service.url,"defaultModel":"base","capabilities":["chat"]})).unwrap();
        assert!(core.call("providers.chat", json!({"providerId":"chat","messages":messages,"costAcknowledged":true})).unwrap_err().contains("缺少密钥"));
        core.call("providers.secret.set", json!({"id":"chat","value":"sk-chat-secret-value"})).unwrap();
        // Spending the user's API quota needs their confirmation for the task.
        assert!(core.call("providers.chat", json!({"providerId":"chat","messages":messages})).unwrap_err().contains("需要先在界面中确认"));
        assert!(core.call("providers.chat", json!({"providerId":"chat","messages":[],"costAcknowledged":true})).is_err());
        assert!(core.call("providers.chat", json!({"providerId":"chat","messages":[{"role":"tool","content":"x"}],"costAcknowledged":true})).is_err());
        assert!(service.seen.lock().unwrap().is_empty(), "nothing is sent before the checks pass");
        let done = core.call("providers.chat", json!({"providerId":"chat","messages":messages,"temperature":0.2,"maxTokens":800,"costAcknowledged":true})).unwrap();
        assert_eq!(done["status"], "completed");
        assert_eq!(done["text"], "The answer.");
        assert_eq!(done["model"], "base-2026");
        assert_eq!(done["truncated"], false);
        assert_eq!(done["usage"]["totalTokens"], 15);
        assert_eq!(done["providerId"], "chat");
        let sent = service.seen.lock().unwrap().last().cloned().unwrap();
        assert!(sent.contains("\"temperature\":0.2") && sent.contains("\"max_tokens\":800"), "{sent}");
        // An answer cut off at the output limit says so.
        let long = core.call("providers.chat", json!({"providerId":"chat","model":"long","messages":messages,"costAcknowledged":true})).unwrap();
        assert_eq!(long["text"], "part one, part two");
        assert_eq!(long["truncated"], true);
        assert!(long["usage"].is_null());
        // Service failures are data with a category, and never echo the key.
        let failed = core.call("providers.chat", json!({"providerId":"chat","model":"broken","messages":messages,"costAcknowledged":true})).unwrap();
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["category"], "quota");
        assert_eq!(failed["retryable"], true);
        assert!(text(&failed, "message").contains("服务端说明") && !failed.to_string().contains("sk-chat-secret-value"));
        // A request cancelled before it starts is never sent.
        let count = service.seen.lock().unwrap().len();
        core.call("request.cancel", json!({"requestId":"run-1"})).unwrap();
        assert_eq!(core.call("providers.chat", json!({"providerId":"chat","messages":messages,"requestId":"run-1","costAcknowledged":true})).unwrap()["status"], "cancelled");
        assert_eq!(service.seen.lock().unwrap().len(), count);
        // The token is spent: the same id runs normally afterwards.
        assert_eq!(core.call("providers.chat", json!({"providerId":"chat","messages":messages,"requestId":"run-1","costAcknowledged":true})).unwrap()["status"], "completed");
        assert_eq!(core.call("providers.test", json!({"id":"chat"})).unwrap()["capability"], "chat");
    }

    #[test]
    fn the_fallback_model_is_tried_once_and_only_for_failures_another_model_may_not_share() {
        let (_temp, core) = core();
        let service = serve(|request| {
            let model = |name: &str| request.contains(&format!("\"model\":\"{name}\""));
            if model("busy") {
                (429, json!({"error":{"message":"Rate limit reached"}}).to_string())
            } else if model("retired") {
                (404, json!({"error":{"message":"The model does not exist"}}).to_string())
            } else if model("locked") {
                (401, json!({"error":{"message":"Invalid credentials"}}).to_string())
            } else {
                (200, json!({"model":"backup-2026","choices":[{"finish_reason":"stop","message":{"content":"From the backup."}}]}).to_string())
            }
        });
        let messages = json!([{"role":"user","content":"What is reported?"}]);
        let save = |default: &str, fallback: &str| core.call("providers.save", json!({"id":"chat","type":"openai-compatible","name":"对话模型","baseUrl":service.url,"defaultModel":default,"fallbackModel":fallback,"models":[default,fallback],"capabilities":["chat"]})).unwrap();
        let sent = || service.seen.lock().unwrap().len();
        let ask = |extra: Value| {
            let mut args = json!({"providerId":"chat","messages":messages,"costAcknowledged":true});
            for (name, value) in extra.as_object().unwrap() {
                args[name] = value.clone();
            }
            core.call("providers.chat", args).unwrap()
        };
        assert_eq!(save("busy", "backup")["fallbackModel"], "backup");
        // Saving the configuration again keeps the stored key.
        core.call("providers.secret.set", json!({"id":"chat","value":"sk-fallback-secret-value"})).unwrap();
        // The default model is rate limited: the fallback answers, and the result says so.
        let done = ask(json!({}));
        assert_eq!(done["status"], "completed");
        assert_eq!(done["text"], "From the backup.");
        assert_eq!(done["fallbackUsed"], true);
        assert_eq!(done["requestedModel"], "busy");
        assert_eq!(done["model"], "backup-2026");
        assert_eq!(done["primaryFailure"]["category"], "quota");
        assert_eq!(sent(), 2);
        // A model the caller named is never replaced by another one.
        let named = ask(json!({"model":"busy"}));
        assert_eq!(named["status"], "failed");
        assert!(named.get("fallbackTried").is_none());
        assert_eq!(sent(), 3);
        // A retired default model also falls back; a rejected key does not (it would fail again).
        save("retired", "backup");
        assert_eq!(ask(json!({}))["fallbackUsed"], true);
        save("locked", "backup");
        let before = sent();
        let refused = ask(json!({}));
        assert_eq!((text(&refused, "status"), text(&refused, "category")), ("failed", "auth"));
        assert_eq!(sent(), before + 1);
        // Both models fail: the failure names both attempts. Without a fallback nothing changes.
        save("busy", "retired");
        let both = ask(json!({}));
        assert_eq!(both["status"], "failed");
        assert_eq!(both["fallbackTried"], true);
        assert_eq!(both["primaryFailure"]["model"], "busy");
        save("backup", "");
        assert_eq!(ask(json!({}))["fallbackUsed"], false);
    }

    #[test]
    fn a_test_is_remembered_as_an_outcome_until_the_service_changes() {
        let (_temp, core) = core();
        let service = serve(|request| {
            if request.contains("\"model\":\"spare\"") {
                return (500, json!({"error":{"message":"spare model is down"}}).to_string());
            }
            (200, json!({"model":"main-2026","choices":[{"message":{"content":"ready"}}]}).to_string())
        });
        let entry = || core.call("providers.list", json!({})).unwrap()["items"].as_array().unwrap().iter().find(|p| p["id"] == "chat").unwrap().clone();
        core.call("providers.save", json!({"id":"chat","type":"openai-compatible","name":"对话模型","baseUrl":service.url,"defaultModel":"main","fallbackModel":"spare","capabilities":["chat"]})).unwrap();
        core.call("providers.secret.set", json!({"id":"chat","value":"sk-remembered-secret-value"})).unwrap();
        assert!(entry()["lastTest"].is_null());
        let tested = core.call("providers.test", json!({"id":"chat"})).unwrap();
        assert_eq!(tested["status"], "ok");
        assert_eq!(tested["testedModel"], "main");
        assert_eq!(tested["recorded"], true);
        let kept = entry()["lastTest"].clone();
        assert_eq!(kept["status"], "ok");
        assert_eq!(kept["capability"], "chat");
        assert_eq!(kept["model"], "main");
        assert_eq!(kept["fresh"], true);
        assert_eq!(kept["testedAt"], tested["testedAt"]);
        // Testing another model reports on that model and leaves the record alone.
        let spare = core.call("providers.test", json!({"id":"chat","model":"spare"})).unwrap();
        assert_eq!((text(&spare, "status"), text(&spare, "category")), ("failed", "service"));
        assert_eq!(spare["recorded"], false);
        assert_eq!(entry()["lastTest"]["status"], "ok");
        // Free services are tested the same way; nothing about them is assumed.
        assert!(core.call("providers.list", json!({})).unwrap()["items"].as_array().unwrap().iter().find(|p| p["id"] == "mymemory").unwrap()["lastTest"].is_null());
        // Saving one option of a built-in service keeps the name it is known by.
        assert_eq!(core.call("providers.save", json!({"id":"mymemory","email":"reader@example.org"})).unwrap()["name"], "MyMemory");
        assert_eq!(core.call("providers.save", json!({"id":"mymemory","name":"我的翻译","email":"reader@example.org"})).unwrap()["name"], "我的翻译");
        // Clearing the key, or deleting the service, forgets the test with it.
        core.call("providers.secret.clear", json!({"id":"chat"})).unwrap();
        assert!(entry()["lastTest"].is_null());
        core.call("providers.secret.set", json!({"id":"chat","value":"sk-remembered-secret-value"})).unwrap();
        core.call("providers.test", json!({"id":"chat"})).unwrap();
        core.call("providers.delete", json!({"id":"chat"})).unwrap();
        assert!(core.call("settings.get", json!({})).unwrap()["diagnosticsProviderTests"].get("chat").is_none());
    }

    #[test]
    fn a_key_is_refused_wherever_it_is_not_the_key_field() {
        let (_temp, core) = core();
        let base = json!({"id":"chat","type":"openai-compatible","name":"对话模型","baseUrl":"https://api.example.com/v1","defaultModel":"m","capabilities":["chat"]});
        let with = |name: &str, value: Value| {
            let mut args = base.clone();
            args[name] = value;
            core.call("providers.save", args)
        };
        for (field, value) in [("name", json!("sk-pasted-into-name")), ("defaultModel", json!("Bearer abcdef123456")), ("fallbackModel", json!("SK-UPPERCASE-KEY")), ("models", json!(["m", "sk-pasted-into-models"])), ("baseUrl", json!("https://api.example.com/v1?api_key=abcdef")), ("baseUrl", json!("https://api.example.com/v1?access-token=abcdef")), ("baseUrl", json!("https://api.example.com/v1?x=sk-abcdef"))] {
            let refused = with(field, value).unwrap_err();
            assert!(refused.contains("疑似密钥"), "{field}: {refused}");
        }
        assert!(with("baseUrl", json!("https://user:secret@api.example.com/v1")).unwrap_err().contains("不能包含用户名或密码"));
        // Nothing of the refused attempts was stored; ordinary parameters stay allowed.
        assert!(core.call("settings.get", json!({})).unwrap().get("apiProviders").is_none());
        assert_eq!(with("baseUrl", json!("https://example.openai.azure.com/openai/deployments/d?api-version=2026-01-01")).unwrap()["ready"], false);
        // What a service quotes back is cleaned even when it only shows part of the key.
        assert_eq!(redact_key("Incorrect API key provided: abcdefgh********wxyz.", "abcdefgh0123456789wxyz"), "Incorrect API key provided: *************.");
        assert_eq!(redact_key("rejected key abcdefgh0123456789wxyz", "abcdefgh0123456789wxyz"), "rejected key ***");
        assert_eq!(redact_key("HTTP 401 for model gpt-4o", "abcdefgh0123456789wxyz"), "HTTP 401 for model gpt-4o");
        let short_mask = redact_key("Invalid key abcd****wxyz for this account, see abcd…wxyz or abcd...wxyz", "abcdefgh0123456789wxyz");
        assert!(!short_mask.contains("abcd") && !short_mask.contains("wxyz") && short_mask.contains("for this account"), "{short_mask}");
        // The same characters in ordinary text, away from any mask, are left alone.
        assert_eq!(redact_key("abcd is a word and so is wxyz", "abcdefgh0123456789wxyz"), "abcd is a word and so is wxyz");
    }
}
