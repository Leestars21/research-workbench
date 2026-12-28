//! One cancellable protocol request. No routing, retry, persistence or tool execution.
//! Core owns authorization, generation checks and result storage.

use crate::providers::{base_url, join, Failure};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashSet}, future::Future, time::{Duration, Instant}};

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 256 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const MAX_ARGUMENT_BYTES: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(100);

pub(crate) struct StreamReply {
    pub(crate) text: String,
    pub(crate) tool_calls: Vec<Value>,
    pub(crate) model: Option<String>,
    pub(crate) usage: Value,
    pub(crate) finish_reason: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Protocol { OpenAi, Anthropic }

fn invalid(message: impl Into<String>) -> Failure { Failure::new("protocol", message) }
fn configuration(message: impl Into<String>) -> Failure { Failure::new("config", message) }
fn public_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 120 && !value.chars().any(char::is_control)
        && !value.to_ascii_lowercase().starts_with("sk-")
        && !value.to_ascii_lowercase().starts_with("bearer ")
}
fn protocol(provider: &Value) -> Result<Protocol, Failure> {
    let selected = provider["protocol"].as_str().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        if provider["type"] == "openai-compatible" { "openai-chat-completions" }
        else if provider["type"] == "anthropic-messages" { "anthropic-messages" }
        else { "" }
    });
    match selected {
        "openai-chat-completions" => Ok(Protocol::OpenAi),
        "anthropic-messages" => Ok(Protocol::Anthropic),
        _ => Err(Failure::new("unsupported", "当前协议没有单次流式适配器，未发送请求。")),
    }
}

fn arguments(call: &Value) -> Result<Value, Failure> {
    let value = call.get("arguments").or_else(|| call["function"].get("arguments")).cloned().unwrap_or(Value::Null);
    let parsed = if let Some(text) = value.as_str() {
        serde_json::from_str(text).map_err(|_| configuration("工具参数不是完整 JSON，未发送请求。"))?
    } else { value };
    if !parsed.is_object() { return Err(configuration("工具参数必须是对象，未发送请求。")); }
    Ok(parsed)
}
fn call_name(call: &Value) -> &str {
    call["name"].as_str().or_else(|| call["function"]["name"].as_str()).unwrap_or("")
}

/// Input messages use the existing OpenAI-shaped role/content/tool_call_id envelope.
/// Normalized StreamReply tool calls and native OpenAI function envelopes are accepted.
fn request_body(protocol: Protocol, messages: &Value, tools: Option<&Value>, options: &Value) -> Result<Value, Failure> {
    let model = options["model"].as_str().unwrap_or("");
    if !public_name(model) { return Err(configuration("请明确选择有效模型名称，未发送请求。")); }
    let messages = messages.as_array().filter(|v| !v.is_empty()).ok_or_else(|| configuration("缺少消息，未发送请求。"))?;
    if serde_json::to_vec(messages).map_or(true, |v| v.len() > 2 * 1024 * 1024) {
        return Err(configuration("本次消息超过单次发送上限。"));
    }
    let mut converted = Vec::<Value>::new();
    let mut system = Vec::<String>::new();
    for message in messages {
        let role = message["role"].as_str().unwrap_or("");
        if !matches!(role, "system" | "user" | "assistant" | "tool") {
            return Err(configuration("消息角色不受支持，未发送请求。"));
        }
        let content = match &message["content"] {
            Value::String(v) => v.clone(),
            Value::Null if role == "assistant" && message["tool_calls"].is_array() => String::new(),
            _ => return Err(configuration("G1 仅接受文本消息，图片须另行验证。")),
        };
        let calls = message["tool_calls"].as_array();
        if content.trim().is_empty() && calls.is_none_or(Vec::is_empty) {
            return Err(configuration("消息为空，未发送请求。"));
        }
        if protocol == Protocol::OpenAi {
            let mut item = json!({"role":role,"content":content});
            if role == "tool" {
                let id = message["tool_call_id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| configuration("工具结果缺少调用 ID。"))?;
                item["tool_call_id"] = json!(id);
            }
            if let Some(calls) = calls {
                if role != "assistant" { return Err(configuration("工具调用必须归属助手消息。")); }
                let mut wire = Vec::new();
                for call in calls {
                    let id = call["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| configuration("工具调用缺少 ID。"))?;
                    let name = call_name(call);
                    if !public_name(name) { return Err(configuration("工具名称无效。")); }
                    wire.push(json!({"id":id,"type":"function","function":{"name":name,"arguments":arguments(call)?.to_string()}}));
                }
                item["tool_calls"] = json!(wire);
            }
            converted.push(item);
        } else if role == "system" {
            if calls.is_some() { return Err(configuration("系统消息不能包含工具调用。")); }
            system.push(content);
        } else {
            let mut blocks = Vec::new();
            let wire_role = if role == "tool" { "user" } else { role };
            if role == "tool" {
                let id = message["tool_call_id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| configuration("工具结果缺少调用 ID。"))?;
                blocks.push(json!({"type":"tool_result","tool_use_id":id,"content":content}));
            } else {
                if !content.is_empty() { blocks.push(json!({"type":"text","text":content})); }
                if let Some(calls) = calls {
                    if role != "assistant" { return Err(configuration("工具调用必须归属助手消息。")); }
                    for call in calls {
                        let id = call["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| configuration("工具调用缺少 ID。"))?;
                        let name = call_name(call);
                        if !public_name(name) { return Err(configuration("工具名称无效。")); }
                        blocks.push(json!({"type":"tool_use","id":id,"name":name,"input":arguments(call)?}));
                    }
                }
            }
            if let Some(previous) = converted.last_mut().filter(|v| v["role"] == wire_role) {
                previous["content"].as_array_mut().unwrap().extend(blocks);
            } else { converted.push(json!({"role":wire_role,"content":blocks})); }
        }
    }
    if converted.is_empty() { return Err(configuration("缺少用户或助手消息，未发送请求。")); }
    let mut body = json!({"model":model,"messages":converted,"stream":true});
    if !system.is_empty() { body["system"] = json!(system.join("\n\n")); }
    if let Some(value) = options.get("temperature").filter(|v| !v.is_null()) {
        let upper = if protocol == Protocol::Anthropic { 1.0 } else { 2.0 };
        let value = value.as_f64().filter(|v| v.is_finite() && (0.0..=upper).contains(v)).ok_or_else(|| configuration("温度超出当前协议范围，未发送请求。"))?;
        body["temperature"] = json!(value);
    }
    let max_tokens = match options.get("maxTokens").filter(|v| !v.is_null()) {
        Some(v) => Some(v.as_u64().filter(|v| (1..=200_000).contains(v)).ok_or_else(|| configuration("输出上限无效，未发送请求。"))?),
        None if protocol == Protocol::Anthropic => Some(256),
        None => None,
    };
    if let Some(tokens) = max_tokens { body["max_tokens"] = json!(tokens); }
    if let Some(tools) = tools {
        let tools = tools.as_array().filter(|v| !v.is_empty() && v.len() <= 16).ok_or_else(|| configuration("工具定义必须为非空列表，且不超过16项。"))?;
        let mut wire = Vec::new();
        for tool in tools {
            let function = tool.get("function").unwrap_or(tool);
            let name = function["name"].as_str().unwrap_or("");
            let schema = function.get("parameters").or_else(|| function.get("input_schema")).filter(|v| v.is_object()).ok_or_else(|| configuration("工具缺少对象参数定义。"))?;
            if !public_name(name) { return Err(configuration("工具名称无效。")); }
            let description = function["description"].as_str().unwrap_or("");
            wire.push(if protocol == Protocol::OpenAi {
                json!({"type":"function","function":{"name":name,"description":description,"parameters":schema}})
            } else { json!({"name":name,"description":description,"input_schema":schema}) });
        }
        body["tools"] = json!(wire);
    }
    Ok(body)
}

async fn wait_cancellable<F: Future>(future: F, cancelled: &dyn Fn() -> bool, deadline: Instant) -> Result<F::Output, Failure> {
    // Keep the same future alive across polls. Recreating send here could bill twice.
    let mut pending = Box::pin(future);
    loop {
        if cancelled() { return Err(Failure::new("cancelled", "已停止本次请求。")); }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { return Err(Failure::new("timeout", "单次流式请求超时，未自动重发。")); }
        match tokio::time::timeout(POLL.min(remaining), pending.as_mut()).await {
            Ok(value) => return Ok(value),
            Err(_) => continue,
        }
    }
}

pub(crate) fn stream_once(provider: &Value, key: &str, messages: &Value, tools: Option<&Value>, options: &Value, cancelled: &dyn Fn() -> bool) -> Result<StreamReply, Failure> {
    stream_observed(provider, key, messages, tools, options, cancelled, &|_, _| Ok(()))
}

/// Delivers decoded SSE increments while the original request is in flight.
/// Credential-length lookbehind prevents a credential split across events leaking.
pub(crate) fn stream_observed(provider: &Value, key: &str, messages: &Value, tools: Option<&Value>, options: &Value, cancelled: &dyn Fn() -> bool, event: &dyn Fn(&str, &str) -> Result<(), Failure>) -> Result<StreamReply, Failure> {
    if cancelled() { return Err(Failure::new("cancelled", "已停止本次请求，尚未发送。")); }
    let protocol = protocol(provider)?;
    let body = request_body(protocol, messages, tools, options)?;
    let base = base_url(provider).map_err(configuration)?;
    let url = join(&base, if protocol == Protocol::OpenAi { "chat/completions" } else { "messages" }).map_err(configuration)?;
    let auth = provider["authMode"].as_str().filter(|s| !s.is_empty()).unwrap_or(if protocol == Protocol::Anthropic { "x-api-key" } else { "bearer" });
    if !matches!(auth, "bearer" | "x-api-key") { return Err(configuration("未支持此鉴权方式，未发送请求。")); }
    if key.is_empty() && provider["keyRequired"] != false { return Err(Failure::new("auth", "当前供应商缺少凭据，未发送请求。")); }
    let seconds = options.get("timeoutSeconds").filter(|v| !v.is_null()).or_else(|| provider.get("timeoutSeconds"));
    let seconds = match seconds { Some(v) => v.as_u64().filter(|v| (1..=600).contains(v)).ok_or_else(|| configuration("等待时限须为1～600秒。"))?, None => 20 };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| configuration("无法创建流式请求运行时。"))?;
    let issued = std::cell::Cell::new(false);
    let partial = std::cell::RefCell::new(String::new());
    let mut outcome = runtime.block_on(async {
        let timeout = Duration::from_secs(seconds);
        let deadline = Instant::now() + timeout;
        let mut builder = reqwest::Client::builder().use_rustls_tls().timeout(timeout)
            .connect_timeout(Duration::from_secs(8)).redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        if matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]")) { builder = builder.no_proxy(); }
        let client = builder.build().map_err(|_| configuration("无法创建单次流式客户端。"))?;
        let mut request = client.post(url).header("Accept", "text/event-stream").json(&body);
        if !key.is_empty() { request = if auth == "bearer" { request.bearer_auth(key) } else { request.header("x-api-key", key) }; }
        if protocol == Protocol::Anthropic { request = request.header("anthropic-version", "2023-06-01"); }
        let request=request.build().map_err(|_|configuration("请求或鉴权头无效，尚未发送。"))?;
        let mut response = wait_cancellable(async { event("request.starting", "")?; if cancelled(){return Err(Failure::new("cancelled","已停止本次请求，尚未发送。"));} issued.set(true); Ok::<_,Failure>(client.execute(request).await) }, cancelled, deadline).await??
            .map_err(|e| Failure::transport(&e, "模型服务"))?;
        event("request.issued", "")?;
        if response.status().is_redirection() { return Err(configuration("供应商返回重定向，已拒绝继续请求。")); }
        if response.status().as_u16() != 200 { return Err(Failure::http(response.status().as_u16(), "模型服务")); }
        let content_type = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
        if !content_type.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream") {
            return Err(invalid("供应商没有返回当前协议要求的SSE流。"));
        }
        let mut decoder = Decoder::new(protocol);
        let mut delivered = 0;
        loop {
            let chunk = wait_cancellable(response.chunk(), cancelled, deadline).await?
                .map_err(|e| Failure::transport(&e, "模型服务"))?;
            match chunk { Some(bytes) => decoder.push(&bytes)?, None => break }
            let safe = decoder.reply.text.replace(key, if key.is_empty() { "" } else { "***" });
            let mut end = safe.len().saturating_sub(key.len());
            while !safe.is_char_boundary(end) { end -= 1; }
            if end > delivered {
                if cancelled() { return Err(Failure::new("cancelled", "已停止本次请求。")); }
                event("text.delta", &safe[delivered..end])?;
                delivered = end;
                *partial.borrow_mut() = safe[..end].into();
            }
            if decoder.reply.completed { break; }
        }
        if cancelled() { return Err(Failure::new("cancelled", "已停止本次请求。")); }
        let mut result = decoder.finish()?;
        // Error messages are static; successful text still must not echo an HTTP credential.
        if !key.is_empty() {
            result.text = result.text.replace(key, "***");
            if result.tool_calls.iter().any(|call| call.to_string().contains(key)) {
                return Err(Failure::new("service", "工具响应包含凭据内容，已拒绝使用。"));
            }
        }
        if result.model.as_ref().is_some_and(|model| !key.is_empty() && model.contains(key)) { result.model = None; }
        if result.text.len() > delivered {
            event("text.delta", &result.text[delivered..])?;
            *partial.borrow_mut() = result.text.clone();
        }
        Ok(result)
    });
    if let Err(failure) = &mut outcome { failure.generation = Some(json!({"requestIssued":issued.get(),"partialText":partial.into_inner(),"completed":false})); }
    outcome
}

#[derive(Default)]
struct ToolParts { id: String, name: String, arguments: String, initial_arguments: Option<Value> }
#[derive(Clone, Copy, PartialEq)]
enum BlockKind { Text, Tool, Ignored }
struct Block { kind: BlockKind, stopped: bool }
struct Reply {
    protocol: Protocol, text: String, model: Option<String>, usage: Value,
    tools: BTreeMap<usize, ToolParts>, blocks: BTreeMap<usize, Block>,
    finish_reason: String, started: bool, completed: bool,
}
fn identity(slot: &mut String, incoming: &str) -> Result<(), Failure> {
    if incoming.is_empty() { return Ok(()); }
    if incoming.len() > 200 || incoming.chars().any(char::is_control) { return Err(invalid("流式调用标识无效。")); }
    if !slot.is_empty() && slot.as_str() != incoming { return Err(invalid("同一流式调用的标识或名称发生冲突。")); }
    *slot = incoming.to_string(); Ok(())
}
impl Reply {
    fn new(protocol: Protocol) -> Self {
        Self { protocol, text: String::new(), model: None, usage: Value::Null, tools: BTreeMap::new(), blocks: BTreeMap::new(), finish_reason: String::new(), started: false, completed: false }
    }
    fn add_text(&mut self, value: &str) -> Result<(), Failure> {
        if self.text.len() + value.len() > MAX_TEXT_BYTES { return Err(invalid("流式正文超过单次读取上限。")); }
        self.text.push_str(value); Ok(())
    }
    fn add_arguments(tool: &mut ToolParts, value: &str) -> Result<(), Failure> {
        if tool.arguments.len() + value.len() > MAX_ARGUMENT_BYTES { return Err(invalid("工具参数超过读取上限。")); }
        tool.arguments.push_str(value); Ok(())
    }
    fn set_model(&mut self, value: &Value) -> Result<(), Failure> {
        if let Some(model) = value.as_str().filter(|s| !s.is_empty()) {
            if !public_name(model) { return Err(invalid("服务报告的模型名称无效。")); }
            if self.model.as_deref().is_some_and(|old| old != model) { return Err(invalid("同一响应的服务模型标识发生变化。")); }
            self.model = Some(model.to_string());
        }
        Ok(())
    }
    fn usage(&mut self, value: &Value) {
        if let Some(incoming) = value.as_object() {
            if !self.usage.is_object() { self.usage = json!({}); }
            for key in ["prompt_tokens", "completion_tokens", "total_tokens", "input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"] {
                if let Some(value) = incoming.get(key).filter(|v| v.as_u64().is_some()) { self.usage[key] = value.clone(); }
            }
        }
    }
    fn event(&mut self, event: &str, data: &str) -> Result<(), Failure> {
        if self.completed { return Err(invalid("完成标记之后出现了新的数据。")); }
        if self.protocol == Protocol::OpenAi && data.trim() == "[DONE]" { self.completed = true; return Ok(()); }
        let value: Value = serde_json::from_str(data).map_err(|_| invalid("流式事件不是完整JSON。"))?;
        if value.get("error").is_some() || event == "error" || value["type"] == "error" { return Err(Failure::new("service", "供应商流返回错误事件。")); }
        if self.protocol == Protocol::OpenAi { self.openai(value) } else { self.anthropic(event, value) }
    }
    fn openai(&mut self, value: Value) -> Result<(), Failure> {
        if value.get("type").is_some() { return Err(invalid("OpenAI接口返回了其他协议的事件。")); }
        self.set_model(&value["model"])?; self.usage(&value["usage"]);
        let choices = value["choices"].as_array().ok_or_else(|| invalid("OpenAI事件缺少choices列表。"))?;
        if choices.len() > 1 { return Err(invalid("G1只支持单候选响应。")); }
        if let Some(choice) = choices.first() {
            if choice["index"].as_u64().is_some_and(|i| i != 0) { return Err(invalid("候选索引不匹配。")); }
            if let Some(content) = choice["delta"].get("content").filter(|v| !v.is_null()) {
                self.add_text(content.as_str().ok_or_else(|| invalid("流式正文类型无效。"))?)?;
            }
            if choice["delta"]["refusal"].as_str().is_some_and(|s| !s.is_empty()) { return Err(Failure::new("service", "供应商拒绝了测试请求。")); }
            if let Some(calls) = choice["delta"].get("tool_calls").filter(|v| !v.is_null()) {
                for call in calls.as_array().ok_or_else(|| invalid("工具事件不是列表。"))? {
                    let index = call["index"].as_u64().filter(|v| *v < 16).ok_or_else(|| invalid("工具索引无效。"))? as usize;
                    if call["type"].as_str().is_some_and(|v| v != "function") { return Err(invalid("工具类型不受支持。")); }
                    let tool = self.tools.entry(index).or_default();
                    if let Some(id) = call["id"].as_str() { identity(&mut tool.id, id)?; }
                    if let Some(name) = call["function"]["name"].as_str() { identity(&mut tool.name, name)?; }
                    if let Some(arguments) = call["function"].get("arguments").filter(|v| !v.is_null()) {
                        Self::add_arguments(tool, arguments.as_str().ok_or_else(|| invalid("工具参数片段不是文本。"))?)?;
                    }
                }
            }
            if let Some(reason) = choice["finish_reason"].as_str() { identity(&mut self.finish_reason, reason)?; }
        }
        Ok(())
    }
    fn anthropic(&mut self, event: &str, value: Value) -> Result<(), Failure> {
        let kind = value["type"].as_str().ok_or_else(|| invalid("Anthropic事件缺少type。"))?;
        if !event.is_empty() && event != kind { return Err(invalid("SSE事件名与Anthropic类型不一致。")); }
        if kind == "ping" { return Ok(()); }
        if kind == "message_start" {
            if self.started { return Err(invalid("重复的message_start。")); }
            self.started = true; self.set_model(&value["message"]["model"])?; self.usage(&value["message"]["usage"]); return Ok(());
        }
        if !self.started { return Err(invalid("Anthropic流缺少message_start。")); }
        match kind {
            "content_block_start" => {
                let index = value["index"].as_u64().filter(|v| *v < 16).ok_or_else(|| invalid("内容块索引无效。"))? as usize;
                if self.blocks.contains_key(&index) { return Err(invalid("重复的内容块。")); }
                let block = &value["content_block"];
                let kind = match block["type"].as_str().unwrap_or("") {
                    "text" => { self.add_text(block["text"].as_str().unwrap_or(""))?; BlockKind::Text },
                    "tool_use" => {
                        let mut tool = ToolParts::default();
                        identity(&mut tool.id, block["id"].as_str().unwrap_or(""))?;
                        identity(&mut tool.name, block["name"].as_str().unwrap_or(""))?;
                        if !block["input"].is_object() { return Err(invalid("工具输入必须是JSON对象。")); }
                        tool.initial_arguments = Some(block["input"].clone());
                        self.tools.insert(index, tool); BlockKind::Tool
                    },
                    "thinking" | "redacted_thinking" => BlockKind::Ignored,
                    _ => return Err(invalid("Anthropic内容块类型不受支持。")),
                };
                self.blocks.insert(index, Block { kind, stopped: false });
            }
            "content_block_delta" => {
                let index = value["index"].as_u64().ok_or_else(|| invalid("内容块索引缺失。"))? as usize;
                let block = self.blocks.get(&index).filter(|b| !b.stopped).ok_or_else(|| invalid("片段不属于活动内容块。"))?;
                let delta = &value["delta"];
                match (block.kind, delta["type"].as_str().unwrap_or("")) {
                    (BlockKind::Text, "text_delta") => self.add_text(delta["text"].as_str().ok_or_else(|| invalid("正文片段无效。"))?)?,
                    (BlockKind::Tool, "input_json_delta") => {
                        let tool = self.tools.get_mut(&index).unwrap();
                        if tool.initial_arguments.as_ref().and_then(Value::as_object).is_some_and(|v| !v.is_empty()) { return Err(invalid("完整工具输入与参数片段发生冲突。")); }
                        Self::add_arguments(tool, delta["partial_json"].as_str().ok_or_else(|| invalid("工具参数片段无效。"))?)?;
                    },
                    (BlockKind::Ignored, "thinking_delta" | "signature_delta") => {},
                    _ => return Err(invalid("内容块与片段类型不匹配。")),
                }
            }
            "content_block_stop" => {
                let index = value["index"].as_u64().ok_or_else(|| invalid("内容块索引缺失。"))? as usize;
                let block = self.blocks.get_mut(&index).filter(|b| !b.stopped).ok_or_else(|| invalid("内容块结束标识不匹配。"))?;
                block.stopped = true;
            }
            "message_delta" => {
                if let Some(reason) = value["delta"]["stop_reason"].as_str() { identity(&mut self.finish_reason, reason)?; }
                self.usage(&value["usage"]);
            }
            "message_stop" => {
                if self.blocks.values().any(|b| !b.stopped) { return Err(invalid("消息结束时仍有未完成内容块。")); }
                self.completed = true;
            }
            _ => return Err(invalid("Anthropic事件类型不受支持。")),
        }
        Ok(())
    }
    fn finish(self) -> Result<StreamReply, Failure> {
        if !self.completed { return Err(invalid("流在明确完成标记前结束，未自动重发。")); }
        let tool_finish = match self.protocol {
            Protocol::OpenAi => self.finish_reason == "tool_calls",
            Protocol::Anthropic => self.finish_reason == "tool_use",
        };
        let text_finish = match self.protocol {
            Protocol::OpenAi => self.finish_reason == "stop",
            Protocol::Anthropic => self.finish_reason == "end_turn",
        };
        if !text_finish && !tool_finish { return Err(invalid("流没有正常完成，可能达到输出上限或被服务中止。")); }
        if tool_finish && self.tools.is_empty() { return Err(invalid("工具结束标记没有对应工具调用。")); }
        if text_finish && (!self.tools.is_empty() || self.text.trim().is_empty()) { return Err(invalid("基础响应没有非空完整正文。")); }
        let mut ids = HashSet::new();
        let mut calls = Vec::new();
        for tool in self.tools.into_values() {
            if tool.id.is_empty() || !public_name(&tool.name) || !ids.insert(tool.id.clone()) { return Err(invalid("工具调用ID或名称缺失、重复。")); }
            let arguments = if tool.arguments.is_empty() {
                tool.initial_arguments.unwrap_or(Value::Null)
            } else { serde_json::from_str::<Value>(&tool.arguments).map_err(|_| invalid("工具参数没有完整收齐。"))? };
            if !arguments.is_object() { return Err(invalid("工具参数必须为JSON对象。")); }
            calls.push(json!({"id":tool.id,"name":tool.name,"arguments":arguments}));
        }
        Ok(StreamReply { text: self.text, tool_calls: calls, model: self.model, usage: self.usage, finish_reason: self.finish_reason })
    }
}

struct Decoder { pending: Vec<u8>, data: Vec<String>, event: String, total: usize, event_bytes: usize, first_line: bool, reply: Reply }
impl Decoder {
    fn new(protocol: Protocol) -> Self { Self { pending: Vec::new(), data: Vec::new(), event: String::new(), total: 0, event_bytes: 0, first_line: true, reply: Reply::new(protocol) } }
    fn push(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.total = self.total.checked_add(bytes.len()).ok_or_else(|| invalid("流长度溢出。"))?;
        if self.total > MAX_RESPONSE_BYTES { return Err(invalid("流超过单次读取上限。")); }
        self.pending.extend_from_slice(bytes);
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let mut line = self.pending.drain(..=end).collect::<Vec<_>>();
            line.pop(); if line.last() == Some(&b'\r') { line.pop(); }
            let line = std::str::from_utf8(&line).map_err(|_| invalid("流式事件不是有效UTF-8。"))?;
            let line = if self.first_line { self.first_line = false; line.strip_prefix('\u{feff}').unwrap_or(line) } else { line };
            if line.is_empty() { self.dispatch()?; continue; }
            if line.starts_with(':') { continue; }
            self.event_bytes += line.len();
            if self.event_bytes > MAX_EVENT_BYTES { return Err(invalid("单个SSE事件超过读取上限。")); }
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match name { "data" => self.data.push(value.to_string()), "event" => self.event = value.to_string(), "id" | "retry" => {}, _ => {} }
        }
        if self.pending.len() > MAX_EVENT_BYTES { return Err(invalid("单行SSE超过读取上限。")); }
        Ok(())
    }
    fn dispatch(&mut self) -> Result<(), Failure> {
        let data = std::mem::take(&mut self.data); let event = std::mem::take(&mut self.event); self.event_bytes = 0;
        if !data.is_empty() { self.reply.event(&event, &data.join("\n"))?; }
        Ok(())
    }
    fn finish(self) -> Result<StreamReply, Failure> {
        // Unframed trailing data is not an event and cannot establish completion.
        if !self.pending.is_empty() || !self.data.is_empty() { return Err(invalid("流末尾有未完整分隔的事件。")); }
        self.reply.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sse(event: &str, data: Value) -> String {
        format!("{}data: {}\r\n\r\n", if event.is_empty() { String::new() } else { format!("event: {event}\r\n") }, data)
    }
    fn parse(protocol: Protocol, bytes: &[u8], step: usize) -> Result<StreamReply, Failure> {
        let mut decoder = Decoder::new(protocol); for part in bytes.chunks(step) { decoder.push(part)?; } decoder.finish()
    }
    fn openai_text(text: &str, finish: Value) -> String {
        sse("", json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":finish}]}))
    }
    #[test]
    fn utf8_can_split_at_every_byte_and_needs_a_normal_finish() {
        let wire = openai_text("中文方差", Value::Null) + &openai_text("", json!("stop")) + "data: [DONE]\n\n";
        for step in 1..=wire.len() { let result = parse(Protocol::OpenAi, wire.as_bytes(), step).unwrap_or_else(|e| panic!("{}", e.message)); assert_eq!(result.text, "中文方差"); assert!(result.model.is_none()); }
        assert!(parse(Protocol::OpenAi, openai_text("中文", json!("stop")).as_bytes(), 1).is_err());
        assert!(parse(Protocol::OpenAi, (openai_text("", json!("stop")) + "data: [DONE]\n\n").as_bytes(), 1).is_err());
        assert!(parse(Protocol::OpenAi, (openai_text("部分", json!("length")) + "data: [DONE]\n\n").as_bytes(), 1).is_err());
    }
    #[test]
    fn openai_tool_arguments_only_parse_after_the_complete_call() {
        let first = sse("", json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"fixture.lookup","arguments":"{\"key\":"}}]}}]}));
        let second = sse("", json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"variance\"}"}}]},"finish_reason":"tool_calls"}]}));
        let wire = first.clone() + &second + "data: [DONE]\n\n";
        let reply = parse(Protocol::OpenAi, wire.as_bytes(), 1).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(reply.tool_calls, vec![json!({"id":"call-1","name":"fixture.lookup","arguments":{"key":"variance"}})]);
        let broken = first + &sse("", json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})) + "data: [DONE]\n\n";
        assert!(parse(Protocol::OpenAi, broken.as_bytes(), 1).is_err());
    }
    #[test]
    fn anthropic_text_requires_matching_blocks_and_message_stop() {
        let start = sse("message_start", json!({"type":"message_start","message":{"model":"reported","usage":{"input_tokens":3}}}));
        let block = sse("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}));
        let delta = sse("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"合成回答"}}));
        let stop = sse("content_block_stop", json!({"type":"content_block_stop","index":0}));
        let finish = sse("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}}));
        let end = sse("message_stop", json!({"type":"message_stop"}));
        let wire = start.clone() + &block + &delta + &stop + &finish + &end;
        let reply = parse(Protocol::Anthropic, wire.as_bytes(), 1).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(reply.text, "合成回答"); assert_eq!(reply.usage["input_tokens"], 3); assert_eq!(reply.usage["output_tokens"], 4);
        assert!(parse(Protocol::Anthropic, (start + &block + &delta + &finish + &end).as_bytes(), 1).is_err());
    }
    #[test]
    fn anthropic_tool_json_and_wire_conversion_preserve_call_identity() {
        let wire = sse("message_start", json!({"type":"message_start","message":{}}))
            + &sse("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool-1","name":"fixture.lookup","input":{}}}))
            + &sse("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"key\":\"方"}}))
            + &sse("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"差\"}"}}))
            + &sse("content_block_stop", json!({"type":"content_block_stop","index":0}))
            + &sse("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}))
            + &sse("message_stop", json!({"type":"message_stop"}));
        let reply = parse(Protocol::Anthropic, wire.as_bytes(), 1).unwrap_or_else(|e| panic!("{}", e.message));
        let messages = json!([{"role":"system","content":"test"},{"role":"assistant","content":"","tool_calls":reply.tool_calls},{"role":"tool","tool_call_id":"tool-1","content":"random-value"}]);
        let body = request_body(Protocol::Anthropic, &messages, None, &json!({"model":"chosen","maxTokens":32})).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(body["messages"][0]["content"][0]["input"]["key"], "方差");
        assert_eq!(body["messages"][1]["content"][0]["tool_use_id"], "tool-1"); assert_eq!(body["system"], "test");
    }
    #[test]
    fn protocol_mixing_bad_utf8_errors_and_conflicting_tool_ids_are_refused() {
        let other = sse("message_start", json!({"type":"message_start","message":{}}));
        assert!(parse(Protocol::OpenAi, other.as_bytes(), 1).is_err());
        assert!(parse(Protocol::Anthropic, openai_text("text", Value::Null).as_bytes(), 1).is_err());
        assert!(parse(Protocol::OpenAi, b"data: \xff\n\n", 1).is_err());
        assert!(parse(Protocol::Anthropic, sse("error", json!({"type":"error","error":{"message":"ignored raw error"}})).as_bytes(), 1).is_err());
        let mut decoder = Decoder::new(Protocol::OpenAi);
        decoder.push(sse("", json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"first"}]}}]})).as_bytes()).unwrap_or_else(|e| panic!("{}", e.message));
        assert!(decoder.push(sse("", json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"other"}]}}]})).as_bytes()).is_err());
    }
    #[test]
    fn invalid_request_configuration_does_not_need_a_client() {
        let messages = json!([{"role":"user","content":"synthetic"}]);
        assert!(request_body(Protocol::OpenAi, &messages, None, &json!({"model":""})).is_err());
        assert!(request_body(Protocol::Anthropic, &messages, None, &json!({"model":"chosen","temperature":1.1})).is_err());
        assert!(request_body(Protocol::OpenAi, &messages, None, &json!({"model":"chosen","maxTokens":0})).is_err());
        let mut decoder = Decoder::new(Protocol::OpenAi);
        assert!(decoder.push(&vec![b'x'; MAX_EVENT_BYTES + 1]).is_err());
    }
}
