//! Selection translation. Runs in Core, independent of the research agent: a translation
//! never opens an agent conversation and never needs one.
//!
//! Text selected in a PDF is rebuilt into paragraphs first. Formulas are replaced by opaque
//! tokens before text leaves the computer and restored afterwards; results are cached per
//! provider, language pair and text. A caller that names its request (`requestId`) can stop
//! it with `request.cancel`: the mark is checked between the requests a translation needs.

use crate::providers::{base_url, configuration_fingerprint, has_capability, join, Failure};
use crate::{err, hash, now, secrets::redact, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

/// Tables owned by this module. Additive and idempotent; see `MODULE_SCHEMAS` in lib.rs.
///
/// `translations` holds two kinds of rows: translations (key = hash) and dictionary entries
/// (key = `dict:` + hash). Both are a cache and can be deleted at any time.
pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS translations(key TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL);
";

const MAX_TEXT_CHARS: usize = 20_000;
struct ProviderTranslation { text:String, generation:Option<Value> }
const MYMEMORY_QUERY_BYTES: usize = 450;
const MYMEMORY_MAX_CHARS: usize = 5_000;
/// Cached translations kept when `translateCacheLimit` is not set, and the accepted range.
const CACHE_LIMIT: u64 = 500;
const CACHE_LIMIT_RANGE: (u64, u64) = (50, 5_000);
/// Glossary entries read from `translateGlossary`, and the longest term accepted.
const GLOSSARY_LIMIT: usize = 300;
const GLOSSARY_TERM_CHARS: usize = 80;
/// Category of a `Failure` that only says the caller cancelled the request.
const CANCELLED: &str = "cancelled";
const TRANSLATION_ROWS: &str = "key NOT LIKE 'dict:%'";
const DICTIONARY_ROWS: &str = "key LIKE 'dict:%'";

pub(crate) fn detect_language(value: &str) -> &'static str {
    let (mut cjk, mut latin) = (0usize, 0usize);
    for c in value.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3400}'..='\u{4dbf}').contains(&c) {
            cjk += 1;
        } else if c.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    if cjk == 0 && latin == 0 {
        "unknown"
    } else if cjk * 2 >= latin {
        "zh"
    } else {
        "en"
    }
}
fn language_code(kind: &str, language: &str, target: bool) -> CoreResult<&'static str> {
    Ok(match (kind, language, target) {
        ("mymemory", "en", _) => "en",
        ("mymemory", "zh", _) => "zh-CN",
        ("deepl", "en", false) => "EN",
        ("deepl", "en", true) => "EN-US",
        ("deepl", "zh", false) => "ZH",
        ("deepl", "zh", true) => "ZH-HANS",
        ("youdao", "en", _) => "en",
        ("youdao", "zh", _) => "zh-CHS",
        ("openai-compatible", "en", _) => "English",
        ("openai-compatible", "zh", _) => "Simplified Chinese",
        _ => return Err(format!("当前只支持英文与简体中文互译（收到 {language}）")),
    })
}
fn language_name(code: &str) -> &'static str {
    match code {
        "en" => "英文",
        "zh" => "简体中文",
        _ => "未识别",
    }
}
/// The provider's name for messages and results; its id when no name is stored.
fn label(provider: &Value) -> String {
    match text(provider, "name").trim() {
        "" => text(provider, "id").to_string(),
        name => name.to_string(),
    }
}
fn single_word(value: &str) -> bool {
    let trimmed = value.trim();
    (2..=40).contains(&trimmed.chars().count()) && trimmed.chars().all(|c| c.is_ascii_alphabetic() || c == '-' || c == '\'')
}

/// Chinese characters and the punctuation set with them: no space belongs between two.
fn cjk(c: char) -> bool {
    ideograph(c) || ('\u{3000}'..='\u{303f}').contains(&c) || ('\u{ff00}'..='\u{ffef}').contains(&c)
}
fn ideograph(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3400}'..='\u{4dbf}').contains(&c)
}
/// Whether the text after a blank line carries on the sentence before it. In a selection
/// that runs over a page break the blank line is the page boundary, not a paragraph end.
fn continues(previous: &str, next: &str) -> bool {
    let (Some(last), Some(first)) = (previous.chars().last(), next.chars().next()) else {
        return false;
    };
    if ".!?:;。！？：；".contains(last) {
        return false;
    }
    // Latin text goes on in lower case. Chinese has no case: an unfinished clause goes on.
    first.is_lowercase() || (",，、-".contains(last) && first.is_alphanumeric()) || (ideograph(last) && ideograph(first))
}
/// Rebuilds the paragraphs of text selected in a PDF, where every line of the page layout
/// ends in a line break. A hyphen at a line end followed by a lower-case letter is a syllable
/// break; other line ends become a space (none between Chinese characters). A blank line
/// separates paragraphs unless the sentence before it visibly continues after it.
pub(crate) fn paragraphs(value: &str) -> Vec<String> {
    let cleaned: String = value.replace("\r\n", "\n").chars().filter(|c| !matches!(c, '\u{ad}' | '\0')).map(|c| if c == '\r' { '\n' } else { c }).collect();
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let close = |current: &mut String, out: &mut Vec<String>| {
        let done = current.split_whitespace().collect::<Vec<_>>().join(" ");
        if !done.is_empty() {
            out.push(done);
        }
        current.clear();
    };
    let mut gap = false;
    for line in cleaned.split('\n') {
        let line = line.trim();
        if line.is_empty() {
            gap = true;
            continue;
        }
        if gap && !continues(&current, line) {
            close(&mut current, &mut out);
        }
        gap = false;
        let first = line.chars().next().unwrap_or(' ');
        let mut tail = current.chars().rev();
        match (tail.next(), tail.next()) {
            (None, _) => {}
            // "con-" + "straints" is one word. "Navier-" + "Stokes" and "state-of-the-" +
            // "art" keep the hyphen they are written with, and so do "p-" + "value", "3-" +
            // "dimensional" and "DNA-" + "binding": a syllable break leaves at least two
            // letters before it, the last one in lower case.
            (Some('-'), Some(before)) if before.is_alphanumeric() && first.is_alphanumeric() => {
                let word = current.trim_end_matches('-').rsplit(' ').next().unwrap_or("");
                let syllable = before.is_lowercase() && word.chars().rev().take_while(|c| c.is_alphabetic()).count() >= 2;
                if first.is_lowercase() && syllable && !word.contains('-') {
                    current.pop();
                }
            }
            (Some(last), _) if cjk(last) && cjk(first) => {}
            _ => current.push(' '),
        }
        current.push_str(line);
    }
    close(&mut current, &mut out);
    out
}

fn mathy(c: char) -> bool {
    ('\u{1d400}'..='\u{1d7ff}').contains(&c) || ('\u{2200}'..='\u{22ff}').contains(&c) || ('\u{0370}'..='\u{03ff}').contains(&c) || "±×÷∂∇√∞≈≠≤≥".contains(c)
}
fn glue(c: char) -> bool {
    c.is_ascii_digit() || " =+-−*/^_|(),.[]{}<>:'′".contains(c)
}
/// Replaces formulas with opaque tokens so a translation service cannot rewrite them.
pub(crate) fn protect_math(value: &str) -> (String, Vec<String>) {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut kept: Vec<String> = Vec::new();
    let mut i = 0;
    let token = |span: String, out: &mut String, kept: &mut Vec<String>| {
        out.push_str(&format!(" QZX{}QZ ", kept.len()));
        kept.push(span);
    };
    while i < chars.len() {
        let c = chars[i];
        // LaTeX: $...$, $$...$$, \(...\), \[...\]
        let latex_close: Option<(usize, &[char])> = if c == '$' && chars.get(i + 1) == Some(&'$') {
            Some((2, &['$', '$']))
        } else if c == '$' {
            Some((1, &['$']))
        } else if c == '\\' && chars.get(i + 1) == Some(&'(') {
            Some((2, &['\\', ')']))
        } else if c == '\\' && chars.get(i + 1) == Some(&'[') {
            Some((2, &['\\', ']']))
        } else {
            None
        };
        if let Some((open, close)) = latex_close {
            let found = (i + open..chars.len().saturating_sub(close.len() - 1)).find(|j| chars[*j..].starts_with(close));
            // "$5 to $10" is two amounts of money. As in Markdown, a formula between single
            // dollar signs has no space inside the signs and no digit after the closing one.
            let money = |end: usize| close.len() == 1 && c == '$' && (chars[i + 1].is_whitespace() || chars[end - 1].is_whitespace() || chars.get(end + 1).is_some_and(char::is_ascii_digit));
            if let Some(end) = found.filter(|end| *end > i + open && end - i <= 2000 && !money(*end)) {
                token(chars[i..end + close.len()].iter().collect(), &mut out, &mut kept);
                i = end + close.len();
                continue;
            }
        }
        if mathy(c) {
            // Extend over operators, digits and further symbols; trim trailing glue.
            let mut start = i;
            while start > 0 && (chars[start - 1].is_ascii_digit() || "(|".contains(chars[start - 1])) && out.ends_with(chars[start - 1]) {
                out.pop();
                start -= 1;
            }
            let mut end = i + 1;
            let mut last = end;
            while end < chars.len() && (mathy(chars[end]) || glue(chars[end])) {
                end += 1;
                if mathy(chars[end - 1]) || chars[end - 1].is_ascii_digit() || ")]}".contains(chars[end - 1]) {
                    last = end;
                }
            }
            token(chars[start..last].iter().collect(), &mut out, &mut kept);
            i = last;
            continue;
        }
        out.push(c);
        i += 1;
    }
    (out.split(' ').filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "), kept)
}
/// A formula token at `start`: `QZX<n>QZ` in any letter case, also with spaces a service
/// put inside it. Returns the formula index and the position after the token.
fn token_at(chars: &[char], start: usize) -> Option<(usize, usize)> {
    let letter = |at: usize, expected: char| chars.get(at).is_some_and(|c| c.eq_ignore_ascii_case(&expected));
    if !(letter(start, 'q') && letter(start + 1, 'z') && letter(start + 2, 'x')) {
        return None;
    }
    let mut at = start + 3;
    while chars.get(at) == Some(&' ') {
        at += 1;
    }
    let digits = at;
    while chars.get(at).is_some_and(char::is_ascii_digit) {
        at += 1;
    }
    if at == digits || at - digits > 4 {
        return None;
    }
    let index = chars[digits..at].iter().collect::<String>().parse().ok()?;
    while chars.get(at) == Some(&' ') {
        at += 1;
    }
    (letter(at, 'q') && letter(at + 1, 'z')).then_some((index, at + 2))
}
/// Puts the formulas back. Returns the text and how many tokens the service dropped.
///
/// A token is sent with a space on either side. The one between a token and the punctuation
/// mark that followed it is dropped again; nothing else of the translation is changed.
pub(crate) fn restore_math(translated: &str, kept: &[String]) -> (String, usize) {
    const MARKS: &str = ",.;:!?，。；：！？、";
    let chars: Vec<char> = translated.chars().collect();
    let mut out = String::with_capacity(translated.len());
    let mut seen = vec![false; kept.len()];
    let mut i = 0;
    while i < chars.len() {
        match token_at(&chars, i) {
            Some((index, end)) if index < kept.len() => {
                out.push_str(&kept[index]);
                seen[index] = true;
                i = end;
                if chars.get(i) == Some(&' ') && chars.get(i + 1).is_some_and(|next| MARKS.contains(*next)) {
                    i += 1;
                }
            }
            _ => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    let lost = seen.iter().filter(|found| !**found).count();
    (out, lost)
}

/// A glossary term for one direction: the term as it is matched (one lower-case character
/// per character), the term as the user wrote it, and what it is translated to.
struct Term {
    needle: Vec<char>,
    term: String,
    replacement: String,
}
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}
/// Replaces glossary terms by tokens that restore to the user's translation of the term, so
/// that the service cannot choose another one. English terms match whole words in any
/// letter case; Chinese terms match as written. `terms` is sorted longest first:
/// "posterior distribution" wins over "posterior". Existing formula tokens are left alone.
fn protect_terms(protected: &str, terms: &[Term], whole_words: bool, kept: &mut Vec<String>, matched: &mut Vec<(String, String)>) -> String {
    if terms.is_empty() {
        return protected.to_string();
    }
    let chars: Vec<char> = protected.chars().collect();
    let folded: Vec<char> = chars.iter().map(|c| fold(*c)).collect();
    let mut out = String::with_capacity(protected.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some((_, end)) = token_at(&chars, i) {
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }
        let starts_word = !whole_words || i == 0 || !chars[i - 1].is_alphanumeric();
        let found = terms.iter().filter(|_| starts_word).find(|term| {
            folded[i..].starts_with(&term.needle) && (!whole_words || !chars.get(i + term.needle.len()).is_some_and(|next| next.is_alphanumeric()))
        });
        match found {
            Some(term) => {
                out.push_str(&format!(" QZX{}QZ ", kept.len()));
                kept.push(term.replacement.clone());
                matched.push((term.term.clone(), term.replacement.clone()));
                i += term.needle.len();
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out.split(' ').filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}
/// Chinese is written without spaces: drops those a token left between two characters.
fn close_cjk_gaps(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    for (i, c) in chars.iter().enumerate() {
        let between = i > 0 && cjk(chars[i - 1]) && chars.get(i + 1).is_some_and(|next| cjk(*next));
        if *c != ' ' || !between {
            out.push(*c);
        }
    }
    out
}

/// One paragraph, ready to be sent: the text; the text with formulas and glossary terms as
/// tokens; what the tokens stand for; how many of them are formulas; the glossary terms
/// found; and whether anything is left for a translation service to translate.
struct Prepared {
    text: String,
    protected: String,
    kept: Vec<String>,
    formulas: usize,
    matched: Vec<(String, String)>,
    wordy: bool,
}
fn prepare(paragraph: String, terms: &[Term], whole_words: bool) -> Prepared {
    let (protected, mut kept) = protect_math(&paragraph);
    let formulas = kept.len();
    let mut matched = Vec::new();
    let protected = protect_terms(&protected, terms, whole_words, &mut kept, &mut matched);
    let token = |word: &str| word.strip_prefix("QZX").and_then(|rest| rest.strip_suffix("QZ")).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let wordy = protected.split(' ').filter(|word| !token(word)).any(|word| word.chars().any(char::is_alphabetic));
    Prepared { text: paragraph, protected, kept, formulas, matched, wordy }
}
impl Prepared {
    /// The paragraph with its tokens put back. `None` when the service dropped one.
    fn restore(&self, translated: &str, target: &str) -> Option<String> {
        let (restored, lost) = restore_math(translated, &self.kept);
        if lost > 0 {
            return None;
        }
        Some(if target == "zh" && !self.matched.is_empty() { close_cjk_gaps(&restored) } else { restored })
    }
    /// The translation of a paragraph that holds nothing but formulas, numbers and
    /// glossary terms: no service is needed for it.
    fn local(&self, target: &str) -> String {
        if self.matched.is_empty() {
            return self.text.clone();
        }
        self.restore(&self.protected, target).unwrap_or_else(|| self.text.clone())
    }
}

impl Core {
    /// Operations of this module. Returns `None` for anything it does not own.
    pub(crate) fn translate_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "translate.run" => self.translate_run(args),
            "translate.history" => self.translate_history(args),
            _ => return None,
        })
    }

    /// The client for a service at `base`. A service on this computer is reached directly
    /// and never through a proxy: the selected text and the key stay on the machine, and a
    /// service that is not running is reported as unreachable, not as the error page of a
    /// proxy. Everything else goes through the client that follows the proxy settings.
    fn service_client(&self, base: &url::Url) -> &reqwest::blocking::Client {
        if matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]")) {
            &self.local_http
        } else {
            &self.http
        }
    }
    /// One translation request to one provider. `texts` are already protected.
    pub(crate) fn provider_translate(&self, provider: &Value, body: &str, source: &str, target: &str) -> Result<String, Failure> {
        self.provider_translate_until(provider, body, source, target, "", &json!({})).map(|done|done.text)
    }
    /// As `provider_translate`. A service that takes the text in several requests stops
    /// between two of them once the request named `token` was cancelled.
    fn provider_translate_until(&self, provider: &Value, body: &str, source: &str, target: &str, token: &str, options:&Value) -> Result<ProviderTranslation, Failure> {
        let kind = text(provider, "type");
        let name = label(provider);
        let id = text(provider, "id");
        let timeout = Duration::from_secs(provider["timeoutSeconds"].as_u64().unwrap_or(20).clamp(3, 600));
        let base = base_url(provider).map_err(|e| Failure::new("config", e))?;
        let http = self.service_client(&base);
        let key = self.provider_key(id).map_err(|e| Failure::new("config", e))?;
        if provider["keyRequired"] == true && key.is_none() {
            return Err(Failure::new("auth", format!("{name} 尚未填写密钥。请在设置的“API 服务”中填写。")));
        }
        let from = language_code(kind, source, false).map_err(|e| Failure::new("unsupported", e))?;
        let to = language_code(kind, target, true).map_err(|e| Failure::new("unsupported", e))?;
        let send = |request: reqwest::blocking::RequestBuilder| -> Result<(u16, Value), Failure> {
            let response = request.timeout(timeout).send().map_err(|e| Failure::transport(&e, &name))?;
            let status = response.status().as_u16();
            let value = response.json::<Value>().unwrap_or(Value::Null);
            Ok((status, value))
        };
        let translated:Result<String,Failure>=match kind {
            "mymemory" => {
                if body.chars().count() > MYMEMORY_MAX_CHARS {
                    return Err(Failure::new("unsupported", format!("MyMemory 单次最多翻译 {MYMEMORY_MAX_CHARS} 个字符。请缩短选区，或改用其他翻译服务。")));
                }
                let mut pieces = Vec::new();
                for (index, piece) in split_for_bytes(body, MYMEMORY_QUERY_BYTES).into_iter().enumerate() {
                    // Between two requests is where a cancellation takes effect.
                    if index > 0 && self.cancelled(token) {
                        return Err(Failure::new(CANCELLED, "翻译已取消。"));
                    }
                    let mut url = join(&base, "get").map_err(|e| Failure::new("config", e))?;
                    {
                        let mut query = url.query_pairs_mut();
                        query.append_pair("q", &piece).append_pair("langpair", &format!("{from}|{to}"));
                        let email = text(provider, "email");
                        if !email.is_empty() {
                            query.append_pair("de", email);
                        }
                    }
                    let (status, value) = send(http.get(url))?;
                    // The service reports quota and length errors inside a 200 body too.
                    let reported = value["responseStatus"].as_u64().or_else(|| value["responseStatus"].as_str().and_then(|s| s.parse().ok())).unwrap_or(status as u64);
                    if status == 429 || reported == 429 {
                        return Err(Failure::new("quota", "MyMemory 今日免费额度已用尽。可在设置中填写邮箱提高额度，或改用其他翻译服务。"));
                    }
                    if status != 200 || reported != 200 {
                        return Err(Failure::new("service", format!("MyMemory 返回状态 {reported}。")));
                    }
                    let translated = value["responseData"]["translatedText"].as_str().unwrap_or("");
                    if translated.trim().is_empty() {
                        return Err(Failure::new("service", "MyMemory 返回了空译文。"));
                    }
                    pieces.push(translated.to_string());
                }
                // Chinese sentences follow each other without a space.
                Ok(pieces.join(if target == "zh" { "" } else { " " }))
            }
            "deepl" => {
                let key = key.unwrap_or_default();
                // Free-plan keys end in ":fx" and use a different host.
                let (base, http) = if text(provider, "baseUrl").is_empty() && key.ends_with(":fx") { (url::Url::parse("https://api-free.deepl.com").unwrap(), &self.http) } else { (base, http) };
                let url = join(&base, "v2/translate").map_err(|e| Failure::new("config", e))?;
                let (status, value) = send(http.post(url).header("Authorization", format!("DeepL-Auth-Key {key}")).json(&json!({"text":[body],"source_lang":from,"target_lang":to})))?;
                if status != 200 {
                    return Err(Failure::http(status, &name));
                }
                value["translations"][0]["text"].as_str().filter(|t| !t.trim().is_empty()).map(str::to_string).ok_or_else(|| Failure::new("service", "DeepL 返回了空译文。"))
            }
            "youdao" => {
                let secret = key.unwrap_or_default();
                let app = text(provider, "appId");
                if app.is_empty() {
                    return Err(Failure::new("config", "有道智云需要填写应用 ID。"));
                }
                let salt = hash(now().as_bytes())[..16].to_string();
                let time = chrono::Utc::now().timestamp().to_string();
                let sign = format!("{:x}", Sha256::digest(format!("{app}{}{salt}{time}{secret}", youdao_input(body)).as_bytes()));
                let url = join(&base, "api").map_err(|e| Failure::new("config", e))?;
                let (status, value) = send(http.post(url).form(&[("q", body), ("from", from), ("to", to), ("appKey", app), ("salt", &salt), ("sign", &sign), ("signType", "v3"), ("curtime", &time)]))?;
                if status != 200 {
                    return Err(Failure::http(status, &name));
                }
                match text(&value, "errorCode") {
                    "0" => value["translation"][0].as_str().filter(|t| !t.trim().is_empty()).map(str::to_string).ok_or_else(|| Failure::new("service", "有道返回了空译文。")),
                    "108" | "202" => Err(Failure::new("auth", "有道智云拒绝了应用 ID 或密钥（签名校验失败）。")),
                    "401" | "411" | "412" => Err(Failure::new("quota", "有道智云账户欠费或访问频率受限。")),
                    code => Err(Failure::new("service", format!("有道智云返回错误码 {code}。"))),
                }
            }
            "openai-compatible" => {
                let model = text(provider, "defaultModel");
                if model.is_empty() {
                    return Err(Failure::new("config", format!("{name} 需要设置默认模型。")));
                }
                let messages=json!([
                    {"role":"system","content":format!("You are a translation engine for scientific papers. Translate the user's text from {from} into {to}. Keep tokens such as QZX0QZ, numbers, units, citation marks and symbols exactly as they are. Do not add explanations. Output only the translation.")},
                    {"role":"user","content":body}]);
                let mut applied=options.clone();
                applied["requestedGeneration"]=options.clone();
                // Preserve the existing deterministic translation setting only when the user
                // did not request an explicit value; the request audit records the sent value.
                if applied.get("temperature").is_none(){applied["temperature"]=json!(0);}
                return self.chat_once(provider,model,&messages,&applied,timeout)
                    .map(|done|ProviderTranslation{text:text(&done,"text").to_string(),generation:Some(done["generation"].clone())})
                    .map_err(|mut failure|{if failure.message.contains("没有返回内容"){failure.message=format!("{name} 没有返回译文。");}failure});
            }
            _ => Err(Failure::new("unsupported", format!("{name} 不提供翻译。"))),
        };
        translated.map(|text|ProviderTranslation{text,generation:None})
    }
    pub(crate) fn dictionary_lookup(&self, provider: &Value, word: &str) -> Result<Value, Failure> {
        let name = label(provider);
        let base = base_url(provider).map_err(|e| Failure::new("config", e))?;
        let mut url = base.clone();
        url.path_segments_mut().map_err(|_| Failure::new("config", "词典地址无效"))?.pop_if_empty().extend(["api", "v2", "entries", "en", word.trim().to_lowercase().as_str()]);
        let response = self.service_client(&base).get(url).timeout(Duration::from_secs(12)).send().map_err(|e| Failure::transport(&e, &name))?;
        let status = response.status().as_u16();
        if status == 404 {
            return Ok(json!({"word":word,"found":false,"message":"词典中没有这个词条"}));
        }
        if status != 200 {
            return Err(Failure::http(status, &name));
        }
        let value: Value = response.json().map_err(|_| Failure::new("service", "词典返回了无法解析的内容。"))?;
        let entry = &value[0];
        let meanings = entry["meanings"].as_array().into_iter().flatten().take(4).map(|m| {
            json!({"partOfSpeech":m["partOfSpeech"],"definitions":m["definitions"].as_array().into_iter().flatten().take(3).map(|d|json!({"definition":d["definition"],"example":d["example"]})).collect::<Vec<_>>()})
        }).collect::<Vec<_>>();
        let phonetic = entry["phonetic"].as_str().or_else(|| entry["phonetics"].as_array().into_iter().flatten().find_map(|p| p["text"].as_str())).unwrap_or("");
        Ok(json!({"word":entry["word"],"found":!meanings.is_empty(),"phonetic":phonetic,"meanings":meanings,"attribution":{"license":entry["license"]["name"],"licenseUrl":entry["license"]["url"],"sourceUrls":entry["sourceUrls"]},"provider":name}))
    }

    fn translation_cache_get(&self, key: &str) -> Option<Value> {
        let data: Option<String> = self.db.lock().ok().and_then(|db| db.query_row("SELECT data FROM translations WHERE key=?1", [key], |r| r.get(0)).ok());
        data.and_then(|data| serde_json::from_str(&data).ok())
    }
    /// Stores a cache row and drops the oldest rows beyond `translateCacheLimit`.
    /// Translations and dictionary entries are counted separately.
    fn translation_cache_put(&self, key: &str, record: &Value) {
        let (least, most) = CACHE_LIMIT_RANGE;
        let limit = self.get_setting("translateCacheLimit").ok().flatten().and_then(|v| v.as_u64()).unwrap_or(CACHE_LIMIT).clamp(least, most) as i64;
        let Ok(db) = self.db.lock() else { return };
        let _ = db.execute("INSERT INTO translations(key,data,created_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET data=excluded.data,created_at=excluded.created_at", params![key, record.to_string(), now()]);
        for rows in [TRANSLATION_ROWS, DICTIONARY_ROWS] {
            let _ = db.execute(&format!("DELETE FROM translations WHERE {rows} AND key NOT IN (SELECT key FROM translations WHERE {rows} ORDER BY created_at DESC,rowid DESC LIMIT ?1)"), [limit]);
        }
    }
    /// The dictionary entry of one English word, from the cache when allowed.
    fn dictionary_entry(&self, provider_id: &str, word: &str, read: bool, write: bool) -> Result<Value, Failure> {
        let provider = self.provider(provider_id).map_err(|e| Failure::new("config", e))?;
        if !has_capability(&provider, "dictionary") {
            return Err(Failure::new("unsupported", format!("{} 不提供词典。请在翻译设置中重新选择词典服务。", label(&provider))));
        }
        let key = format!("dict:{}", hash(format!("v1\n{provider_id}\n{}", word.trim().to_lowercase()).as_bytes()));
        if read {
            if let Some(mut entry) = self.translation_cache_get(&key).map(|record| record["entry"].clone()).filter(Value::is_object) {
                entry["cached"] = json!(true);
                return Ok(entry);
            }
        }
        let entry = self.dictionary_lookup(&provider, word)?;
        if write {
            self.translation_cache_put(&key, &json!({"kind":"dictionary","word":word.trim(),"provider":provider_id,"entry":entry}));
        }
        Ok(entry)
    }
    /// The user's glossary for one direction, longest term first. An entry is
    /// `{en, zh}`: English text uses the Chinese name, Chinese text the English one.
    ///
    /// An entry with a Greek letter, a math symbol or a TeX delimiter on either side is not
    /// used: formula protection runs first and takes those characters out of the text, so
    /// the term could never match. The settings panel refuses such an entry with a message
    /// (`parseGlossary` in translate-state.ts applies the same rule).
    fn glossary_terms(&self, source: &str) -> Vec<Term> {
        let stored = self.get_setting("translateGlossary").ok().flatten();
        let usable = |term: &str| !term.is_empty() && term.chars().count() <= GLOSSARY_TERM_CHARS && !term.contains('\n') && !term.to_uppercase().contains("QZX") && !term.chars().any(|c| mathy(c) || c == '$' || c == '\\');
        let mut terms: Vec<Term> = stored
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(GLOSSARY_LIMIT)
            .filter_map(|entry| {
                let (en, zh) = (text(entry, "en").trim(), text(entry, "zh").trim());
                if !usable(en) || !usable(zh) {
                    return None;
                }
                let (term, replacement) = if source == "zh" { (zh, en) } else { (en, zh) };
                Some(Term { needle: term.chars().map(fold).collect(), term: term.to_string(), replacement: replacement.to_string() })
            })
            .collect();
        terms.sort_by(|a, b| b.needle.len().cmp(&a.needle.len()).then_with(|| a.term.cmp(&b.term)));
        terms
    }
    /// One paragraph through one provider. Returns the translation and whether the service
    /// dropped a token, in which case the paragraph was translated again unprotected.
    fn translate_paragraph(&self, provider: &Value, part: &Prepared, source: &str, target: &str, token: &str, options:&Value) -> Result<(String, bool, Option<Value>), Failure> {
        // Formulas, numbers and glossary terms only: nothing for a service to do.
        if !part.wordy {
            return Ok((part.local(target), false, None));
        }
        let raw = self.provider_translate_until(provider, &part.protected, source, target, token, options)?;
        if let Some(translated) = part.restore(&raw.text, target) {
            return Ok((translated, false, raw.generation));
        }
        // The service dropped a token: translate again without protection rather than
        // return a sentence with a formula or a term missing. The caller is told.
        if self.cancelled(token) {
            return Err(Failure::new(CANCELLED, "翻译已取消。"));
        }
        let unprotected=self.provider_translate_until(provider,&part.text,source,target,token,options)?;
        Ok((unprotected.text,true,unprotected.generation))
    }

    /// `{text, source?, target?, provider?, fallback?, force?, dictionary?, requestId?,
    /// failureDetail?}`.
    ///
    /// Returns `{status, text, translated, segments[{text,translated}], source, target,
    /// sourceName, targetName, detected, provider{id,name}, fallbackUsed, cached, dictionary,
    /// formulasProtected, glossaryApplied, warnings[], elapsedMs}`. `status` is `completed`;
    /// `partial` when a single word has a dictionary entry but could not be translated
    /// (`translated` is null); `cancelled` when `request.cancel` named this `requestId`. A
    /// failed translation is an error `翻译：…`; with `failureDetail:true` it is returned
    /// instead as `{status:"failed", category, retryable, message, code?, provider, warnings}`.
    /// Text that consists of glossary terms and formulas only is answered from the glossary
    /// (`provider.id` is `glossary`) without any request.
    pub(crate) fn translate_run(&self, args: &Value) -> CoreResult<Value> {
        let token = text(args, "requestId");
        let outcome = (||{
            if let Some(snapshot)=args.get("sourceSnapshot").filter(|v|v.is_object()){self.check_translation_source(snapshot)?;}
            let mut result=self.translate_request(args,token)?;
            if let Some(snapshot)=args.get("sourceSnapshot").filter(|v|v.is_object()){
                result["sourceSnapshot"]=snapshot.clone();
                if let Err(message)=self.check_translation_source(snapshot){
                    result["partialTranslation"]=result["translated"].clone();result["translated"]=Value::Null;
                    result["status"]=json!("failed");result["category"]=json!("config");result["code"]=json!("source-changed");result["retryable"]=json!(false);result["message"]=json!(message);
                }
            }
            Ok(result)
        })();
        // The id is spent whether the request finished, failed or was cancelled.
        self.cancel_finish(token);
        outcome
    }
    fn check_translation_source(&self,snapshot:&Value)->CoreResult<()> {
        let sha=text(snapshot,"contentSha256");
        if snapshot["contentStatus"]!="current"||sha.len()!=64||!sha.chars().all(|v|v.is_ascii_hexdigit()){
            return Err("翻译：原文版本尚未核验，请重新打开附件后再翻译。".into());
        }
        let checked=self.call("sources.check",json!({"paperId":snapshot["paperId"],"attachmentKey":snapshot["attachmentKey"],"expectedSha256":sha,"forceHash":true}))?;
        let current=&checked["snapshot"];
        let identity_matches=["libraryIdentity","libraryScope","paperId","itemKey","attachmentKey"].iter().all(|key|current[*key]==snapshot[*key]);
        if checked["usable"]!=true||current["contentSha256"]!=sha||!identity_matches{
            return Err("翻译：原附件已变化或无法访问，已有译文保留在原版本缓存中；请重新核验来源。".into());
        }
        Ok(())
    }
    fn translation_generation(&self,args:&Value)->CoreResult<Value>{
        let fields=["model","reasoningEffort","timeoutSeconds","temperature","maxTokens"];
        let defaults=self.get_setting("generationDefaults")?.unwrap_or(Value::Null);
        let overrides=self.get_setting("functionGenerationOverrides")?.unwrap_or(Value::Null);
        let mut config=json!({});
        // A shared CLI model name cannot replace a separately configured translation API.
        for key in fields.iter().filter(|key|**key!="model") {
            if let Some(value)=defaults.get(*key).filter(|v|!v.is_null()){config[*key]=value.clone();}
        }
        for key in fields {
            if let Some(value)=overrides["translate"].get(key){
                if value.is_null(){config.as_object_mut().unwrap().remove(key);}else{config[key]=value.clone();}
            }
            if let Some(value)=args.get(key).filter(|v|!v.is_null()&&v.as_str()!=Some("")){config[key]=value.clone();}
        }
        for key in ["model","reasoningEffort"] {
            if let Some(value)=config.get(key){
                let value=value.as_str().ok_or_else(||format!("翻译：参数 {key} 必须是文本。"))?;
                if value.len()>120||value.chars().any(char::is_control)||value.to_lowercase().starts_with("sk-")||value.to_lowercase().starts_with("bearer "){
                    return Err(format!("翻译：参数 {key} 无效。"));
                }
            }
        }
        if config.get("timeoutSeconds").is_some_and(|value|!value.as_u64().is_some_and(|seconds|(5..=600).contains(&seconds))){return Err("翻译：等待时限须为 5～600 秒的整数。".into());}
        config["configurationSource"]=json!(args["configurationSource"].as_str().unwrap_or("generationDefaults → functionGenerationOverrides.translate → request-or-provider-default"));
        Ok(config)
    }
    fn translate_request(&self, args: &Value, token: &str) -> CoreResult<Value> {
        let started = Instant::now();
        let elapsed = || started.elapsed().as_millis() as u64;
        let original = text(args, "text").trim();
        let generation_options=self.translation_generation(args)?;
        let length = original.chars().count();
        if length == 0 {
            return Err("翻译：没有选中文本".into());
        }
        let detail = args["failureDetail"] == true;
        let refused = |code: &str, message: String| -> CoreResult<Value> {
            if detail {
                Ok(json!({"status":"failed","code":code,"category":"unsupported","retryable":false,"message":message,"text":original,"translated":Value::Null,"provider":Value::Null,"warnings":[],"elapsedMs":elapsed()}))
            } else {
                Err(format!("翻译：{message}"))
            }
        };
        if length > MAX_TEXT_CHARS {
            return refused("text-too-long", format!("选区有 {length} 个字符，超过单次 {MAX_TEXT_CHARS} 字符的上限。请分段翻译。"));
        }
        let setting = |key: &str| self.get_setting(key).ok().flatten().and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.is_empty());
        let choose = |key: &str, setting_key: &str, fallback: &str| {
            let given = text(args, key);
            if !given.is_empty() { given.to_string() } else { setting(setting_key).unwrap_or_else(|| fallback.to_string()) }
        };
        let detected = detect_language(original);
        let mut source = choose("source", "translateSource", "auto");
        if source == "auto" {
            if detected == "unknown" {
                return refused("language-unknown", "无法识别源语言（文本中没有英文或中文字符）".into());
            }
            source = detected.to_string();
        }
        let mut target = choose("target", "translateTarget", "auto");
        if target == "auto" || target == source {
            // Reading an English paper gives Chinese, and the reverse.
            target = if source == "zh" { "en".into() } else { "zh".into() };
        }
        let provider_id = choose("provider", "translateProvider", "mymemory");
        let fallback_id = choose("fallback", "translateFallback", "");
        // With the cache switched off nothing is read and nothing is kept. `force` asks the
        // service again and replaces what was kept.
        let caching = !matches!(self.get_setting("translateCache"), Ok(Some(Value::Bool(false))));
        let read_cache = caching && args["force"] != true;
        let terms = self.glossary_terms(&source);
        let prepared: Vec<Prepared> = paragraphs(original).into_iter().map(|paragraph| prepare(paragraph, &terms, source == "en")).collect();
        // Only formulas, numbers and symbols: sending nothing and calling it a translation
        // would be a result nobody produced.
        if !prepared.iter().any(|part| part.wordy || !part.matched.is_empty()) {
            return refused("nothing-to-translate", "选中的内容只有公式、数字或符号，没有需要翻译的文字。".into());
        }
        let joined = prepared.iter().map(|part| part.text.as_str()).collect::<Vec<_>>().join("\n\n");
        let formula_count: usize = prepared.iter().map(|part| part.formulas).sum();
        let glossary_count: usize = prepared.iter().map(|part| part.matched.len()).sum();
        // A cached translation is only good for the glossary terms it was made with.
        let mut used: Vec<String> = prepared.iter().flat_map(|part| part.matched.iter().map(|(term, replacement)| format!("{term}\u{1f}{replacement}"))).collect();
        used.sort();
        used.dedup();
        let glossary_key = if used.is_empty() { String::new() } else { format!("\n\u{1e}{}", used.join("\u{1e}")) };
        let mut warnings: Vec<Value> = Vec::new();
        let reply = |status: &str, warnings: &[Value], dictionary: &Value| {
            json!({"status":status,"text":original,"translated":Value::Null,"segments":[],"source":source,"target":target,"sourceName":language_name(&source),"targetName":language_name(&target),"detected":detected,"provider":Value::Null,"fallbackUsed":false,"cached":false,"dictionary":dictionary,"formulasProtected":formula_count,"glossaryApplied":glossary_count,"warnings":warnings,"elapsedMs":elapsed()})
        };
        let cancelled = || -> CoreResult<Value> { Ok(json!({"status":"cancelled","cancelled":true,"text":original,"translated":Value::Null,"elapsedMs":elapsed()})) };
        if self.cancelled(token) {
            return cancelled();
        }

        let mut dictionary = Value::Null;
        let dictionary_wanted = !matches!(self.get_setting("translateDictionary"), Ok(Some(Value::Bool(false)))) && args["dictionary"] != false;
        if dictionary_wanted && source == "en" && single_word(&joined) {
            let dictionary_id = setting("translateDictionaryProvider").unwrap_or_else(|| "free-dictionary".into());
            match self.dictionary_entry(&dictionary_id, &joined, read_cache, caching) {
                Ok(found) => dictionary = found,
                Err(failure) => warnings.push(json!({"code":"dictionary-failed","category":failure.category,"message":failure.message})),
            }
            if self.cancelled(token) {
                return cancelled();
            }
        }

        let segments = |translated: &[String]| prepared.iter().zip(translated).map(|(part, done)| json!({"text":part.text,"translated":done})).collect::<Vec<_>>();
        // Every paragraph is glossary terms and formulas: the glossary is the translation.
        if !prepared.iter().any(|part| part.wordy) {
            let translated: Vec<String> = prepared.iter().map(|part| part.local(&target)).collect();
            let mut result = reply("completed", &warnings, &dictionary);
            result["translated"] = json!(translated.join("\n\n"));
            result["segments"] = json!(segments(&translated));
            result["provider"] = json!({"id":"glossary","name":"术语表"});
            return Ok(result);
        }

        /// What one provider made of the selection.
        struct Done {
            provider: Value,
            translated: Vec<String>,
            cached: bool,
            /// Paragraphs whose tokens the service dropped, translated unprotected.
            unprotected: usize,
            generation: Value,
            generation_attempts:Vec<Value>,
        }
        let attempt = |id: &str| -> Result<Done, Failure> {
            let mut provider = self.provider(id).map_err(|e| Failure::new("config", e))?;
            if !has_capability(&provider, "translate") {
                return Err(Failure::new("unsupported", format!("{} 不提供翻译。", label(&provider))));
            }
            if text(&provider,"type")=="openai-compatible" {
                if let Some(model)=generation_options["model"].as_str(){provider["defaultModel"]=json!(model);}
            } else {
                for key in ["model","reasoningEffort","temperature","maxTokens"] {
                    if generation_options.get(key).is_some(){return Err(Failure::new("unsupported",format!("{} 不支持生成参数 {key}；请在翻译覆盖设置中选择服务默认值。",label(&provider))));}
                }
            }
            if let Some(seconds)=generation_options["timeoutSeconds"].as_u64(){provider["timeoutSeconds"]=json!(seconds);}
            let mut public_options=generation_options.clone();public_options.as_object_mut().unwrap().remove("configurationSource");
            let source_version=text(&args["sourceSnapshot"],"contentSha256");
            let cache_key = hash(format!("v3\n{}\n{}\n{source_version}\n{source}\n{target}\n{joined}{glossary_key}",configuration_fingerprint(&provider),public_options).as_bytes());
            if read_cache {
                if let Some(record) = self.translation_cache_get(&cache_key) {
                    let kept = record["paragraphs"].as_array().map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>());
                    if let Some(translated) = kept.filter(|list| list.len() == prepared.len()) {
                        return Ok(Done { provider, translated, cached: true, unprotected: record["mathTokensLost"].as_u64().unwrap_or(0) as usize,generation:record["generation"].clone(),generation_attempts:record["generationAttempts"].as_array().cloned().unwrap_or_default() });
                    }
                }
            }
            if text(&provider, "type") == "mymemory" && joined.chars().count() > MYMEMORY_MAX_CHARS {
                return Err(Failure::new("unsupported", format!("MyMemory 单次最多翻译 {MYMEMORY_MAX_CHARS} 个字符。请缩短选区，或改用其他翻译服务。")));
            }
            let key = self.provider_key(id).ok().flatten().unwrap_or_default();
            let mut translated = Vec::with_capacity(prepared.len());
            let mut unprotected = 0;
            let mut generation_attempts=Vec::new();
            for (index, part) in prepared.iter().enumerate() {
                if index > 0 && self.cancelled(token) {
                    return Err(Failure::new(CANCELLED, "翻译已取消。"));
                }
                let (done, dropped, generation) = self.translate_paragraph(&provider, part, &source, &target, token, &generation_options).map_err(|mut failure| {
                    failure.message = redact(&failure.message, &[&key]);
                    failure
                })?;
                translated.push(done);
                unprotected += usize::from(dropped);
                if let Some(generation)=generation{generation_attempts.push(generation);}
            }
            let generation=generation_attempts.last().cloned().unwrap_or_else(||json!({"requested":generation_options,"sent":{"timeoutSeconds":provider["timeoutSeconds"]},"confirmed":{"model":Value::Null,"reasoningEffort":Value::Null,"temperature":Value::Null,"maxTokens":Value::Null},"configurationSource":generation_options["configurationSource"],"capabilitySource":format!("translation-adapter:{}",text(&provider,"type"))}));
            // A request that was already answered is kept even when the caller has moved on:
            // the quota is spent, and the same selection will not need it again.
            if caching {
                self.translation_cache_put(&cache_key, &json!({"text":original,"translated":translated.join("\n\n"),"paragraphs":translated,"provider":id,"providerName":label(&provider),"source":source,"target":target,"sourceSnapshot":args["sourceSnapshot"],"configurationFingerprint":configuration_fingerprint(&provider),"generation":generation,"generationAttempts":generation_attempts,"mathTokensLost":unprotected,"glossaryApplied":glossary_count}));
            }
            Ok(Done { provider, translated, cached: false, unprotected,generation,generation_attempts })
        };
        let mut fallback_used = false;
        let mut attempted = provider_id.clone();
        let outcome = match attempt(&provider_id) {
            Err(failure) if failure.category != CANCELLED && !fallback_id.is_empty() && fallback_id != provider_id => {
                warnings.push(json!({"code":"primary-failed","category":failure.category,"provider":provider_id,"message":failure.message}));
                if self.cancelled(token) {
                    return cancelled();
                }
                fallback_used = true;
                attempted = fallback_id.clone();
                attempt(&fallback_id)
            }
            other => other,
        };
        // A request that was on the wire when the user cancelled is finished, not shown.
        if self.cancelled(token) || matches!(&outcome, Err(failure) if failure.category == CANCELLED) {
            return cancelled();
        }
        match outcome {
            Ok(done) => {
                if done.unprotected > 0 {
                    // Not a silent downgrade: the formulas and terms of these paragraphs went
                    // through the service as ordinary text.
                    warnings.push(json!({"code":"tokens-dropped","category":"service","paragraphs":done.unprotected,"message":"翻译服务没有保留公式或术语的占位符，相关段落改为不加保护地翻译。请对照原文核对其中的公式、符号和术语。"}));
                }
                let mut result = reply("completed", &warnings, &dictionary);
                result["translated"] = json!(done.translated.join("\n\n"));
                result["segments"] = json!(segments(&done.translated));
                result["provider"] = json!({"id":done.provider["id"],"name":label(&done.provider)});
                result["fallbackUsed"] = json!(fallback_used);
                result["cached"] = json!(done.cached);
                result["generation"]=done.generation;
                result["generationAttempts"]=json!(done.generation_attempts);
                if done.unprotected > 0 {
                    // How many terms survived is not known any more.
                    result["glossaryApplied"] = Value::Null;
                }
                Ok(result)
            }
            // A dictionary entry alone is still a useful answer for a single word.
            Err(failure) if dictionary["found"] == true => {
                warnings.push(json!({"code":"translation-failed","category":failure.category,"message":failure.message}));
                let mut result = reply("partial", &warnings, &dictionary);
                result["fallbackUsed"] = json!(fallback_used);
                if let Some(generation)=failure.generation{result["generation"]=generation;}
                Ok(result)
            }
            Err(failure) if detail => {
                let name = self.provider(&attempted).map(|provider| label(&provider)).unwrap_or_else(|_| attempted.clone());
                let mut result = reply("failed", &warnings, &dictionary);
                result["category"] = json!(failure.category);
                result["retryable"] = json!(failure.retryable());
                result["message"] = json!(failure.message);
                if let Some(generation)=failure.generation{result["generation"]=generation;}
                result["provider"] = json!({"id":attempted,"name":name});
                result["fallbackUsed"] = json!(fallback_used);
                Ok(result)
            }
            Err(failure) => Err(format!("翻译：{}", failure.message)),
        }
    }
    /// `{limit?}` lists the cached translations, newest first; `{clear:true}` empties the
    /// cache, dictionary entries included.
    pub(crate) fn translate_history(&self, args: &Value) -> CoreResult<Value> {
        let limit = args["limit"].as_u64().unwrap_or(30).clamp(1, 200) as i64;
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        if args["clear"] == true {
            let dictionary = db.execute(&format!("DELETE FROM translations WHERE {DICTIONARY_ROWS}"), []).map_err(|e| err("翻译缓存", e))?;
            let removed = db.execute("DELETE FROM translations", []).map_err(|e| err("翻译缓存", e))?;
            return Ok(json!({"cleared":removed,"dictionaryCleared":dictionary}));
        }
        let count = |rows: &str| -> i64 { db.query_row(&format!("SELECT COUNT(*) FROM translations WHERE {rows}"), [], |r| r.get(0)).unwrap_or(0) };
        let (total, dictionary) = (count(TRANSLATION_ROWS), count(DICTIONARY_ROWS));
        let mut stmt = db.prepare(&format!("SELECT data,created_at FROM translations WHERE {TRANSLATION_ROWS} ORDER BY created_at DESC,rowid DESC LIMIT ?1")).map_err(|e| err("翻译缓存", e))?;
        let items = stmt.query_map([limit], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("翻译缓存", e))?.flatten().filter_map(|(data, at)| {
            let mut item: Value = serde_json::from_str(&data).ok()?;
            item["createdAt"] = json!(at);
            Some(item)
        }).collect::<Vec<_>>();
        Ok(json!({"items":items,"total":total,"dictionaryEntries":dictionary}))
    }
}

/// Youdao's `input`: the text itself up to 20 UTF-16 units, else first 10 + length + last 10.
fn youdao_input(q: &str) -> String {
    let units: Vec<u16> = q.encode_utf16().collect();
    if units.len() <= 20 {
        return q.to_string();
    }
    format!("{}{}{}", String::from_utf16_lossy(&units[..10]), units.len(), String::from_utf16_lossy(&units[units.len() - 10..]))
}
/// Words whose full stop does not end a sentence: "Fig. 7", "Smith et al. (2020)".
const ABBREVIATIONS: [&str; 26] = ["al", "approx", "ca", "cf", "ch", "e.g", "eq", "eqn", "eqns", "eqs", "fig", "figs", "i.e", "no", "nos", "pp", "ref", "refs", "resp", "sec", "sect", "tab", "viz", "vol", "vs", "wt"];
/// Where the sentences of `value` end, as byte offsets; closing brackets and quotes after
/// the mark belong to the sentence. A Chinese sentence mark or a line break always ends
/// one. `. ! ? ;` do so only before a space or at the end of the text: the stop in "0.085",
/// ".NET" or "a != b" is no sentence end, and neither is the one after an abbreviation or
/// an initial, or one that is followed by a word in lower case.
fn sentence_ends(value: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut ends = Vec::new();
    for (i, &(at, c)) in chars.iter().enumerate() {
        if c == '\n' {
            ends.push(at + 1);
            continue;
        }
        let chinese = matches!(c, '。' | '！' | '？' | '；');
        if !chinese && !matches!(c, '.' | '!' | '?' | ';') {
            continue;
        }
        let mut after = i + 1;
        while chars.get(after).is_some_and(|(_, next)| ")]}\"'”’」』）".contains(*next)) {
            after += 1;
        }
        if !chinese && chars.get(after).is_some_and(|(_, next)| !next.is_whitespace()) {
            continue;
        }
        if c == '.' {
            let mut start = i;
            while start > 0 && (chars[start - 1].1.is_alphanumeric() || chars[start - 1].1 == '.') {
                start -= 1;
            }
            let word: String = chars[start..i].iter().map(|(_, c)| fold(*c)).collect();
            let initial = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
            let goes_on = chars[after..].iter().map(|(_, next)| *next).find(|next| !next.is_whitespace()).is_some_and(char::is_lowercase);
            if initial || goes_on || ABBREVIATIONS.contains(&word.as_str()) {
                continue;
            }
        }
        ends.push(chars.get(after).map_or(value.len(), |(at, _)| *at));
    }
    ends
}
/// Splits text into pieces of at most `limit` UTF-8 bytes. A piece ends with a sentence
/// where that is possible, else between two words; only a single word longer than `limit`
/// is cut inside.
fn split_for_bytes(value: &str, limit: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut sentences = Vec::new();
    let mut start = 0;
    for end in sentence_ends(value).into_iter().chain([value.len()]) {
        if end > start {
            sentences.push(&value[start..end]);
            start = end;
        }
    }
    for sentence in sentences {
        if current.len() + sentence.len() > limit && !current.trim().is_empty() {
            pieces.push(std::mem::take(&mut current).trim().to_string());
        }
        if sentence.len() > limit {
            for word in sentence.split_inclusive(' ') {
                if current.len() + word.len() > limit && !current.trim().is_empty() {
                    pieces.push(std::mem::take(&mut current).trim().to_string());
                }
                if word.len() > limit {
                    let mut buffer = String::new();
                    for c in word.chars() {
                        if buffer.len() + c.len_utf8() > limit {
                            pieces.push(std::mem::take(&mut buffer));
                        }
                        buffer.push(c);
                    }
                    current.push_str(&buffer);
                } else {
                    current.push_str(word);
                }
            }
        } else {
            current.push_str(sentence);
        }
    }
    if !current.trim().is_empty() {
        pieces.push(current.trim().to_string());
    }
    pieces
}

#[cfg(test)]
mod tests;
