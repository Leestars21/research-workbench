use crate::CoreResult;
use serde_json::Value;
use std::collections::BTreeMap;

// The independent public candidate ships no preinstalled Skill assets.
pub(super) fn items()->CoreResult<Vec<Value>> { Ok(Vec::new()) }
pub(super) fn files(_skill_id:&str)->Option<BTreeMap<String,Vec<u8>>> { None }
