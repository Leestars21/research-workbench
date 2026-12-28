use crate::{now, text};
use serde_json::{json, Value};

const SNAPSHOT_FIELDS: &[&str] = &[
    "key",
    "title",
    "doi",
    "abstract",
    "authors",
    "year",
    "venue",
    "issn",
    "collections",
    "tags",
    "version",
    "openalexId",
    "citationCount",
    "citationStatus",
    "citationUpdatedAt",
    "itemType",
    "date",
    "volume",
    "issue",
    "pages",
    "publisher",
    "url",
    "language",
    "dateAdded",
    "dateModified",
];
const ZOTERO_FIELDS: &[&str] = &[
    "key",
    "title",
    "abstract",
    "authors",
    "year",
    "venue",
    "issn",
    "collections",
    "tags",
    "version",
    "itemType",
    "date",
    "volume",
    "issue",
    "pages",
    "publisher",
    "url",
    "language",
    "dateAdded",
    "dateModified",
];
/// Workbench-derived or externally enriched fields that a metadata refresh must not erase.
const PRESERVED_FIELDS: &[&str] = &[
    "citationCount",
    "citationStatus",
    "citationUpdatedAt",
    "citationSource",
    "venueMetrics",
    "itemType",
    "date",
    "volume",
    "issue",
    "pages",
    "publisher",
    "url",
    "language",
    "dateAdded",
    "dateModified",
    "libraryIdentity",
];

fn snapshot(value: &Value) -> Value {
    let mut fields = serde_json::Map::new();
    for key in SNAPSHOT_FIELDS {
        if let Some(v) = value.get(*key) {
            fields.insert((*key).into(), v.clone());
        }
    }
    Value::Object(fields)
}
fn blank(value: &Value) -> bool {
    value.is_null()
        || value.as_str() == Some("")
        || value.as_array().map(Vec::is_empty) == Some(true)
}

pub(crate) fn merge_metadata(incoming: &mut Value, stored: &Value, sql_key: &str, sql_doi: &str) {
    let mut old = stored.clone();
    if text(&old, "key").is_empty() && !sql_key.is_empty() {
        old["key"] = json!(sql_key);
    }
    if text(&old, "doi").is_empty() && !sql_doi.is_empty() {
        old["doi"] = json!(sql_doi);
    }
    let incoming_source = text(incoming, "source").to_string();
    let incoming_snapshot = snapshot(incoming);
    let incoming_zotero =
        incoming_source == "zotero-local-api" && !text(incoming, "key").is_empty();
    let mut source_metadata = old["sourceMetadata"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let old_source = text(&old, "source");
    if !old_source.is_empty() && !source_metadata.contains_key(old_source) {
        source_metadata.insert(old_source.into(), snapshot(&old));
    }
    if !incoming_source.is_empty() {
        source_metadata.insert(incoming_source.clone(), incoming_snapshot.clone());
    }
    let zotero_snapshot = if incoming_zotero {
        Some(incoming_snapshot)
    } else {
        source_metadata.get("zotero-local-api").cloned()
    };

    // A Zotero refresh is authoritative even when memberships or tags become empty.
    // An external enrichment must never replace the Zotero-owned mapping or fields.
    for field in [
        "key",
        "doi",
        "openalexId",
        "pdfPath",
        "abstract",
        "authors",
        "year",
        "venue",
        "tags",
        "collections",
    ] {
        if incoming_zotero && ZOTERO_FIELDS.contains(&field) && incoming.get(field).is_some() {
            continue;
        }
        if incoming.get(field).map(blank).unwrap_or(true) {
            if let Some(v) = old.get(field) {
                incoming[field] = v.clone();
            }
        }
    }
    for field in PRESERVED_FIELDS {
        if incoming_zotero && ZOTERO_FIELDS.contains(field) && incoming.get(*field).is_some() {
            continue;
        }
        if incoming.get(*field).map(blank).unwrap_or(true) {
            if let Some(v) = old.get(*field).filter(|v| !blank(v)) {
                incoming[*field] = v.clone();
            }
        }
    }
    if !incoming_zotero && !text(&old, "key").is_empty() {
        for field in ["key", "collections", "tags", "version"] {
            if let Some(v) = old.get(field) {
                incoming[field] = v.clone();
            }
        }
    }

    let mut conflicts = old["metadataConflicts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(preferred) = &zotero_snapshot {
        for (source, external_snapshot) in &source_metadata {
            if source == "zotero-local-api" {
                continue;
            }
            for field in [
                "title",
                "abstract",
                "authors",
                "year",
                "venue",
                "collections",
                "tags",
            ] {
                if let (Some(current), Some(external)) =
                    (preferred.get(field), external_snapshot.get(field))
                {
                    if !blank(external)
                        && current != external
                        && !conflicts.iter().any(|c| {
                            text(c, "field") == field
                                && text(c, "source") == source
                                && c["sourceValue"] == *external
                                && c["preferredValue"] == *current
                        })
                    {
                        conflicts.push(json!({"field":field,"source":source,"sourceValue":external,"preferredSource":"zotero-local-api","preferredValue":current,"recordedAt":now(),"resolution":"preserved-zotero-metadata"}));
                    }
                }
            }
        }
        for field in ZOTERO_FIELDS {
            if let Some(value) = preferred.get(*field) {
                incoming[*field] = value.clone();
            }
        }
        incoming["source"] = json!("zotero-local-api");
        incoming["metadataSource"] = json!("zotero-local-api");
    } else {
        incoming["metadataSource"] = json!(incoming_source);
    }
    let mut sources = old["sources"].as_array().cloned().unwrap_or_default();
    for source in [text(&old, "source"), incoming_source.as_str()] {
        let value = json!(source);
        if !source.is_empty() && !sources.contains(&value) {
            sources.push(value);
        }
    }
    incoming["sources"] = json!(sources);
    incoming["sourceMetadata"] = Value::Object(source_metadata);
    incoming["metadataConflicts"] = json!(conflicts);
    incoming["lastEnrichmentSource"] = json!(incoming_source);
}
