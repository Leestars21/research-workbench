use crate::CoreResult;
#[cfg(windows)]
use crate::err;
use std::path::Path;

pub(crate) fn target(path: &Path) -> CoreResult<String> {
    let native = path.to_str().ok_or("备份数据库路径无法表示为 UTF-8")?;
    if native.contains('\0') { return Err("备份数据库路径包含 NUL".into()); }
    #[cfg(windows)]
    {
        let filename = path.file_name().ok_or("备份数据库路径缺少文件名")?;
        let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let absolute = parent.canonicalize()
            .map_err(|error| err("备份数据库父目录", error))?.join(filename);
        let native = absolute.to_str().ok_or("备份数据库路径无法表示为 UTF-8")?;
        // Keep the verbatim prefix and encode the native path, including URI delimiters.
        Ok(format!("file:{}?vfs=win32-longpath", encode_native_path(native)))
    }
    #[cfg(not(windows))]
    {
        Ok(native.to_string())
    }
}

#[cfg(windows)]
fn encode_native_path(native: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(native.len());
    for byte in native.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 15) as usize] as char);
        }
    }
    encoded
}
