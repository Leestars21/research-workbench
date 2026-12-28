//! Secrets (API keys) live in the Windows Credential Manager of the signed-in user, never in
//! the workspace database, Markdown vault, logs or diagnostics. The rest of Core only ever
//! learns whether a secret exists.

use crate::CoreResult;
use std::{collections::HashMap, sync::Mutex};

pub(crate) enum SecretStore {
    #[cfg_attr(test, allow(dead_code))]
    System,
    /// Used by tests so they never touch the real credential store.
    Memory(Mutex<HashMap<String, String>>),
}

fn target(name: &str) -> CoreResult<String> {
    if name.is_empty() || name.len() > 80 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':') {
        return Err("凭据名称无效".into());
    }
    Ok(format!("ResearchWorkbench:{name}"))
}

impl SecretStore {
    /// `RWB_SECRET_STORE=memory` keeps keys in the memory of this process only: nothing is
    /// written to the credential store and nothing survives the run. It exists for acceptance
    /// runs against a simulated service, which must not leave entries in the store of the user.
    pub(crate) fn for_process() -> Self {
        if cfg!(test) || std::env::var("RWB_SECRET_STORE").is_ok_and(|value| value == "memory") {
            Self::Memory(Mutex::new(HashMap::new()))
        } else {
            Self::System
        }
    }
    pub(crate) fn backend(&self) -> &'static str {
        match self {
            Self::System => "windows-credential-manager",
            Self::Memory(_) => "memory",
        }
    }
    pub(crate) fn set(&self, name: &str, value: &str) -> CoreResult<()> {
        let target = target(name)?;
        let value = value.trim();
        if value.is_empty() || value.len() > 2048 {
            return Err("凭据不能为空，且不超过 2048 个字符".into());
        }
        match self {
            Self::Memory(map) => {
                map.lock().map_err(|_| "凭据存储锁失效".to_string())?.insert(target, value.to_string());
                Ok(())
            }
            Self::System => system::write(&target, value),
        }
    }
    pub(crate) fn get(&self, name: &str) -> CoreResult<Option<String>> {
        let target = target(name)?;
        match self {
            Self::Memory(map) => Ok(map.lock().map_err(|_| "凭据存储锁失效".to_string())?.get(&target).cloned()),
            Self::System => system::read(&target),
        }
    }
    pub(crate) fn exists(&self, name: &str) -> bool {
        matches!(self.get(name), Ok(Some(_)))
    }
    pub(crate) fn delete(&self, name: &str) -> CoreResult<bool> {
        let target = target(name)?;
        match self {
            Self::Memory(map) => Ok(map.lock().map_err(|_| "凭据存储锁失效".to_string())?.remove(&target).is_some()),
            Self::System => system::delete(&target),
        }
    }
}

#[cfg(windows)]
mod system {
    use crate::CoreResult;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }
    pub(super) fn write(target: &str, value: &str) -> CoreResult<()> {
        let mut name = wide(target);
        let mut user = wide("ResearchWorkbench");
        let mut blob = value.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Comment: std::ptr::null_mut(),
            LastWritten: unsafe { std::mem::zeroed() },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            // Stays on this computer; it is not roamed to other machines of the account.
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: user.as_mut_ptr(),
        };
        // SAFETY: all pointers refer to buffers that outlive the call.
        let ok = unsafe { CredWriteW(&credential, 0) };
        blob.iter_mut().for_each(|b| *b = 0);
        if ok == 0 {
            return Err(format!("凭据保存失败（Windows 错误 {}）", unsafe { GetLastError() }));
        }
        Ok(())
    }
    pub(super) fn read(target: &str) -> CoreResult<Option<String>> {
        let name = wide(target);
        let mut pointer: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `pointer` receives a buffer owned by the system and is freed below.
        let ok = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut pointer) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return if code == ERROR_NOT_FOUND { Ok(None) } else { Err(format!("凭据读取失败（Windows 错误 {code}）")) };
        }
        // SAFETY: a successful CredReadW returns a valid credential with a blob of the stated size.
        let value = unsafe {
            let credential = &*pointer;
            let bytes = std::slice::from_raw_parts(credential.CredentialBlob, credential.CredentialBlobSize as usize);
            let text = String::from_utf8(bytes.to_vec()).ok();
            CredFree(pointer as *const core::ffi::c_void);
            text
        };
        value.map(Some).ok_or_else(|| "凭据内容不是有效文本".to_string())
    }
    pub(super) fn delete(target: &str) -> CoreResult<bool> {
        let name = wide(target);
        // SAFETY: the name buffer outlives the call.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(true);
        }
        let code = unsafe { GetLastError() };
        if code == ERROR_NOT_FOUND { Ok(false) } else { Err(format!("凭据删除失败（Windows 错误 {code}）")) }
    }
}
#[cfg(not(windows))]
mod system {
    use crate::CoreResult;
    const MESSAGE: &str = "此平台没有可用的系统凭据存储，密钥未保存";
    pub(super) fn write(_: &str, _: &str) -> CoreResult<()> { Err(MESSAGE.into()) }
    pub(super) fn read(_: &str) -> CoreResult<Option<String>> { Ok(None) }
    pub(super) fn delete(_: &str) -> CoreResult<bool> { Ok(false) }
}

/// Removes anything that looks like a credential from text that is shown or logged.
pub(crate) fn redact(message: &str, secrets: &[&str]) -> String {
    let mut out = message.to_string();
    for secret in secrets.iter().filter(|s| s.len() >= 4) {
        out = out.replace(secret, "***");
    }
    out
}
