use serde_json::Value;
use std::path::PathBuf;

/// Resolve by library identity; the frontend never supplies an executable file path.
pub fn local_attachment_path(listing: &Value, key: &str) -> Result<PathBuf, String> {
    if key.trim().is_empty() { return Err("请先选择附件。".into()); }
    let attachment = listing["items"].as_array().into_iter().flatten()
        .find(|item| item["key"].as_str() == Some(key))
        .ok_or("附件不在当前文献中，请刷新文献详情。")?;
    let raw = attachment["path"].as_str().filter(|path| !path.trim().is_empty())
        .ok_or("此附件没有有效的本地路径。")?;
    let path = PathBuf::from(raw);
    if !path.is_absolute() { return Err("附件的本地路径尚未解析，请在 Zotero 中核对位置。".into()); }
    if !path.is_file() { return Err("附件文件不存在或无法访问，请在 Zotero 中核对位置。".into()); }
    path.canonicalize().map_err(|error| format!("无法定位附件：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_present_file_with_the_requested_attachment_identity_is_revealed() {
        let directory = std::env::temp_dir().join(format!("rwb-reveal-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&directory).unwrap();
        let file = directory.join("linked research file.txt");
        std::fs::write(&file,b"original attachment").unwrap();
        let listing = json!({"items":[{"key":"ATTACH01","path":file},{"key":"DIRECTORY","path":directory}]});
        assert_eq!(local_attachment_path(&listing,"ATTACH01").unwrap(),file.canonicalize().unwrap());
        assert!(local_attachment_path(&listing,"UNKNOWN").is_err());
        assert!(local_attachment_path(&listing,"DIRECTORY").is_err());
        assert_eq!(std::fs::read(&file).unwrap(),b"original attachment");
        std::fs::remove_file(&file).unwrap();
        assert!(local_attachment_path(&listing,"ATTACH01").is_err());
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn missing_relative_and_external_url_paths_are_rejected() {
        for path in ["", "relative/paper.pdf", "https://example.org/paper.pdf"] {
            assert!(local_attachment_path(&json!({"items":[{"key":"ATTACH01","path":path}]}),"ATTACH01").is_err());
        }
        assert!(local_attachment_path(&json!({"items":[]}),"").is_err());
    }
}
