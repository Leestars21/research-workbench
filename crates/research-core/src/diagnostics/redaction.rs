//! Keeps credentials out of everything diagnostics shows, stores or exports.
//!
//! Three layers, applied to every string of a report: the keys that are actually stored for
//! the configured services, text that is shaped like a credential, and values of fields whose
//! name says they hold one.

use crate::secrets::redact;
use serde_json::{json, Value};

const MASK: &str = "***";
/// Words that introduce a credential in a header, followed by the credential itself.
const SCHEMES: [&str; 2] = ["bearer ", "deepl-auth-key "];
/// `name=value` parameters whose value is a credential. Longest first.
const PARAMETERS: [&str; 17] = [
    "client_secret",
    "refresh_token",
    "access_token",
    "signature",
    "password",
    "api_key",
    "api-key",
    "app_key",
    "apikey",
    "appkey",
    "passwd",
    "secret",
    "token",
    "auth",
    "sign",
    "key",
    "sig",
];

fn token_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '*')
}
fn starts_at(lower: &[char], at: usize, word: &str) -> bool {
    let word: Vec<char> = word.chars().collect();
    lower.len() >= at + word.len() && lower[at..at + word.len()] == word[..]
}

/// Masks text that is shaped like a credential: `sk-…` keys, `Bearer …` headers and
/// `key=…` style parameters. Ordinary words, paths, identifiers and hashes are left alone.
pub(crate) fn scrub(input: &str) -> String {
    let characters: Vec<char> = input.chars().collect();
    let lower: Vec<char> = characters.iter().map(char::to_ascii_lowercase).collect();
    let mut out = String::with_capacity(input.len());
    let mut at = 0;
    while at < characters.len() {
        // Inside a word nothing starts: "task-12345678" is not a key.
        let boundary = at == 0 || !characters[at - 1].is_ascii_alphanumeric();
        if boundary && starts_at(&lower, at, "sk-") {
            let length = characters[at + 3..].iter().take_while(|c| token_character(**c)).count();
            if length >= 8 {
                out.push_str("sk-");
                out.push_str(MASK);
                at += 3 + length;
                continue;
            }
        }
        if boundary {
            if let Some(scheme) = SCHEMES.iter().find(|scheme| starts_at(&lower, at, scheme)) {
                let start = at + scheme.chars().count();
                let length = characters[start..].iter().take_while(|c| !c.is_whitespace() && !matches!(**c, '"' | '\'' | ',' | ';')).count();
                if length >= 8 {
                    out.extend(&characters[at..start]);
                    out.push_str(MASK);
                    at = start + length;
                    continue;
                }
            }
            if let Some(name) = PARAMETERS.iter().find(|name| starts_at(&lower, at, name) && lower.get(at + name.chars().count()) == Some(&'=')) {
                let start = at + name.chars().count() + 1;
                let length = characters[start..].iter().take_while(|c| !c.is_whitespace() && !matches!(**c, '&' | '"' | '\'' | ',' | ';' | ')' | '#')).count();
                if length >= 1 {
                    out.extend(&characters[at..start]);
                    out.push_str(MASK);
                    at = start + length;
                    continue;
                }
            }
        }
        out.push(characters[at]);
        at += 1;
    }
    out
}

/// Field names that hold a credential (`apiKey`, `access_token`, `Authorization` ...).
/// Names that only mention one, such as `hasKey`, `attachmentKey` or `secretStorage`, do not.
fn credential_field(name: &str) -> bool {
    let name = name.to_lowercase().replace(['_', '-'], "");
    ["apikey", "secret", "password", "passwd", "token", "credential", "authorization", "cookie"].iter().any(|word| name.ends_with(word))
}

/// Cleans a whole result in place. `secrets` are the stored keys: they are removed wherever
/// they appear, whatever the surrounding text looks like.
pub(crate) fn sanitize(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(content) => {
            let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let cleaned = scrub(&redact(content, &known));
            if cleaned != *content {
                *content = cleaned;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| sanitize(item, secrets)),
        Value::Object(fields) => {
            for (name, field) in fields.iter_mut() {
                if credential_field(name) && (field.is_string() || field.is_array() || field.is_object()) {
                    *field = json!(MASK);
                } else {
                    sanitize(field, secrets);
                }
            }
        }
        _ => {}
    }
}
