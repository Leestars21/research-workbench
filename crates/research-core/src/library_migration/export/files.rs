//! Optional explicit save helper; never called by the preview IPC operation.
use super::Output;
use crate::{hash,CoreResult};
use serde_json::json;
use std::{fs::{self,OpenOptions},io::Write,path::Path};

fn create(path:&Path,bytes:&[u8])->CoreResult<()> {
    let mut file=OpenOptions::new().write(true).create_new(true).open(path).map_err(|_|"EXPORT_CREATE_NEW_FAILED")?;
    file.write_all(bytes).and_then(|_|file.sync_all()).map_err(|_|"EXPORT_WRITE_FAILED".into())
}

// Caller must validate user intent/workspace and use the existing native path gate.
// A new directory is the bundle: an existing file/directory is always rejected.
pub(crate) fn write_new_bundle(destination:&Path,output:&Output)->CoreResult<()> {
    if !matches!(output.extension.as_str(),"ris"|"bib"|"json") || output.content_sha256!=hash(output.content.as_bytes()){return Err("INVALID_EXPORT_OUTPUT".into());}
    crate::managed_files::reject_reparse(destination)?;
    fs::create_dir(destination).map_err(|_|"EXPORT_DESTINATION_UNAVAILABLE_OR_EXISTS")?;
    create(&destination.join("INCOMPLETE"),b"Export is incomplete until COMPLETE.json exists.\n")?;
    let name=format!("references.{}",output.extension);
    create(&destination.join(name),output.content.as_bytes())?;
    let report=serde_json::to_vec_pretty(&json!({"contractVersion":1,"format":output.format,"selectedIds":output.selected_ids,"duplicateSelectedIds":output.duplicate_selected_ids,"exportKeys":output.export_keys,"losses":output.losses})).map_err(|_|"LOSS_REPORT_SERIALIZATION_FAILED")?;
    create(&destination.join("loss-report.json"),&report)?;
    let complete=serde_json::to_vec_pretty(&json!({"contractVersion":1,"contentSha256":output.content_sha256,"lossReportSha256":hash(&report),"files":[format!("references.{}",output.extension),"loss-report.json"]})).map_err(|_|"MANIFEST_SERIALIZATION_FAILED")?;
    fs::remove_file(destination.join("INCOMPLETE")).map_err(|_|"EXPORT_INCOMPLETE_MARKER_CLEANUP_FAILED")?;
    create(&destination.join("COMPLETE.json"),&complete)?;
    Ok(())
}
