//! Summary templates: built-in defaults, the user's own templates, validation and the
//! substitution of `{{variables}}`.
//!
//! Built-in templates live in code and carry a version, so an upgrade can improve them. A
//! user edit of a built-in is stored as an override under the same id and can be dropped
//! again ("restore default"). Templates the user created are rows no upgrade touches.
//! Only the fields listed in `check` are ever stored or exported: a template file cannot
//! carry a credential.

use crate::{err, hash, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

/// Variables a prompt may use, with the description shown in the template editor.
pub(crate) const VARIABLES: [(&str, &str); 9] = [
    ("title", "文献标题"),
    ("authors", "作者"),
    ("year", "发表年份"),
    ("journal", "期刊或会议名称"),
    ("abstract", "文献库中的摘要（元数据，不是全文）"),
    ("doi", "DOI"),
    ("language", "输出语言"),
    ("evidence", "随请求提供的文献证据清单（每个阶段必填）"),
    ("researchQuestion", "研究问题"),
];
/// Only valid in the merge prompt of a `staged-merge` template, where it is required.
pub(crate) const STAGE_RESULTS: &str = "stageResults";
pub(crate) const MODES: [(&str, &str); 3] = [
    ("single", "单轮"),
    ("staged", "多轮分阶段"),
    ("staged-merge", "多轮结果整合"),
];
/// Section roles a stage can be limited to. They are the roles `context.document` assigns.
pub(crate) const FOCUS_ROLES: [(&str, &str); 7] = [
    ("abstract", "摘要"),
    ("introduction", "引言与背景"),
    ("method", "方法与模型"),
    ("results", "结果与讨论"),
    ("conclusion", "结论"),
    ("appendix", "附录"),
    ("other", "其他章节"),
];
pub(crate) const DEFAULT_TEMPLATE: &str = "builtin-quick";
pub(crate) const MIN_EVIDENCE_CHARS: u64 = 2_000;
pub(crate) const MAX_EVIDENCE_CHARS: u64 = 200_000;
/// Enough for most journal papers including their appendices to be read without cuts.
pub(crate) const DEFAULT_EVIDENCE_CHARS: u64 = 100_000;
const FOCUS_NOTE: &str = "章节的归类依据全文的章节结构：带编号的小节随其所属的一级章节，无法归类的正文章节会同时提供给“方法与模型”和“结果与讨论”，图表标题随“结果与讨论”提供。指定的章节在某篇文献中都没有识别到时，这一步会读取全部章节并注明。";
const MAX_STEPS: usize = 8;
const MAX_PROMPT_CHARS: usize = 12_000;
const MAX_TEMPLATE_CHARS: usize = 60_000;
const MAX_IMPORT_BYTES: usize = 512 * 1024;
const EXPORT_FORMAT: &str = "research-workbench.summary-templates";

#[cfg(test)]
#[path = "template_agent_edit_tests.rs"]
mod agent_edit_tests;

pub(crate) enum Piece {
    Text(String),
    Variable(String),
}

/// Splits prompt text into literal text and `{{variable}}` placeholders.
pub(crate) fn scan(source: &str) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut rest = source;
    while let Some(open) = rest.find("{{") {
        if open > 0 {
            pieces.push(Piece::Text(rest[..open].to_string()));
        }
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            return Err("“{{”没有对应的“}}”。变量写作 {{title}}；需要连续书写两个花括号时请在中间加空格。".into());
        };
        let name = after[..close].trim();
        if name.is_empty() {
            return Err("“{{}}”中缺少变量名。".into());
        }
        if !name.chars().all(|c| c.is_ascii_alphanumeric()) || !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            let shown: String = name.chars().take(40).collect();
            return Err(format!("“{{{{{shown}}}}}”不是有效的变量写法：变量名只能由字母和数字组成。需要连续书写两个花括号时请在中间加空格。"));
        }
        pieces.push(Piece::Variable(name.to_string()));
        rest = &after[close + 2..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_string()));
    }
    Ok(pieces)
}

/// Replaces every placeholder. A variable without a value is a programming error upstream,
/// reported instead of being sent to a model as a literal `{{name}}`.
pub(crate) fn render(source: &str, values: &BTreeMap<String, String>) -> CoreResult<String> {
    let mut out = String::new();
    for piece in scan(source).map_err(|e| format!("总结模板：{e}"))? {
        match piece {
            Piece::Text(literal) => out.push_str(&literal),
            Piece::Variable(name) => match values.get(&name) {
                Some(value) => out.push_str(value),
                None => return Err(format!("总结模板：变量 {{{{{name}}}}} 没有可用的值")),
            },
        }
    }
    Ok(out)
}

fn issue(code: &str, field: &str, message: impl Into<String>) -> Value {
    json!({"code":code,"field":field,"message":message.into()})
}

/// True for text that looks like a pasted credential. Templates are exported and shared.
/// A key is a long run of letters and digits after a known prefix; hyphenated English
/// phrases such as "risk-informed-decision-making" contain no digit and are left alone.
fn looks_like_secret(value: &str) -> bool {
    let lower = value.to_lowercase();
    for marker in ["sk-", "bearer ", "api_key=", "apikey=", "api-key:"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(marker) {
            let begin = from + at;
            let start = begin + marker.len();
            let boundary = lower[..begin].chars().next_back().map_or(true, |c| !c.is_ascii_alphanumeric());
            let run: String = lower[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
            if boundary && run.len() >= 20 && run.chars().any(|c| c.is_ascii_digit()) && run.chars().any(|c| c.is_ascii_alphabetic()) {
                return true;
            }
            from = start;
        }
    }
    false
}

pub(crate) struct Checked {
    /// The template reduced to the fields that are stored. `Null` when it is not an object.
    pub(crate) template: Value,
    pub(crate) errors: Vec<Value>,
    pub(crate) warnings: Vec<Value>,
    /// `{used, unknown, missingRequired}` for the editor.
    pub(crate) variables: Value,
}

struct PromptCheck<'a> {
    errors: &'a mut Vec<Value>,
    used: &'a mut Vec<String>,
    unknown: &'a mut Vec<String>,
    missing: &'a mut Vec<String>,
}

impl PromptCheck<'_> {
    fn prompt(&mut self, prompt: &str, field: &str, label: &str, merge: bool) {
        if prompt.trim().is_empty() {
            self.errors.push(issue("format", field, format!("{label}的提示词不能为空")));
            return;
        }
        let length = prompt.chars().count();
        if length > MAX_PROMPT_CHARS {
            self.errors.push(issue("too-long", field, format!("{label}的提示词有 {length} 个字符，超过 {MAX_PROMPT_CHARS} 的上限")));
        }
        if looks_like_secret(prompt) {
            self.errors.push(issue("secret", field, format!("{label}的提示词中有疑似密钥的内容。模板会被导出和分享，不能包含密钥。")));
        }
        let pieces = match scan(prompt) {
            Ok(pieces) => pieces,
            Err(message) => {
                self.errors.push(issue("format", field, format!("{label}：{message}")));
                return;
            }
        };
        let required = if merge { STAGE_RESULTS } else { "evidence" };
        let mut has_required = false;
        for piece in pieces {
            let Piece::Variable(name) = piece else { continue };
            has_required |= name == required;
            if !self.used.contains(&name) {
                self.used.push(name.clone());
            }
            let known = VARIABLES.iter().any(|(known, _)| *known == name);
            if merge && name == "evidence" {
                self.errors.push(issue("unknown-variable", field, format!("{label}不会收到文献证据，不能使用 {{{{evidence}}}}；它只整合各阶段的结果（{{{{{STAGE_RESULTS}}}}}）。")));
            } else if !merge && name == STAGE_RESULTS {
                self.errors.push(issue("unknown-variable", field, format!("{{{{{STAGE_RESULTS}}}}} 只能用在“多轮结果整合”的整合提示词中。")));
            } else if !known && !(merge && name == STAGE_RESULTS) {
                let hint = VARIABLES.iter().find(|(known, _)| known.eq_ignore_ascii_case(&name)).map(|(known, _)| format!("（是否想写 {{{{{known}}}}}？）")).unwrap_or_default();
                self.errors.push(issue("unknown-variable", field, format!("{label}使用了未知变量 {{{{{name}}}}}{hint}")));
                if !self.unknown.contains(&name) {
                    self.unknown.push(name);
                }
            }
        }
        if !has_required {
            let why = if merge { "整合提示词需要它来放入各阶段的结果" } else { "它告诉模型本次提供了哪些文献证据" };
            self.errors.push(issue("missing-variable", field, format!("{label}缺少必要变量 {{{{{required}}}}}：{why}。")));
            if !self.missing.contains(&required.to_string()) {
                self.missing.push(required.to_string());
            }
        }
    }
}

/// Normalises a template the user typed or imported and reports every problem at once.
pub(crate) fn check(input: &Value) -> Checked {
    let mut errors: Vec<Value> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    if !input.is_object() {
        errors.push(issue("format", "", "模板格式错误：需要一个 JSON 对象"));
        return Checked { template: Value::Null, errors, warnings, variables: json!({"used":[],"unknown":[],"missingRequired":[]}) };
    }
    let name = text(input, "name").trim().to_string();
    if name.is_empty() {
        errors.push(issue("format", "name", "模板需要名称"));
    } else if name.chars().count() > 80 {
        errors.push(issue("too-long", "name", "模板名称不超过 80 个字符"));
    }
    let description = text(input, "description").trim().to_string();
    if description.chars().count() > 400 {
        errors.push(issue("too-long", "description", "模板说明不超过 400 个字符"));
    }
    if looks_like_secret(&name) || looks_like_secret(&description) {
        errors.push(issue("secret", "name", "模板名称或说明中有疑似密钥的内容"));
    }
    let mode = match text(input, "mode") {
        "" => "single",
        mode => mode,
    };
    let mode_known = MODES.iter().any(|(known, _)| *known == mode);
    if !mode_known {
        errors.push(issue("format", "mode", "总结模式只能是 single（单轮）、staged（多轮分阶段）或 staged-merge（多轮结果整合）"));
    }
    let language = text(input, "language").trim().to_string();
    if language.chars().count() > 40 {
        errors.push(issue("too-long", "language", "输出语言不超过 40 个字符"));
    }
    let mut max_characters = Value::Null;
    if !input["maxCharacters"].is_null() {
        match input["maxCharacters"].as_u64() {
            Some(n) if (MIN_EVIDENCE_CHARS..=MAX_EVIDENCE_CHARS).contains(&n) => max_characters = json!(n),
            Some(n) if n > MAX_EVIDENCE_CHARS => errors.push(issue("context-too-long", "maxCharacters", format!("证据篇幅上限 {n} 个字符超过了 {MAX_EVIDENCE_CHARS}，上下文过长"))),
            _ => errors.push(issue("format", "maxCharacters", format!("证据篇幅上限需要是 {MIN_EVIDENCE_CHARS} 到 {MAX_EVIDENCE_CHARS} 之间的整数"))),
        }
    }

    // A hand-written single-round template may give `prompt` instead of a one-item `steps`.
    let mut raw_steps = input["steps"].as_array().cloned().unwrap_or_default();
    if raw_steps.is_empty() && input["prompt"].is_string() {
        raw_steps.push(json!({"title":text(input, "name"),"prompt":input["prompt"]}));
    }
    if !input["steps"].is_null() && !input["steps"].is_array() {
        errors.push(issue("format", "steps", "steps 需要是数组"));
    }
    if raw_steps.is_empty() {
        errors.push(issue("format", "steps", "模板至少需要一个步骤"));
    } else if raw_steps.len() > MAX_STEPS {
        errors.push(issue("too-long", "steps", format!("步骤不超过 {MAX_STEPS} 个")));
    } else if mode == "single" && raw_steps.len() != 1 {
        errors.push(issue("format", "steps", "单轮模式只能有一个步骤；多个步骤请选择多轮模式"));
    } else if mode_known && mode != "single" && raw_steps.len() < 2 {
        errors.push(issue("format", "steps", "多轮模式至少需要两个阶段"));
    }
    let mut steps: Vec<Value> = Vec::new();
    let mut total = 0usize;
    let mut checker = PromptCheck { errors: &mut errors, used: &mut used, unknown: &mut unknown, missing: &mut missing };
    for (index, raw) in raw_steps.iter().take(MAX_STEPS).enumerate() {
        let field = format!("steps[{index}]");
        let label = format!("第 {} 步", index + 1);
        if !raw.is_object() {
            checker.errors.push(issue("format", &field, format!("{label}需要是对象")));
            continue;
        }
        let mut step_id = text(raw, "id").trim().to_string();
        // "merge" is the id of the merge step of a `staged-merge` run.
        let valid_id = !step_id.is_empty() && step_id != "merge" && step_id.len() <= 24 && step_id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid_id || steps.iter().any(|s: &Value| text(s, "id") == step_id) {
            step_id = format!("s{}", index + 1);
            let mut suffix = 1;
            while steps.iter().any(|s: &Value| text(s, "id") == step_id) {
                suffix += 1;
                step_id = format!("s{}-{suffix}", index + 1);
            }
        }
        let mut title = text(raw, "title").trim().to_string();
        if title.is_empty() {
            if mode == "single" {
                title = "总结".into();
            } else {
                checker.errors.push(issue("format", &format!("{field}.title"), format!("{label}需要阶段标题")));
            }
        } else if title.chars().count() > 60 {
            checker.errors.push(issue("too-long", &format!("{field}.title"), format!("{label}的标题不超过 60 个字符")));
        }
        let prompt = text(raw, "prompt").to_string();
        total += prompt.chars().count();
        checker.prompt(&prompt, &format!("{field}.prompt"), &label, false);
        let mut focus: Vec<String> = Vec::new();
        if !raw["focus"].is_null() && !raw["focus"].is_array() {
            checker.errors.push(issue("format", &format!("{field}.focus"), format!("{label}的章节范围需要是数组")));
        }
        for role in raw["focus"].as_array().into_iter().flatten() {
            match role.as_str().filter(|role| FOCUS_ROLES.iter().any(|(known, _)| known == role)) {
                Some(role) if !focus.iter().any(|f| f == role) => focus.push(role.to_string()),
                Some(_) => {}
                None => checker.errors.push(issue("format", &format!("{field}.focus"), format!("{label}的章节范围中有无效的值 {role}"))),
            }
        }
        steps.push(json!({"id":step_id,"title":title,"prompt":prompt,"focus":focus}));
    }
    let mut merge = Value::Null;
    if mode == "staged-merge" {
        let raw = &input["merge"];
        let prompt = text(raw, "prompt").to_string();
        total += prompt.chars().count();
        let title = match text(raw, "title").trim() {
            "" => "整合".to_string(),
            title => title.chars().take(60).collect(),
        };
        if !raw.is_object() {
            checker.errors.push(issue("format", "merge", "“多轮结果整合”需要整合提示词"));
        } else {
            checker.prompt(&prompt, "merge.prompt", "整合步骤", true);
        }
        merge = json!({"title":title,"prompt":prompt});
    }
    if total > MAX_TEMPLATE_CHARS {
        errors.push(issue("too-long", "steps", format!("全部提示词共 {total} 个字符，超过 {MAX_TEMPLATE_CHARS} 的上限")));
    }
    if errors.is_empty() {
        if !used.iter().any(|name| name == "title") {
            warnings.push(issue("recommended-variable", "steps", "建议在提示词中使用 {{title}}，让模型知道正在总结哪篇文献。"));
        }
        let budget = max_characters.as_u64().unwrap_or(DEFAULT_EVIDENCE_CHARS) as usize;
        let unfocused = steps.iter().filter(|s| s["focus"].as_array().is_some_and(Vec::is_empty)).count();
        if unfocused > 1 && unfocused * budget > 300_000 {
            warnings.push(issue("context-volume", "steps", format!("有 {unfocused} 个阶段没有限定章节范围，每个阶段都会发送全部证据（每次最多约 {budget} 个字符）。可以为阶段选择章节范围，或调低证据篇幅上限。")));
        }
    }
    let template = json!({"name":name,"description":description,"mode":mode,"language":language,"maxCharacters":max_characters,"steps":steps,"merge":merge});
    Checked { template, errors, warnings, variables: json!({"used":used,"unknown":unknown,"missingRequired":missing}) }
}

pub(super) fn messages(issues: &[Value]) -> String {
    let mut shown: Vec<String> = issues.iter().take(4).map(|i| text(i, "message").to_string()).collect();
    if issues.len() > 4 {
        shown.push(format!("另有 {} 个问题", issues.len() - 4));
    }
    shown.join("；")
}

/// Identifies the wording of a template, so a result can say exactly what produced it.
pub(crate) fn fingerprint(template: &Value) -> String {
    let steps: Vec<Value> = template["steps"].as_array().into_iter().flatten().map(|s| json!([s["title"], s["prompt"], s["focus"]])).collect();
    let canonical = json!([template["mode"], steps, template["merge"]["title"], template["merge"]["prompt"], template["maxCharacters"], template["language"]]);
    hash(canonical.to_string().as_bytes())[..16].to_string()
}

/// Model calls one paper costs with this template.
pub(crate) fn calls(template: &Value) -> usize {
    template["steps"].as_array().map(Vec::len).unwrap_or(0) + usize::from(text(template, "mode") == "staged-merge")
}

fn is_builtin_id(id: &str) -> bool {
    id.starts_with("builtin-")
}

fn step(id: &str, title: &str, focus: &[&str], prompt: &str) -> Value {
    json!({"id":id,"title":title,"focus":focus,"prompt":prompt})
}

/// The six templates that ship with the workbench. Raise `version` whenever the wording of
/// one changes; overrides made by the user are kept and flagged as based on an older version.
pub(crate) fn builtins() -> Vec<Value> {
    vec![
        json!({
            "id":"builtin-quick","version":2,"name":"快速阅读摘要","mode":"single",
            "description":"一次模型调用，约 500 字，帮助判断这篇文献是否值得细读。",
            "steps":[step("s1", "快速阅读摘要", &[], "请为下面这篇文献写一份便于快速判断是否值得细读的中文阅读摘要。读者有领域通用基础，但不熟悉这个小方向。\n\n文献：{{title}}\n作者：{{authors}}（{{year}}）\n期刊/会议：{{journal}}　DOI：{{doi}}\n我的研究问题：{{researchQuestion}}\n\n{{evidence}}\n\n开头用一段话概括研究问题、核心方法与主要发现，再用 Markdown 小标题写：研究问题与动机、方法如何工作、主要结果、局限与适用范围、与我的研究问题的关系。全文约 500 字。先把论文讲清楚，不寒暄、不重复任务，不逐段加内容类型标签。数值与单位按证据转写，缺少的数据不补造；只有影响理解的具体缺口需要简短说明。没有指定研究问题时省略最后一项。")],
        }),
        json!({
            "id":"builtin-detailed","version":2,"name":"详细论文分析","mode":"staged",
            "description":"原文章节用于内部连续读取，长文按步分块；最终按基本信息、整体概括、方法、实验、结果、局限、启发、术语和一句话总结九节整合。实际调用次数在检查文献后显示。",
            "steps":[
                step("background", "研究背景与问题", &["abstract", "introduction"], "阅读文献《{{title}}》（{{authors}}，{{year}}，{{journal}}）的下列证据，分析它的研究背景与问题。\n\n{{evidence}}\n\n请说明：\n- 所属领域，以及作者指出的已有工作的不足；\n- 本文要回答的具体问题或要验证的假设；\n- 作者声明的贡献，逐条列出；\n- 与研究问题“{{researchQuestion}}”的关联。"),
                step("method", "方法与模型", &["method"], "依据下列证据，说明文献《{{title}}》采用的方法。\n\n{{evidence}}\n\n请依次写出：\n- 总体技术路线，按步骤列出；\n- 关键模型、算法或理论，以及各自的输入、输出与核心假设；\n- 重要公式：保留 LaTeX 原样，并用一句话解释每个符号的含义；\n- 实现细节：数据、参数设置、软件或硬件，只写证据中出现的。"),
                step("results", "实验与结果", &["results"], "依据下列证据，整理文献《{{title}}》的实验设计与结果。\n\n{{evidence}}\n\n请写出：\n- 实验或算例的设置：对象、数据来源、对比方法、评价指标；\n- 主要结果：用表格列出“指标 | 数值与单位 | 对比对象 | 证据编号”，数值按原文转写；\n- 作者对结果的解释；\n- 结果是否足以支持作者的主张，哪些主张的证据不足。"),
                step("conclusion", "结论、贡献与局限", &["abstract", "conclusion"], "依据下列证据，总结文献《{{title}}》的结论并评价其局限。\n\n{{evidence}}\n\n请写出：\n- 作者的结论，逐条列出；\n- 作者明确承认的局限与提出的后续工作；\n- 你认为仍然存在的问题或值得追问之处；\n- 对研究问题“{{researchQuestion}}”可以借鉴的做法，以及需要谨慎对待的地方。"),
            ],
        }),
        json!({
            "id":"builtin-journal-club","version":1,"name":"组会文献汇报","mode":"staged-merge",
            "description":"先分三个阶段阅读，再整合成约 10 分钟的组会汇报提纲。",
            "steps":[
                step("motivation", "背景与动机", &["abstract", "introduction"], "为组会汇报准备材料。阅读文献《{{title}}》（{{authors}}，{{year}}，{{journal}}）的下列证据。\n\n{{evidence}}\n\n请提炼：研究背景、要解决的问题、为什么值得做，以及作者声明的贡献。每条用一两句话，便于放进幻灯片。"),
                step("method", "方法要点", &["method"], "为组会汇报准备材料。阅读文献《{{title}}》关于方法的下列证据。\n\n{{evidence}}\n\n请提炼：方法的整体流程（3–6 步）、最关键的一到两个模型或公式（保留 LaTeX 原样）、它与常见做法的区别（只写作者自己指出的区别）。"),
                step("findings", "关键结果与讨论", &["results", "conclusion"], "为组会汇报准备材料。阅读文献《{{title}}》关于结果与结论的下列证据。\n\n{{evidence}}\n\n请提炼：最值得展示的 2–4 项结果（数值与单位按原文转写，并注明出自哪张图或表，证据没有说明时写未找到）、作者的结论，以及作者承认的局限。"),
            ],
            "merge":{"title":"汇报提纲","prompt":"下面是对文献《{{title}}》（{{authors}}，{{year}}，{{journal}}）分阶段阅读得到的结果：\n\n{{stageResults}}\n\n请把它们整合成一份组会文献汇报提纲。听众是了解领域背景的课题组同学，汇报时长约 10 分钟：\n1. **开场（1 页）**：文献信息与一句话结论；\n2. **背景与问题（1–2 页）**；\n3. **方法（2–3 页）**：每页给出标题与 3–4 个要点；\n4. **结果（2–3 页）**：每页说明要展示的图表或数据，以及要强调的结论；\n5. **评价与讨论（1 页）**：优点、局限、可以追问的问题；\n6. **与本组工作的关系（1 页）**：结合研究问题“{{researchQuestion}}”。\n每个要点保留阶段结果中的证据编号。"},
        }),
        json!({
            "id":"builtin-method","version":1,"name":"方法与模型拆解","mode":"single",
            "description":"只读取摘要与方法章节，把方法拆解到可以复述和尝试复现的程度。",
            "steps":[step("s1", "方法与模型拆解", &["abstract", "method"], "请拆解文献《{{title}}》（{{authors}}，{{year}}）的方法与模型，目标是让读者能够复述并尝试复现。\n\n{{evidence}}\n\n请按以下结构输出：\n1. **问题的形式化**：输入、输出、目标函数或待估计量；\n2. **方法流程**：编号步骤，每步说明做什么、依据什么；\n3. **模型与公式**：逐个列出关键公式（保留 LaTeX 原样），解释符号、假设与适用条件；\n4. **参数与设置**：需要设定或标定的参数及其取值；\n5. **与常见做法的差别**：只写作者自己指出的差别；\n6. **复现要点与疑问**：复现时需要、但证据中缺少的信息。")],
        }),
        json!({
            "id":"builtin-results","version":1,"name":"实验数据与结果提取","mode":"single",
            "description":"只读取方法与结果章节，把实验设置和数值结果整理成表格，便于后续核对。",
            "steps":[step("s1", "实验数据与结果提取", &["method", "results"], "请从文献《{{title}}》的证据中提取实验数据与结果，用于后续整理成证据表。\n\n{{evidence}}\n\n输出要求：\n1. **实验/算例清单**：每个实验一行，写明对象、条件与数据规模；\n2. **结果表**：Markdown 表格，列为“实验 | 指标 | 数值 | 单位 | 对比基线 | 证据编号”。只填写证据中出现的数值，不换算、不四舍五入，缺失的单元格填“未找到”；\n3. **图表线索**：证据中提到的图、表编号及其说明的内容；\n4. **不确定之处**：数值来源含糊、单位不明或证据被截断的地方。")],
        }),
        json!({
            "id":"builtin-critique","version":1,"name":"优缺点和局限性分析","mode":"single",
            "description":"评价方法与结论的优点、不足、假设和证据强度，供决定是否采用时参考。",
            "steps":[step("s1", "优缺点和局限性分析", &[], "请对文献《{{title}}》（{{authors}}，{{year}}，{{journal}}）做优缺点与局限性分析，供决定是否采用其方法或结论时参考。\n\n{{evidence}}\n\n请输出：\n1. **主要优点**：每条说明依据的证据编号；\n2. **不足与局限**：分为“作者承认的”和“从证据可以看出的”；\n3. **假设与适用范围**：方法成立所依赖的假设，以及超出范围时可能出现的问题；\n4. **证据强度**：哪些结论有充分的实验支持，哪些只有少量算例或缺少对比；\n5. **需要追问的问题**：3–5 个；\n6. **对研究问题“{{researchQuestion}}”的启示**。")],
        }),
    ]
}

/// A template as the UI and the run preparation see it: stored fields plus what it is.
fn describe(template: &Value, builtin: Option<&Value>, overridden: bool) -> Value {
    let checked = check(template);
    let mut out = if checked.template.is_object() { checked.template } else { json!({}) };
    out["id"] = template["id"].clone();
    out["version"] = json!(template["version"].as_u64().unwrap_or(1));
    out["builtin"] = json!(builtin.is_some());
    out["overridden"] = json!(overridden);
    out["builtinVersion"] = builtin.map(|b| b["version"].clone()).unwrap_or(Value::Null);
    out["builtinUpdateAvailable"] = json!(overridden && builtin.is_some_and(|b| b["version"].as_u64() > template["basedOnBuiltinVersion"].as_u64()));
    out["createdAt"] = template["createdAt"].clone();
    out["updatedAt"] = template["updatedAt"].clone();
    out["fingerprint"] = json!(fingerprint(&out));
    out["calls"] = json!(calls(&out));
    out["modeLabel"] = json!(MODES.iter().find(|(id, _)| *id == text(&out, "mode")).map(|(_, label)| *label).unwrap_or("未知模式"));
    out["issues"] = json!(checked.errors);
    out["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&out));
    out
}

fn export_fields(template: &Value) -> Value {
    json!({"id":template["id"],"name":template["name"],"description":template["description"],"mode":template["mode"],"language":template["language"],"maxCharacters":template["maxCharacters"],"steps":template["steps"],"merge":template["merge"],"version":template["version"]})
}

fn template_history(db: &Connection, template_id: &str) -> CoreResult<Vec<Value>> {
    let key = format!("summaryTemplateHistory:{template_id}");
    let stored: Option<String> = db.query_row("SELECT value FROM settings WHERE key=?1", [&key], |row| row.get(0))
        .optional().map_err(|error| err("模板版本读取", error))?;
    match stored {
        None => Ok(Vec::new()),
        Some(raw) => {
            let history = serde_json::from_str::<Vec<Value>>(&raw).map_err(|error| err("模板版本记录无效，原记录已保留", error))?;
            let mut identities = Vec::new();
            for entry in &history {
                let valid = entry.is_object() && !text(entry, "id").is_empty() && entry["template"].is_object() && text(&entry["template"], "id") == template_id;
                if !valid || identities.iter().any(|existing| existing == text(entry, "id")) {
                    return Err("模板版本记录结构无效，当前模板与原历史已保留。".into());
                }
                identities.push(text(entry, "id").to_string());
            }
            Ok(history)
        }
    }
}

impl Core {
    fn stored_templates(&self) -> CoreResult<Vec<Value>> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt = db.prepare("SELECT id,data FROM summary_templates ORDER BY rowid").map_err(|e| err("总结模板", e))?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("总结模板", e))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, data) = row.map_err(|e| err("总结模板", e))?;
            // A row that no longer parses is kept in the database and simply not offered.
            if let Ok(mut template) = serde_json::from_str::<Value>(&data) {
                template["id"] = json!(id);
                out.push(template);
            }
        }
        Ok(out)
    }
    fn store_template(&self, template: &Value) -> CoreResult<()> {
        self.db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .execute(
                "INSERT INTO summary_templates(id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",
                params![text(template, "id"), template.to_string(), now()],
            )
            .map_err(|e| err("总结模板保存", e))?;
        Ok(())
    }

    /// Every template that can be chosen: built-ins (or the user's override of one) first,
    /// then the user's own, each with `isDefault`.
    pub(crate) fn summary_templates(&self) -> CoreResult<Vec<Value>> {
        let stored = self.stored_templates()?;
        let builtin = builtins();
        let mut out = Vec::new();
        for builtin in &builtin {
            match stored.iter().find(|t| t["id"] == builtin["id"]) {
                Some(custom) => out.push(describe(custom, Some(builtin), true)),
                None => out.push(describe(builtin, Some(builtin), false)),
            }
        }
        // Everything else is the user's own. That includes an edited copy of a built-in which
        // a later version no longer ships: the user's wording is kept as a template of theirs.
        for custom in stored.iter().filter(|t| !builtin.iter().any(|b| b["id"] == t["id"])) {
            out.push(describe(custom, None, false));
        }
        let wanted = self.get_setting("summaryDefaultTemplate")?.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
        let default = if out.iter().any(|t| text(t, "id") == wanted) { wanted } else { DEFAULT_TEMPLATE.to_string() };
        for template in &mut out {
            template["isDefault"] = json!(text(template, "id") == default);
        }
        Ok(out)
    }
    /// One template by id; an empty id means the default template.
    pub(crate) fn summary_template(&self, id: &str) -> CoreResult<Value> {
        let all = self.summary_templates()?;
        let found = if id.is_empty() { all.into_iter().find(|t| t["isDefault"] == true) } else { all.into_iter().find(|t| text(t, "id") == id) };
        let mut template = found.ok_or_else(|| "总结模板：没有找到这个模板，它可能已被删除".to_string())?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        match template_history(&db, text(&template, "id")) {
            Ok(history) => template["history"] = json!(history),
            Err(error) => {
                template["history"] = json!([]);
                template["historyError"] = json!(error);
            }
        }
        Ok(template)
    }

    pub(super) fn templates_list(&self) -> CoreResult<Value> {
        let items = self.summary_templates()?;
        let default = items.iter().find(|t| t["isDefault"] == true).map(|t| t["id"].clone()).unwrap_or(Value::Null);
        Ok(json!({
            "items":items,
            "defaultId":default,
            "variables":VARIABLES.iter().map(|(name, label)| json!({"name":name,"label":label,"required":*name=="evidence"})).collect::<Vec<_>>(),
            "mergeVariable":{"name":STAGE_RESULTS,"label":"各阶段的结果（仅用于整合提示词，必填）"},
            "modes":MODES.iter().map(|(id, label)| json!({"id":id,"label":label})).collect::<Vec<_>>(),
            "focusRoles":FOCUS_ROLES.iter().map(|(id, label)| json!({"id":id,"label":label})).collect::<Vec<_>>(),
            "focusNote":FOCUS_NOTE,
            "limits":{"steps":MAX_STEPS,"promptCharacters":MAX_PROMPT_CHARS,"minEvidenceCharacters":MIN_EVIDENCE_CHARS,"maxEvidenceCharacters":MAX_EVIDENCE_CHARS,"defaultEvidenceCharacters":DEFAULT_EVIDENCE_CHARS},
        }))
    }
    pub(super) fn template_validate(&self, args: &Value) -> CoreResult<Value> {
        let input = if args["template"].is_object() { &args["template"] } else { args };
        let checked = check(input);
        Ok(json!({"ok":checked.errors.is_empty(),"errors":checked.errors,"warnings":checked.warnings,"variables":checked.variables,"template":checked.template}))
    }
    pub(super) fn template_save(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| err("模板保存事务", error))?;
        let record = self.template_save_in_transaction(&tx, args, None)?;
        tx.commit().map_err(|error| err("模板保存事务", error))?;
        Ok(record)
    }

    pub(crate) fn summary_template_in_transaction(&self, db: &Connection, template_id: &str) -> CoreResult<Value> {
        let builtin = builtins().into_iter().find(|template| text(template, "id") == template_id);
        let raw: Option<String> = db.query_row("SELECT data FROM summary_templates WHERE id=?1", [template_id], |row| row.get(0))
            .optional().map_err(|error| err("总结模板读取", error))?;
        let stored = raw.map(|raw| -> CoreResult<Value> {
            let mut value: Value = serde_json::from_str(&raw).map_err(|error| err("总结模板记录无效", error))?;
            if !value.is_object() { return Err("总结模板记录无效，原记录保留。".into()); }
            value["id"] = json!(template_id);
            Ok(value)
        }).transpose()?;
        let record = stored.as_ref().or(builtin.as_ref()).ok_or("没有找到总结模板。")?;
        let mut result = describe(record, builtin.as_ref(), builtin.is_some() && stored.is_some());
        let selected: Option<String> = db.query_row("SELECT value FROM settings WHERE key='summaryDefaultTemplate'", [], |row| row.get(0))
            .optional().map_err(|error| err("默认总结模板读取", error))?;
        let wanted = selected.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()).and_then(|value| value.as_str().map(str::to_string)).unwrap_or_default();
        let wanted_exists = builtins().iter().any(|template| text(template, "id") == wanted)
            || db.query_row("SELECT EXISTS(SELECT 1 FROM summary_templates WHERE id=?1)", [&wanted], |row| row.get::<_, bool>(0)).map_err(|error| err("默认模板身份", error))?;
        result["isDefault"] = json!(template_id == if wanted_exists { wanted.as_str() } else { DEFAULT_TEMPLATE });
        result["history"] = json!(template_history(db, template_id)?);
        Ok(result)
    }

    pub(crate) fn template_save_in_transaction(&self, tx: &Connection, args: &Value, create_id: Option<&str>) -> CoreResult<Value> {
        let restoring = !text(args, "restoreHistoryId").is_empty();
        let reviewed = restoring || args["agentEdit"] == true;
        if reviewed && args["confirmed"] != true {
            return Err("模板修改需要审核确认，原模板已保留。".into());
        }
        let supplied = if args["template"].is_object() { &args["template"] } else { args };
        let requested = create_id.unwrap_or_else(|| if restoring { text(args, "id") } else { text(supplied, "id") }).trim().to_string();
        if reviewed && (requested.is_empty() || args["expectedVersion"].as_u64().is_none() || args.get("expectedUpdatedAt").is_none() || text(args, "expectedFingerprint").is_empty()) {
            return Err("模板审核缺少原版本信息，请重新读取模板后生成建议。".into());
        }
        let builtin = builtins().into_iter().find(|b| text(b, "id") == requested);
        let raw: Option<String> = tx.query_row("SELECT data FROM summary_templates WHERE id=?1", [&requested], |row| row.get(0))
            .optional().map_err(|error| err("原模板读取", error))?;
        let existing = raw.map(|raw| {
            let mut template = serde_json::from_str::<Value>(&raw).map_err(|error| err("原模板无效，未覆盖", error))?;
            if !template.is_object() { return Err("原模板格式无效，未覆盖原记录。".to_string()); }
            // Older rows may omit the redundant id; the SQLite row identity is authoritative.
            template["id"] = json!(requested);
            Ok(template)
        }).transpose()?;
        if create_id.is_some() && (builtin.is_some() || existing.is_some()) {
            return Err("新模板标识已被使用，未覆盖已有模板。".into());
        }
        if create_id.is_none() && !requested.is_empty() && builtin.is_none() && existing.is_none() {
            return Err("总结模板：要修改的模板不存在。新建模板时不需要填写标识。".into());
        }
        let previous = existing.as_ref().or(builtin.as_ref());
        if let Some(previous) = previous {
            let described = describe(previous, builtin.as_ref(), existing.is_some());
            if args.get("expectedVersion").is_some_and(|expected| expected != &described["version"])
                || args.get("expectedUpdatedAt").is_some_and(|expected| expected != &described["updatedAt"])
                || args.get("expectedFingerprint").is_some_and(|expected| expected != &described["fingerprint"]) {
                return Err("模板已被其他窗口更新，未保存本次建议；请重新读取并比较差异。".into());
            }
        }
        let mut history = if requested.is_empty() { Vec::new() } else { template_history(&tx, &requested)? };
        let restored;
        let input = if restoring {
            let entry = history.iter().find(|entry| text(entry, "id") == text(args, "restoreHistoryId"))
                .ok_or("没有找到要恢复的模板版本，原模板已保留。")?;
            restored = entry["template"].clone();
            if text(&restored, "id") != requested { return Err("模板版本身份不一致，未恢复。".into()); }
            &restored
        } else { supplied };
        let checked = check(input);
        if !checked.errors.is_empty() {
            return Err(format!("总结模板：{}", messages(&checked.errors)));
        }
        let mut record = checked.template;
        // Saving a built-in without changing it must not turn it into "modified".
        if let (Some(builtin), None) = (&builtin, &existing) {
            let original = describe(builtin, Some(builtin), false);
            if fingerprint(&record) == text(&original, "fingerprint") && record["name"] == original["name"] && record["description"] == original["description"] {
                return self.summary_template_in_transaction(tx, &requested);
            }
        }
        let template_id = if requested.is_empty() { id("custom") } else { requested.clone() };
        let (version, created) = match &existing {
            Some(old) => {
                let unchanged = fingerprint(&describe(old, None, false)) == fingerprint(&record) && old["name"] == record["name"] && old["description"] == record["description"];
                (old["version"].as_u64().unwrap_or(1) + u64::from(!unchanged), old["createdAt"].clone())
            }
            None => (1, json!(now())),
        };
        record["id"] = json!(template_id);
        record["version"] = json!(version);
        record["createdAt"] = created;
        record["updatedAt"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true));
        if let Some(builtin) = &builtin {
            record["basedOnBuiltinVersion"] = builtin["version"].clone();
        }
        // The original JSON is retained with the update, including unknown legacy fields.
        if let Some(previous) = previous {
            if export_fields(previous) != export_fields(&record) {
                history.push(json!({"id":id("template-version"),"savedAt":now(),"reason":if restoring {"restore"} else if reviewed {"agent-edit"} else {"edit"},"template":previous}));
                tx.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
                    params![format!("summaryTemplateHistory:{template_id}"),serde_json::to_string(&history).map_err(|error|err("模板版本序列化",error))?,now()])
                    .map_err(|error| err("模板版本保存", error))?;
            }
        }
        tx.execute("INSERT INTO summary_templates(id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",
            params![template_id,record.to_string(),now()]).map_err(|error| err("总结模板保存", error))?;
        self.summary_template_in_transaction(tx, &template_id)
    }
    pub(super) fn template_duplicate(&self, args: &Value) -> CoreResult<Value> {
        let source = self.summary_template(text(args, "id"))?;
        let mut copy = export_fields(&source);
        let name = match text(args, "name").trim() {
            "" => format!("{} 副本", text(&source, "name")),
            name => name.to_string(),
        };
        copy["name"] = json!(name.chars().take(80).collect::<String>());
        copy["id"] = json!("");
        self.template_save(&json!({"template":copy}))
    }
    pub(super) fn template_delete(&self, args: &Value) -> CoreResult<Value> {
        let template_id = text(args, "id");
        if builtins().iter().any(|builtin| text(builtin, "id") == template_id) {
            return Err("总结模板：内置模板不能删除。修改过的内置模板可以“恢复默认”。".into());
        }
        let removed = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("DELETE FROM summary_templates WHERE id=?1", [template_id]).map_err(|e| err("总结模板删除", e))?;
        if removed == 0 {
            return Err("总结模板：没有找到这个模板".into());
        }
        if self.get_setting("summaryDefaultTemplate")?.as_ref().and_then(Value::as_str) == Some(template_id) {
            self.put_setting("summaryDefaultTemplate", &json!(DEFAULT_TEMPLATE))?;
        }
        Ok(json!({"id":template_id,"deleted":true,"note":"已生成的总结保留各自的模板名称与版本记录。"}))
    }
    /// Drops the user's override of one built-in (`{id}`) or of all of them (`{all:true}`).
    /// Templates the user created are never touched.
    pub(super) fn template_reset(&self, args: &Value) -> CoreResult<Value> {
        let ids: Vec<String> = if args["all"] == true {
            builtins().iter().map(|b| text(b, "id").to_string()).collect()
        } else {
            let template_id = text(args, "id");
            if !builtins().iter().any(|b| text(b, "id") == template_id) {
                return Err("总结模板：只有内置模板可以恢复默认".into());
            }
            vec![template_id.to_string()]
        };
        let mut restored = 0;
        {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            for template_id in &ids {
                restored += db.execute("DELETE FROM summary_templates WHERE id=?1", [template_id]).map_err(|e| err("总结模板恢复", e))?;
            }
        }
        let mut list = self.templates_list()?;
        list["restored"] = json!(restored);
        Ok(list)
    }
    pub(super) fn template_default(&self, args: &Value) -> CoreResult<Value> {
        let template = self.summary_template(text(args, "id"))?;
        if template["issues"].as_array().is_some_and(|issues| !issues.is_empty()) {
            return Err("总结模板：这个模板有未解决的问题，不能设为默认".into());
        }
        self.put_setting("summaryDefaultTemplate", &template["id"])?;
        self.templates_list()
    }

    /// `{ids?, includeBuiltin?, save?}`. Without `ids`, the user's own templates and modified
    /// built-ins. With `save:true` the JSON is also written to the workspace export folder.
    pub(super) fn template_export(&self, args: &Value) -> CoreResult<Value> {
        let wanted: Option<Vec<&str>> = args["ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_str).collect());
        let templates: Vec<Value> = self
            .summary_templates()?
            .iter()
            .filter(|t| match &wanted {
                Some(ids) => ids.contains(&text(t, "id")),
                None => t["builtin"] != true || t["overridden"] == true || args["includeBuiltin"] == true,
            })
            .map(export_fields)
            .collect();
        let document = json!({"format":EXPORT_FORMAT,"version":1,"exportedAt":now(),"application":"Research Workbench","templates":templates});
        let pretty = serde_json::to_string_pretty(&document).map_err(|e| err("总结模板导出", e))?;
        let mut out = json!({"count":templates.len(),"document":document,"text":pretty,"note":"导出文件只包含模板的名称、说明、模式、步骤与提示词，不包含任何密钥、模型配置或文献内容。"});
        if args["save"] == true {
            if templates.is_empty() {
                return Err("总结模板：没有可导出的模板。内置模板未修改时不需要导出。".into());
            }
            let path = self.output_directory("summaries")?.join(format!("{}.json", id("summary-templates")));
            fs::write(&path, &pretty).map_err(|e| err("总结模板导出", e))?;
            out["path"] = json!(path);
        }
        Ok(out)
    }
    /// `{text | document, onConflict?: "rename" | "skip" | "replace"}`. Imported templates
    /// always become the user's own templates; a file cannot replace a built-in.
    pub(super) fn template_import(&self, args: &Value) -> CoreResult<Value> {
        let document = if args["document"].is_null() {
            let raw = text(args, "text");
            if raw.trim().is_empty() {
                return Err("总结模板导入：没有内容".into());
            }
            if raw.len() > MAX_IMPORT_BYTES {
                return Err("总结模板导入：文件超过 512KB".into());
            }
            serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).map_err(|e| format!("总结模板导入：不是有效的 JSON（{e}）"))?
        } else {
            args["document"].clone()
        };
        let candidates: Vec<Value> = if let Some(list) = document.as_array() {
            list.clone()
        } else if document["templates"].is_array() {
            if text(&document, "format") != EXPORT_FORMAT || document["version"] != 1 {
                return Err("总结模板导入：文件格式或版本不受支持".into());
            }
            document["templates"].as_array().cloned().unwrap_or_default()
        } else if document.is_object() && (document["steps"].is_array() || document["prompt"].is_string()) {
            vec![document.clone()]
        } else {
            return Err("总结模板导入：格式错误，没有找到模板".into());
        };
        if candidates.is_empty() || candidates.len() > 100 {
            return Err("总结模板导入：一次可导入 1 至 100 个模板".into());
        }
        let conflict = match text(args, "onConflict") {
            "" | "rename" => "rename",
            "skip" => "skip",
            "replace" => "replace",
            _ => return Err("总结模板导入：onConflict 只能是 rename、skip 或 replace".into()),
        };
        let mut stored = self.stored_templates()?;
        let (mut imported, mut skipped, mut rejected) = (Vec::new(), Vec::new(), Vec::new());
        for (index, candidate) in candidates.iter().enumerate() {
            let checked = check(candidate);
            let shown = match text(candidate, "name").trim() {
                "" => format!("第 {} 个模板", index + 1),
                name => name.chars().take(80).collect(),
            };
            if !checked.errors.is_empty() {
                rejected.push(json!({"name":shown,"errors":checked.errors}));
                continue;
            }
            let mut record = checked.template;
            let given = text(candidate, "id").trim().to_string();
            let usable = given.starts_with("custom-") && given.len() <= 60 && given.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            let clash = usable && stored.iter().any(|t| text(t, "id") == given);
            let same_name = stored.iter().any(|t| text(t, "name") == text(&record, "name"));
            let mut template_id = if usable && !clash { given.clone() } else { format!("{}-{index}", id("custom")) };
            let mut version = 1;
            let mut created = json!(now());
            // "skip" means: do not import what is already here, by identity or by content.
            let identical = conflict == "skip" && stored.iter().any(|t| fingerprint(&describe(t, None, false)) == fingerprint(&record));
            if identical && !clash {
                skipped.push(json!({"id":given,"name":shown,"reason":"已存在内容相同的模板"}));
                continue;
            }
            if clash {
                match conflict {
                    "skip" => {
                        skipped.push(json!({"id":given,"name":shown,"reason":"已存在相同标识的模板"}));
                        continue;
                    }
                    "replace" => {
                        let old = stored.iter().find(|t| text(t, "id") == given).cloned().unwrap_or(Value::Null);
                        template_id = given.clone();
                        version = old["version"].as_u64().unwrap_or(1) + 1;
                        created = old["createdAt"].clone();
                    }
                    _ => {}
                }
            }
            if conflict != "replace" && (clash || same_name || is_builtin_id(&given)) {
                record["name"] = json!(format!("{}（导入）", text(&record, "name").chars().take(76).collect::<String>()));
            }
            record["id"] = json!(template_id);
            record["version"] = json!(version);
            record["createdAt"] = created;
            record["updatedAt"] = json!(now());
            record["importedAt"] = json!(now());
            self.store_template(&record)?;
            imported.push(json!({"id":template_id,"name":record["name"]}));
            stored.retain(|t| text(t, "id") != template_id);
            stored.push(record);
        }
        Ok(json!({"total":candidates.len(),"imported":imported,"skipped":skipped,"rejected":rejected}))
    }
}
