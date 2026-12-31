//! Work only with leaf configuration keys one level below a vendor in HKCU.
//! Backups stay in the registry. Never copy the raw settings into logs.
use rc_core::{App, Item, RegistryTarget, Result, Risk};
use sha2::{Digest, Sha256};
use std::{io, io::ErrorKind};
use winreg::{RegKey, enums::*};

fn allowed(name: &str) -> bool {
    let name_lc = name.to_lowercase();
    name.trim() == name
        && name.chars().count() >= 2
        && name.encode_utf16().count() <= 200
        && !name.contains(['\\', '/', ':'])
        && !name.chars().any(char::is_control)
        && !name.starts_with('.')
        && ![
            "microsoft",
            "windows",
            "policies",
            "classes",
            "wow6432node",
            "registeredapplications",
            "clients",
            "environment",
            "explorer",
            "run",
            "runonce",
            "startupapproved",
            "rustclean",
            "system",
            "shared",
            "common",
            "app paths",
        ]
        .contains(&name_lc.as_str())
        && !name_lc.starts_with("microsoft ")
        && !name_lc.starts_with("windows ")
}
fn open(parent: &RegKey, name: &str, flags: u32) -> io::Result<RegKey> {
    let key = parent.open_subkey_with_options_flags(name, REG_OPTION_OPEN_LINK, flags)?;
    match key.get_raw_value("SymbolicLinkValue") {
        Ok(v) if v.vtype == REG_LINK => Err(io::Error::other("拒绝访问注册表链接")),
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(key),
    }
}
fn parent(target: &RegistryTarget, write: bool) -> Result<RegKey> {
    if !allowed(&target.publisher) || !allowed(&target.product) {
        return Err("注册表路径不在可隔离范围内".into());
    }
    let software = open(&RegKey::predef(HKEY_CURRENT_USER), "Software", KEY_READ)
        .map_err(|e| e.to_string())?;
    open(
        &software,
        &target.publisher,
        if write {
            KEY_READ | KEY_WRITE | DELETE
        } else {
            KEY_READ
        },
    )
    .map_err(|e| e.to_string())
}
fn describe(parent: &RegKey, name: &str) -> Result<(String, u64)> {
    let key = open(parent, name, KEY_READ).map_err(|e| e.to_string())?;
    fingerprint(&key)
}
pub(super) fn fingerprint(key: &RegKey) -> Result<(String, u64)> {
    let meta = key.query_info().map_err(|e| e.to_string())?;
    if meta.sub_keys != 0
        || meta.values > 2048
        || meta.max_value_len > 1024 * 1024
        || u64::from(meta.values) * u64::from(meta.max_value_len) > 16 * 1024 * 1024
    {
        return Err("仅支持小型配置叶键".into());
    }
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut entries = key
        .enum_values()
        .collect::<io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    if entries.len() != meta.values as usize {
        return Err("枚举配置值不完整".into());
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (n, v) in entries {
        if v.vtype == REG_LINK {
            return Err("不处理链接".into());
        }
        hash.update((n.len() as u64).to_le_bytes());
        hash.update(n.as_bytes());
        hash.update((v.vtype as u32).to_le_bytes());
        hash.update((v.bytes.len() as u64).to_le_bytes());
        bytes += v.bytes.len() as u64;
        hash.update(&v.bytes)
    }
    Ok((
        hash.finalize()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<Vec<_>>()
            .concat(),
        bytes,
    ))
}
pub fn path(t: &RegistryTarget, name: &str) -> String {
    format!(r"HKCU\Software\{}\{name}", t.publisher)
}
pub fn candidate(a: &App, apps: &[App]) -> Option<Item> {
    if !matches!(a.id.split(':').next(), Some("HKCU" | "HKLM"))
        || apps.iter().any(|b| {
            b.id != a.id
                && b.publisher.eq_ignore_ascii_case(&a.publisher)
                && b.name.eq_ignore_ascii_case(&a.name)
        })
    {
        return None;
    }
    let mut t = RegistryTarget {
        publisher: a.publisher.clone(),
        product: a.name.clone(),
        digest: String::new(),
    };
    let (digest, bytes) = describe(&parent(&t, false).ok()?, &t.product).ok()?;
    t.digest = digest;
    Some(Item {
        path: path(&t, &t.product).into(),
        registry: Some(t),
        reason: "当前用户的发布者和软件名均匹配 · 配置可能包含个人偏好".into(),
        risk: Risk::Review,
        bytes,
        stamp: None,
    })
}
fn verify(parent: &RegKey, t: &RegistryTarget, key: &str) -> Result<()> {
    if describe(parent, key)?.0 != t.digest {
        return Err("注册表内容已变化，请重新核对".into());
    }
    Ok(())
}
fn backup_name(id: &str) -> Result<String> {
    if id.len() != 36 || !id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
        return Err("无效备份编号".into());
    }
    Ok(format!(".RustClean-{id}"))
}
pub fn backup_path(t: &RegistryTarget, id: &str) -> Result<String> {
    Ok(path(t, &backup_name(id)?))
}
pub fn rename(t: &RegistryTarget, id: &str, restore: bool) -> Result<()> {
    let parent = parent(t, true)?;
    let backup = backup_name(id)?;
    let (from, to) = if restore {
        (&backup, &t.product)
    } else {
        (&t.product, &backup)
    };
    verify(&parent, t, from)?;
    match parent.open_subkey(to) {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        _ => return Err("目标键已存在或无法确认，不覆盖现有配置".into()),
    }
    parent.rename_subkey(from, to).map_err(|e| e.to_string())
}
pub fn purge(t: &RegistryTarget, id: &str) -> Result<()> {
    let parent = parent(t, true)?;
    let name = backup_name(id)?;
    verify(&parent, t, &name)?;
    parent.delete_subkey(name).map_err(|e| e.to_string())
}
#[test]
fn reserved_keys() {
    for n in [
        "",
        r"Foo\Bar",
        "..",
        "Microsoft",
        "Classes",
        "Policies",
        "microsoft corporation",
        "RustClean",
    ] {
        assert!(!allowed(n))
    }
    assert!(allowed("Demo Inc."));
    assert!(!allowed("Demo/Bad"));
    assert!(backup_name(r"BAD\KEY").is_err());
}
