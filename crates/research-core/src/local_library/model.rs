use crate::{hash, CoreResult};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ImportBatch {
    pub contract_version: u32,
    pub source_id: String,
    pub library_identity: String,
    pub scope: String,
    pub records: Vec<ImportRecord>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ImportRecord {
    pub source_item_key: String,
    pub source_version: i64,
    pub raw_sha256: String,
    pub raw_json: String,
    pub metadata: Value,
}
pub(super) fn bounded(value: &str, max: usize, field: &str) -> CoreResult<()> {
    if value.trim().is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(format!("INVALID_INPUT: {field}"));
    }
    Ok(())
}
impl ImportBatch {
    pub fn validate(&self) -> CoreResult<()> {
        if self.contract_version != 1 || self.records.is_empty() || self.records.len() > 100 {
            return Err("INVALID_CONTRACT: contractVersion=1; records=1..100".into());
        }
        bounded(&self.source_id, 128, "sourceId")?;
        bounded(&self.library_identity, 256, "libraryIdentity")?;
        bounded(&self.scope, 128, "scope")?;
        let mut seen = std::collections::HashSet::new();
        for record in &self.records {
            record.validate()?;
            if !seen.insert(&record.source_item_key) { return Err("DUPLICATE_INPUT_KEY".into()); }
        }
        Ok(())
    }
}
impl ImportRecord {
    fn validate(&self) -> CoreResult<()> {
        bounded(&self.source_item_key, 256, "sourceItemKey")?;
        if self.source_version < 0 { return Err("INVALID_SOURCE_VERSION".into()); }
        if self.raw_json.len() > 256 * 1024 { return Err("RAW_TOO_LARGE".into()); }
        if self.raw_sha256.len() != 64 || !self.raw_sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) || hash(self.raw_json.as_bytes()) != self.raw_sha256 {
            return Err("RAW_HASH_MISMATCH".into());
        }
        let raw: Value = serde_json::from_str(&self.raw_json).map_err(|_| "INVALID_RAW_JSON".to_string())?;
        if !raw.is_object() { return Err("RAW_MUST_BE_OBJECT".into()); }
        let metadata = self.metadata.as_object().ok_or("METADATA_MUST_BE_OBJECT")?;
        if self.metadata.to_string().len() > 64 * 1024 { return Err("METADATA_TOO_LARGE".into()); }
        for field in ["id", "key", "source", "libraryIdentity", "paperId", "pdfPath", "pdfSha256", "sourceSnapshot", "attachments", "cachedAt", "status", "revision"] {
            if metadata.contains_key(field) { return Err(format!("RESERVED_METADATA_FIELD: {field}")); }
        }
        bounded(self.metadata["title"].as_str().unwrap_or(""), 4096, "title")?;
        if let Some(doi) = metadata.get("doi") {
            let doi = doi.as_str().ok_or("INVALID_DOI_TYPE")?;
            if doi.len()>2048 || doi.chars().any(char::is_control) { return Err("INVALID_DOI".into()); }
        }
        Ok(())
    }
}
pub(super) fn normalized_name(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

// Stable even if another crate enables serde_json's preserve_order feature.
pub(super) fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut names=fields.keys().collect::<Vec<_>>(); names.sort();
            let mut result=serde_json::Map::new();
            for name in names {result.insert(name.clone(),canonical(&fields[name]));}
            Value::Object(result)
        },
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}
