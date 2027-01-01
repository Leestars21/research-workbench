use super::SCHEMA;
use crate::{err, CoreResult};
use rusqlite::{params, Connection, OptionalExtension};

// Check controlled DDL, including identity/version/cycle triggers, before using the module.
// Missing objects enter the existing backed-up migration transaction. A changed definition
// is refused there rather than silently accepting a weaker pre-existing object.
pub(crate) fn schema_complete(db: &Connection) -> CoreResult<bool> {
    for statement in SCHEMA.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (kind, rest) = if let Some(rest) = statement.strip_prefix("CREATE TABLE IF NOT EXISTS ") {
            ("table", rest)
        } else if let Some(rest) = statement.strip_prefix("CREATE INDEX IF NOT EXISTS ") {
            ("index", rest)
        } else if let Some(rest) = statement.strip_prefix("CREATE TRIGGER IF NOT EXISTS ") {
            ("trigger", rest)
        } else {
            return Err("LOCAL_LIBRARY_SCHEMA_STATEMENT_UNSUPPORTED".into());
        };
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let actual: Option<String> = db.query_row(
            "SELECT sql FROM sqlite_master WHERE type=?1 AND name=?2",
            params![kind, name], |row| row.get(0),
        ).optional().map_err(|e| err("LOCAL_LIBRARY_SCHEMA_CHECK", e))?;
        // SQLite removes IF NOT EXISTS and the last semicolon, preserving quoted literals.
        let expected = statement.replacen(" IF NOT EXISTS", "", 1);
        if actual.as_deref() != Some(expected.trim_end_matches(';')) {
            return Ok(false);
        }
    }
    Ok(true)
}
