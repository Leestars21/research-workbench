use crate::{err, hash, managed_files, CoreResult};
use sha2::{Digest,Sha256};
use std::{fs,io::{Read,Write},path::{Path,PathBuf},time::{Duration,Instant}};
pub(super) const MAX_PDF:u64=50*1024*1024;
pub(super) fn read_bounded(path:&Path,max:u64)->CoreResult<Vec<u8>> {
    managed_files::reject_reparse(path)?;
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
    let file=options.open(path).map_err(|e|err("读取用户所选文件",e))?;
    let meta=file.metadata().map_err(|e|err("所选文件大小",e))?;
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;if meta.file_attributes()&0x400!=0{return Err("文件句柄指向重解析点".into());}}
    if !meta.is_file()||meta.len()>max{return Err("所选文件不是普通文件或超过限制".into());}
    let mut bytes=Vec::new();file.take(max+1).read_to_end(&mut bytes).map_err(|e|err("有界文件读取",e))?;
    managed_files::reject_reparse(path)?;
    if bytes.len() as u64>max||bytes.len() as u64!=meta.len(){return Err("文件大小变化或超过限制".into());}Ok(bytes)
}
pub(super) fn pdf_signature(bytes:&[u8])->CoreResult<()> {
    if !bytes.starts_with(b"%PDF-")||!bytes[bytes.len().saturating_sub(1024)..].ends_with(b"%%EOF\n")&&!bytes[bytes.len().saturating_sub(1024)..].ends_with(b"%%EOF\r\n")&&!bytes.ends_with(b"%%EOF") {return Err("PDF头或EOF签名无效".into());}Ok(())
}
pub(super) fn stage_pdf(source:&Path,staging:&Path)->CoreResult<(String,u64)> {
    managed_files::reject_reparse(source)?;managed_files::reject_reparse(staging)?;
    managed_files::reject_overlapping_paths(source,staging)?;
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt;options.custom_flags(0x00200000);}
    let mut input=options.open(source).map_err(|e|err("打开所选PDF",e))?;
    let metadata=input.metadata().map_err(|e|err("核验所选PDF",e))?;
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;if metadata.file_attributes()&0x400!=0{return Err("PDF句柄指向重解析点".into());}}
    if !metadata.is_file()||metadata.len()==0||metadata.len()>MAX_PDF{return Err("PDF大小须为1..50MiB".into());}
    let (sha,bytes)=write_stage(staging,|output|{
        let mut digest=Sha256::new();let mut bytes=0u64;let mut buffer=[0u8;65536];let started=Instant::now();
        loop {if started.elapsed()>Duration::from_secs(30){return Err("PDF复制超过30秒".into());}let n=input.read(&mut buffer).map_err(|e|err("读取所选PDF",e))?;if n==0{break;}bytes+=n as u64;if bytes>MAX_PDF{return Err("PDF流超过50MiB".into());}digest.update(&buffer[..n]);output.write_all(&buffer[..n]).map_err(|e|err("写入PDF副本",e))?;}
        if bytes!=metadata.len(){return Err("所选PDF读取时大小变化".into());}
        managed_files::reject_reparse(source)?;
        Ok((format!("{:x}",digest.finalize()),bytes))
    })?;
    if let Err(error)=verified_bytes(staging,&sha,bytes){remove_owned_stage(staging)?;return Err(error);}
    Ok((sha,bytes))
}
pub(super) fn write_stage<T>(staging:&Path, write:impl FnOnce(&mut fs::File)->CoreResult<T>)->CoreResult<T>{
    managed_files::reject_reparse(staging)?;
    fs::create_dir_all(staging.parent().ok_or("staging缺少父目录")?).map_err(|e|err("创建staging父目录",e))?;
    managed_files::reject_reparse(staging)?;
    fs::create_dir(staging).map_err(|e|err("独占staging",e))?;
    let result=(||{
        let target=staging.join("document.pdf");
        let mut output=fs::OpenOptions::new().create_new(true).write(true).open(&target).map_err(|e|err("创建PDF副本",e))?;
        let value=write(&mut output)?;
        output.sync_all().map_err(|e|err("同步PDF副本",e))?;drop(output);
        Ok(value)
    })();
    if result.is_err(){remove_owned_stage(staging)?;}
    result
}
pub(super) fn remove_owned_stage(staging:&Path)->CoreResult<()> {
    // The caller constructs this path from its own opaque token, never from user input.
    managed_files::reject_reparse(staging)?;
    if !staging.exists(){return Ok(());}
    for entry in fs::read_dir(staging).map_err(|e|err("检查本任务staging",e))?{
        let entry=entry.map_err(|e|err("读取staging项",e))?;
        if entry.file_name()!="document.pdf"||!entry.file_type().map_err(|e|err("staging类型",e))?.is_file(){return Err("staging含未知对象，保留以供核查".into());}
    }
    let file=staging.join("document.pdf");if file.exists(){fs::remove_file(file).map_err(|e|err("清理本任务PDF副本",e))?;}
    fs::remove_dir(staging).map_err(|e|err("清理本任务空staging",e))
}
pub(super) fn verified_bytes(root:&Path,sha:&str,bytes:u64)->CoreResult<Vec<u8>>{let data=read_bounded(&root.join("document.pdf"),MAX_PDF)?;if data.len() as u64!=bytes||hash(&data)!=sha{return Err("PDF副本内容已变化".into());}pdf_signature(&data)?;Ok(data)}
pub(super) fn stage_path(vault:&Path,token:&str)->PathBuf {vault.join("library/.staging").join(token)}
