use super::missing;
use crate::{KEY, registration_path, settings_key::fingerprint};
use rc_core::{App, Registration, Result};
use std::io;
use winreg::{RegKey, enums::*, transaction::Transaction};

struct Target<'a> {
    hive: &'a str,
    view: u32,
    leaf: &'a str,
}

fn target(id: &str) -> Result<Target<'_>> {
    let mut parts = id.splitn(3, ':');
    let hive = parts.next().unwrap_or_default();
    let view = match parts.next() {
        Some("32") => KEY_WOW64_32KEY,
        Some("64") => KEY_WOW64_64KEY,
        _ => return Err("无效的注册表视图".into()),
    };
    let leaf = parts.next().unwrap_or_default();
    if !matches!(hive, "HKCU" | "HKLM")
        || leaf.is_empty()
        || leaf.starts_with('.')
        || leaf.trim() != leaf
        || leaf.contains(['\\', '/', ':'])
        || leaf.chars().any(char::is_control)
        || leaf.encode_utf16().count() > 255
    {
        return Err("只处理明确的单个卸载记录".into());
    }
    Ok(Target { hive, view, leaf })
}

fn backup(id: &str) -> Result<String> {
    if id.len() != 36
        || !id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err("无效备份编号".into());
    }
    Ok(format!("RustClean-Uninstall-{id}"))
}

pub fn paths(record: &Registration, id: &str) -> Result<(String, String)> {
    let t = target(&record.id)?;
    let base = if t.hive == "HKLM" && t.view == KEY_WOW64_32KEY {
        r"SOFTWARE\WOW6432Node"
    } else {
        "SOFTWARE"
    };
    Ok((
        registration_path(&record.id),
        format!(r"{}\{base}\{}\{}", t.hive, backup(id)?, t.leaf),
    ))
}

fn err(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::PermissionDenied {
        return "注册表访问被拒绝。全机安装记录可能需要以管理员身份运行。".into();
    }
    format!("注册表操作失败：{e}")
}

// Open each component without following registry symbolic links. All reads and
// writes in one operation share the same Windows registry transaction and view.
struct Keys {
    tx: Transaction,
    view: u32,
    software: RegKey,
}

impl Keys {
    fn new(t: &Target) -> Result<Self> {
        let mut keys = Self {
            tx: Transaction::new().map_err(err)?,
            view: t.view,
            software: RegKey::predef(if t.hive == "HKCU" {
                HKEY_CURRENT_USER
            } else {
                HKEY_LOCAL_MACHINE
            }),
        };
        keys.software = keys.open(&keys.software, "SOFTWARE")?;
        Ok(keys)
    }
    fn open(&self, parent: &RegKey, name: &str) -> Result<RegKey> {
        let key = parent
            .open_subkey_transacted_with_options_flags(
                name,
                &self.tx,
                REG_OPTION_OPEN_LINK,
                KEY_READ | self.view,
            )
            .map_err(err)?;
        match key.get_raw_value("SymbolicLinkValue") {
            Ok(v) if v.vtype == REG_LINK => Err("拒绝访问注册表链接".into()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(err(e)),
            _ => Ok(key),
        }
    }
    fn uninstall(&self) -> Result<RegKey> {
        let mut key = self.open(&self.software, "Microsoft")?;
        for name in KEY.split('\\').skip(2) {
            key = self.open(&key, name)?;
        }
        Ok(key)
    }
    fn create(&self, parent: &RegKey, name: &str) -> Result<RegKey> {
        let (key, created) = parent
            .create_subkey_transacted_with_flags(name, &self.tx, KEY_READ | KEY_WRITE | self.view)
            .map_err(err)?;
        if created != REG_CREATED_NEW_KEY {
            return Err("目标键已存在，已停止操作，未覆盖任何记录".into());
        }
        Ok(key)
    }
    fn delete(&self, parent: &RegKey, name: &str) -> Result<()> {
        parent
            .delete_subkey_transacted_with_flags(name, &self.tx, self.view)
            .map_err(err)
    }
}

fn inspect(key: &RegKey, app: &App) -> Result<Registration> {
    let digest = fingerprint(key)?.0;
    let text = |field: &str| {
        key.get_value::<String, _>(field)
            .map(|v| v.trim().to_owned())
            .map_err(err)
    };
    if app.name.is_empty()
        || text("DisplayName")? != app.name
        || text("UninstallString")? != app.command
        || app.command.to_ascii_lowercase().contains("msiexec")
        || app.missing_uninstaller.is_none()
        || missing(app) != app.missing_uninstaller
    {
        return Err("卸载入口或安装记录已变化，请刷新后重新核对".into());
    }
    for name in ["SystemComponent", "WindowsInstaller", "NoRemove"] {
        match key.get_value::<u32, _>(name) {
            Ok(0) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err("不处理系统组件、受保护记录或 MSI 产品".into()),
        }
    }
    for name in ["ParentKeyName", "QuietUninstallString", "ReleaseType"] {
        match key.get_value::<String, _>(name) {
            Ok(s) if s.trim().is_empty() => {}
            // Inno Setup and similar installers commonly register the exact
            // same executable twice with different silent-mode arguments.
            Ok(s) if name == "QuietUninstallString" => {
                let quiet = App {
                    command: s,
                    ..app.clone()
                };
                if missing(&quiet) != app.missing_uninstaller {
                    return Err("存在不同的静默卸载入口，请先核对".into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err("此记录关联父组件、更新或无法核对的备用卸载命令".into()),
        }
    }
    Ok(Registration {
        id: app.id.clone(),
        name: app.name.clone(),
        digest,
    })
}

pub fn preview(app: &App) -> Result<Registration> {
    let t = target(&app.id)?;
    let keys = Keys::new(&t)?;
    let key = keys.open(&keys.uninstall()?, t.leaf)?;
    inspect(&key, app)
}

fn copy(source: &RegKey, dest: &RegKey, record: &Registration) -> Result<()> {
    for value in source.enum_values() {
        let (name, raw) = value.map_err(err)?;
        dest.set_raw_value(name, &raw).map_err(err)?;
    }
    if fingerprint(dest)?.0 != record.digest {
        return Err("复制校验失败，已停止操作".into());
    }
    Ok(())
}

pub fn isolate(app: &App, record: &Registration, id: &str) -> Result<()> {
    let t = target(&record.id)?;
    let keys = Keys::new(&t)?;
    let parent = keys.uninstall()?;
    let key = keys.open(&parent, t.leaf)?;
    if inspect(&key, app)? != *record {
        return Err("登记内容与预览不一致，请刷新".into());
    }
    let container = keys.create(&keys.software, &backup(id)?)?;
    let dest = keys.create(&container, t.leaf)?;
    copy(&key, &dest, record)?;
    drop(key);
    keys.delete(&parent, t.leaf)?;
    keys.tx.commit().map_err(err)
}

pub fn recover(record: &Registration, id: &str, restore: bool) -> Result<()> {
    let t = target(&record.id)?;
    let keys = Keys::new(&t)?;
    let name = backup(id)?;
    let container = keys.open(&keys.software, &name)?;
    let meta = container.query_info().map_err(err)?;
    if meta.sub_keys != 1 || meta.values != 0 {
        return Err("备份结构发生变化".into());
    }
    let key = keys.open(&container, t.leaf)?;
    if fingerprint(&key)?.0 != record.digest
        || key
            .get_value::<String, _>("DisplayName")
            .map_err(err)?
            .trim()
            != record.name
    {
        return Err("备份内容发生变化，拒绝操作".into());
    }
    if restore {
        let dest = keys.create(&keys.uninstall()?, t.leaf)?;
        copy(&key, &dest, record)?;
    }
    drop(key);
    keys.delete(&container, t.leaf)?;
    drop(container);
    keys.delete(&keys.software, &name)?;
    keys.tx.commit().map_err(err)
}

#[test]
fn paths_are_constrained() {
    for bad in [
        r"HKCU:64:..\Run",
        "HKLM:64:",
        "HKU:64:a",
        "HKLM:64:..\0",
        "HKCU:0:name",
    ] {
        assert!(target(bad).is_err());
    }
    assert!(backup(r"untrusted\key").is_err());
    let r = Registration {
        id: "HKLM:32:Demo".into(),
        name: "Demo".into(),
        digest: String::new(),
    };
    let (src, dst) = paths(&r, "00000000-0000-0000-0000-000000000000").unwrap();
    assert!(src.contains(r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Demo"));
    assert!(dst.contains(r"SOFTWARE\WOW6432Node\RustClean-Uninstall-"));
}
