//! Source-bound local records; registered only in the isolated integration candidate.
use crate::{Core, CoreResult};
use serde_json::Value;
mod model;
mod import;
mod store;
mod schema_checks;
pub(crate) use schema_checks::schema_complete;
#[cfg(test)]
mod tests;
pub(crate) const SCHEMA: &str = include_str!("local_library/schema.sql");

fn new_id(prefix: &str) -> String {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{}-{}",crate::id(prefix),SEQUENCE.fetch_add(1,std::sync::atomic::Ordering::Relaxed))
}

fn sql(name: &str) -> &'static str {
    // The same statements are loaded by tests/offline_sql_tests.py.
    include_str!("local_library/queries.sql").split("-- name: ").skip(1)
        .filter_map(|block|block.split_once('\n'))
        .find(|(key,_)|key.trim()==name).map(|(_,query)|query.trim())
        .expect("local library SQL name is present in checked-in queries.sql")
}

pub(crate) fn import_capture(db:&mut rusqlite::Connection,input:Value)->CoreResult<Value>{import::import_batch(db,input)}

impl Core {
    pub(crate) fn local_library_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        if !matches!(op,"localLibrary.import"|"localLibrary.import.inspect"|"localLibrary.records.list"|"localLibrary.record.get"|"localLibrary.tags.list"|"localLibrary.tags.set"|"localLibrary.groups.create"|"localLibrary.groups.move"|"localLibrary.groups.list"|"localLibrary.memberships.set") { return None; }
        Some((|| {
            let mut db = self.db.lock().map_err(|_|"SQLite lock unavailable".to_string())?;
            match op {
                "localLibrary.import" => import::import_batch(&mut db,args.clone()),
                "localLibrary.import.inspect" => store::inspect_import(&mut db, args.clone()),
                "localLibrary.records.list" => store::list(&mut db,args.clone()),
                "localLibrary.record.get" => store::get(&mut db,args),
                "localLibrary.tags.list" => store::tags(&db,args),
                "localLibrary.tags.set" => store::set_tags(&mut db,args.clone()),
                "localLibrary.groups.create" => store::create_group(&db,args.clone()),
                "localLibrary.groups.move" => store::move_group(&db,args.clone()),
                "localLibrary.groups.list" => store::groups(&db),
                "localLibrary.memberships.set" => store::set_memberships(&mut db,args.clone()),
                _ => unreachable!(),
            }
        })())
    }
}
