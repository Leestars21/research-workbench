use crate::{text, CoreResult};
use serde_json::Value;
use std::cmp::Ordering;

pub(crate) fn requested_order<'a>(args: &'a Value, default: &'a str) -> CoreResult<(&'a str, bool)> {
    let field = match text(args, "sortField") {
        "" => default,
        field @ ("title" | "authors" | "year" | "dateAdded" | "dateModified") => field,
        _ => return Err("文献排序：不支持此排序字段。".into()),
    };
    let descending = match text(args, "sortDirection") {
        "" | "desc" => true,
        "asc" => false,
        _ => return Err("文献排序：排序方向应为 asc 或 desc。".into()),
    };
    Ok((field, descending))
}

pub(crate) fn zotero_order(args: &Value) -> CoreResult<(&str, &str)> {
    let (field, descending) = requested_order(args, "dateModified")?;
    let source_field = match field {
        "authors" => "creator",
        "year" => "date",
        field => field,
    };
    Ok((source_field, if descending { "desc" } else { "asc" }))
}

pub(crate) fn authors(paper: &Value) -> String {
    paper["authors"].as_array().into_iter().flatten().map(|author| {
        if let Some(name) = author.as_str() { return name.to_string(); }
        let name = text(author, "name");
        if !name.is_empty() { name.to_string() }
        else { format!("{} {}", text(author, "firstName"), text(author, "lastName")).trim().to_string() }
    }).collect::<Vec<_>>().join(", ")
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortValue { Number(i64), Text(String) }

fn sort_value(paper: &Value, field: &str) -> Option<SortValue> {
    if field == "year" {
        return paper[field].as_i64().or_else(|| paper[field].as_str()?.parse().ok()).map(SortValue::Number);
    }
    let value = if field == "authors" { authors(paper) } else { text(paper, field).to_string() };
    if value.trim().is_empty() { return None; }
    if matches!(field, "dateAdded" | "dateModified" | "cachedAt") {
        if let Ok(date) = chrono::DateTime::parse_from_rfc3339(&value) { return Some(SortValue::Number(date.timestamp_millis())); }
    }
    Some(SortValue::Text(value.trim().to_lowercase()))
}

/// Sort the complete filtered result before pagination. Unknown values stay at the end.
pub(crate) fn sort_papers(items: &mut [Value], args: &Value, default: &str) -> CoreResult<()> {
    let (field, descending) = requested_order(args, default)?;
    items.sort_by(|a, b| {
        let ordering = match (sort_value(a, field), sort_value(b, field)) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => return Ordering::Greater,
            (Some(_), None) => return Ordering::Less,
            (Some(a), Some(b)) => if descending { b.cmp(&a) } else { a.cmp(&b) },
        };
        ordering.then_with(|| text(a, "id").cmp(text(b, "id")))
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn numeric_years_missing_values_and_stable_ties() {
        let mut papers = vec![json!({"id":"c","year":null}), json!({"id":"b","year":2025}), json!({"id":"a","year":2025}), json!({"id":"d","year":1999})];
        sort_papers(&mut papers, &json!({"sortField":"year","sortDirection":"desc"}), "cachedAt").unwrap();
        assert_eq!(papers.iter().map(|paper|text(paper,"id")).collect::<Vec<_>>(), vec!["a","b","d","c"]);
        sort_papers(&mut papers, &json!({"sortField":"year","sortDirection":"asc"}), "cachedAt").unwrap();
        assert_eq!(papers.iter().map(|paper|text(paper,"id")).collect::<Vec<_>>(), vec!["d","a","b","c"]);
    }
    #[test]
    fn dates_use_source_time_and_authors_keep_names() {
        let mut papers = vec![json!({"id":"a","dateAdded":"2020-01-01T00:00:00Z","cachedAt":"2026-01-01T00:00:00Z"}), json!({"id":"b","dateAdded":"2025-01-01T00:00:00Z","cachedAt":"2019-01-01T00:00:00Z"})];
        sort_papers(&mut papers, &json!({"sortField":"dateAdded","sortDirection":"desc"}), "cachedAt").unwrap();
        assert_eq!(papers[0]["id"], "b");
        assert_eq!(authors(&json!({"authors":["A",{"name":"B"},{"firstName":"C","lastName":"D"}]})), "A, B, C D");
        assert_eq!(zotero_order(&json!({"sortField":"authors","sortDirection":"asc"})).unwrap(), ("creator", "asc"));
        assert!(zotero_order(&json!({"sortField":"DROP TABLE papers"})).is_err());
    }
    #[test]
    fn cached_authors_subcollections_sort_and_pagination_share_one_result() {
        let (_temp, core) = crate::test_support::core();
        let a = core.save_paper(json!({"title":"Older paper","authors":["Test Author"],"year":2001,"collections":["CHILD001"]})).unwrap();
        let b = core.save_paper(json!({"title":"Newer paper","authors":[{"name":"Test Author"}],"year":2025,"collections":["ROOT0001"]})).unwrap();
        {
            let db = core.db.lock().unwrap();
            for collection in [json!({"key":"ROOT0001","parentKey":""}),json!({"key":"CHILD001","parentKey":"ROOT0001"})] {
                db.execute("INSERT INTO collections(key,data,cached_at) VALUES(?1,?2,?3)",rusqlite::params![text(&collection,"key"),collection.to_string(),crate::now()]).unwrap();
            }
        }
        let args = json!({"query":"test author","collectionKey":"ROOT0001","includeSubcollections":true,"sortField":"year","sortDirection":"desc","limit":1});
        let first = core.cached_papers(&args).unwrap();
        let mut next = args.clone(); next["offset"] = json!(1);
        let second = core.cached_papers(&next).unwrap();
        assert_eq!(first["total"],2);
        assert_eq!(first["items"][0]["id"],b["id"]);
        assert_eq!(second["items"][0]["id"],a["id"]);
    }
    #[test]
    fn table_preferences_persist_when_an_isolated_workspace_reopens() {
        let (temp, core) = crate::test_support::core();
        let preferences = json!({"columns":["title","dateAdded","year"],"hidden":["authors"],"widths":{"title":420},"sortField":"dateAdded","sortDirection":"asc"});
        core.put_setting("libraryDisplayMode",&json!("table")).unwrap();
        core.put_setting("libraryTablePreferences",&preferences).unwrap();
        drop(core);
        let reopened = crate::Core::open(temp.path()).unwrap();
        assert_eq!(reopened.get_setting("libraryDisplayMode").unwrap().unwrap(),json!("table"));
        assert_eq!(reopened.get_setting("libraryTablePreferences").unwrap().unwrap(),preferences);
    }
}
