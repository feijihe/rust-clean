use rc_core::Result;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};
use walkdir::WalkDir;

/// Ignore the name of the root, which changes when it enters quarantine.
/// Frame each relative path, type and file length so tree structure is significant.
pub(super) fn fingerprint(root: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    for entry in WalkDir::new(root)
        .follow_root_links(false)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("隔离项目包含重解析点".into());
        }
        let name: Vec<_> = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .as_os_str()
            .encode_wide()
            .collect();
        sha.update((name.len() as u64).to_le_bytes());
        for unit in name {
            sha.update(unit.to_le_bytes())
        }
        sha.update([u8::from(meta.is_file())]);
        if meta.is_dir() {
            continue;
        }
        if !meta.is_file() {
            return Err("无法校验特殊文件".into());
        }
        let mut file = File::open(path).map_err(|e| format!("无法读取 {}，{e}", path.display()))?;
        sha.update(meta.len().to_le_bytes());
        let mut size = 0;
        loop {
            let n = file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
            size += n as u64;
        }
        if size != meta.len() {
            return Err("校验期间文件大小发生改变".into());
        }
    }
    Ok(sha
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .concat())
}
