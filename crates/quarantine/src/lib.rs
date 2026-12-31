mod integrity;
mod registration;
use integrity::fingerprint;
use rc_core::{App, Item, Result, Risk};
use rc_platform_windows::settings_key;
use rc_scanner::{linked, measure, protected, stamp};
use rc_storage::Store;
use rc_storage::{Record, Settings};
pub use registration::remove_registration;
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub fn due(rows: &[Record], days: u32, at: u64) -> Vec<Record> {
    rows.iter()
        .filter(|r| r.expired(days, at))
        .cloned()
        .collect()
}

/// Revalidate every record against the preview. One conflict must not hide earlier successes.
pub fn purge_batch(db: &Store, preview: &[Record], days: u32, at: u64) -> Result<String> {
    let mut bytes = 0u64;
    let mut done = 0;
    let mut failures = vec![];
    for row in preview {
        let latest = db.read(true)?.into_iter().find(|r| r.id == row.id);
        if !latest.is_some_and(|r| {
            r.expired(days, at)
                && r.at == row.at
                && r.detail == row.detail
                && r.source == row.source
                && r.destination == row.destination
        }) {
            failures.push(format!("{} 记录已变化", row.source));
            continue;
        }
        match purge(db, &row.id) {
            Ok(()) => {
                done += 1;
                bytes = bytes.saturating_add(row.receipt()?.bytes)
            }
            Err(e) => failures.push(format!("{} {e}", row.source)),
        }
    }
    let mut msg = format!(
        "已清理 {done} 项（{}），跳过 {} 项",
        rc_core::human(bytes),
        failures.len()
    );
    if let Some(e) = failures.first() {
        msg.push_str(" · ");
        msg.push_str(e)
    }
    Ok(msg)
}
pub fn automatic(db: &Store, prefs: &Settings, at: u64) -> Result<Option<String>> {
    let Some(since) = prefs.auto_purge_since.filter(|t| *t > 0) else {
        return Ok(None);
    };
    let mut candidates = due(&db.read(true)?, prefs.retention_days, at);
    candidates.retain(|r| r.at > since);
    if candidates.is_empty() {
        return Ok(None);
    }
    purge_batch(db, &candidates, prefs.retention_days, at).map(Some)
}

fn dest(p: &Path, id: &str) -> Result<PathBuf> {
    if Uuid::parse_str(id).is_err() {
        return Err("无效隔离标识".into());
    }
    Ok(p.parent()
        .ok_or("缺少上级目录")?
        .join(format!(".RustClean-{id}"))
        .join("data"))
}
fn move_new(from: &Path, to: &Path) -> Result<()> {
    use windows::{Win32::Storage::FileSystem::MoveFileW, core::PCWSTR};
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (a, b) = (wide(from), wide(to));
    if [&a, &b].iter().any(|s| s[..s.len() - 1].contains(&0)) {
        return Err("无效路径".into());
    }
    // MoveFileW fails if a destination already exists. Both buffers outlive the call.
    unsafe { MoveFileW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr())) }.map_err(|e| e.to_string())
}
pub fn isolate(db: &Store, app: &App, all: &[App], item: &Item) -> Result<String> {
    if let Some(target) = &item.registry {
        if settings_key::candidate(app, all).as_ref() != Some(item) {
            return Err("软件配置已变化，请重新扫描".into());
        }
        let id = Uuid::new_v4().to_string();
        let destination = settings_key::backup_path(target, &id)?;
        let source = settings_key::path(target, &target.product);
        let detail = serde_json::to_string(target).map_err(|e| e.to_string())?;
        db.log(&id, "注册表移动中", &source, &destination, &detail)?;
        if let Err(e) = settings_key::rename(target, &id, false) {
            db.log(&id, "注册表隔离失败", &source, &destination, &e)?;
            return Err(e);
        }
        db.log(&id, "注册表隔离", &source, &destination, &detail)?;
        return Ok(id);
    }
    let p = &item.path;
    if item.risk == Risk::Protected
        || protected(p, all, app)
        || item.stamp.is_none()
        || item.stamp != stamp(p)
        || measure(p, &rc_core::Progress::default()) != (item.bytes, false)
    {
        return Err("目录受保护或内容已改变，请重新扫描".into());
    }
    let id = Uuid::new_v4().to_string();
    let dst = dest(p, &id)?;
    let dir = dst.parent().unwrap();
    let (src, target) = (
        p.to_str().ok_or("路径编码不支持")?,
        dst.to_str().ok_or("无效路径")?,
    );
    let info = serde_json::to_string(&rc_storage::Receipt {
        app: app.name.clone(),
        stamp: item.stamp,
        bytes: item.bytes,
        fingerprint: Some(fingerprint(p)?),
    })
    .map_err(|e| e.to_string())?;
    std::fs::create_dir(dir).map_err(|e| e.to_string())?;
    if let Err(e) = db.log(&id, "移动中", src, target, &info) {
        let _ = std::fs::remove_dir(dir);
        return Err(e);
    }
    if linked(dir) || linked(p) || stamp(p) != item.stamp {
        db.log(&id, "隔离失败", src, target, "路径发生变化")?;
        let _ = std::fs::remove_dir(dir);
        return Err("路径发生变化".into());
    }
    if let Err(e) = move_new(p, &dst) {
        db.log(&id, "隔离失败", src, target, &e)?;
        let _ = std::fs::remove_dir(dir);
        return Err(e);
    }
    db.log(&id, "隔离", src, target, &info)?;
    Ok(id)
}
/// Only remove a recorded quarantine payload. No caller-supplied path is accepted.
pub fn purge(db: &Store, id: &str) -> Result<()> {
    let row = db
        .read(true)?
        .into_iter()
        .find(|r| r.id == id && matches!(r.stage.as_str(), "隔离" | "注册表隔离" | "安装记录隔离"))
        .ok_or("记录不可清空")?;
    if row.stage == "安装记录隔离" {
        return registration::recover(db, &row, false);
    }
    if row.stage == "注册表隔离" {
        let key = registry_record(&row)?;
        settings_key::purge(&key, id)?;
        return db.log(
            id,
            "注册表已清空",
            &row.source,
            &row.destination,
            &row.detail,
        );
    }
    let src = Path::new(&row.source);
    let target = dest(src, id)?;
    let receipt = row.receipt()?;
    let identity = receipt.stamp;
    let total = receipt.bytes;
    if !src.is_absolute()
        || src.components().count() < 4
        || src
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || target != Path::new(&row.destination)
        || identity.is_none()
        || linked(&target)
        || measure(&target, &rc_core::Progress::default()) != (total, false)
        || stamp(&target) != identity
    {
        return Err("隔离内容已变化，拒绝永久删除".into());
    }
    if let Some(expected) = receipt.fingerprint
        && (fingerprint(&target)? != expected || linked(&target) || stamp(&target) != identity)
    {
        return Err("备份内容与隔离时不一致，已保留备份".into());
    }
    let result = if target.is_dir() {
        std::fs::remove_dir_all(&target)
    } else {
        std::fs::remove_file(&target)
    };
    result.map_err(|e| e.to_string())?;
    db.log(id, "已清空", &row.source, &row.destination, &row.detail)?;
    let _ = std::fs::remove_dir(target.parent().unwrap());
    Ok(())
}
fn registry_record(row: &Record) -> Result<rc_core::RegistryTarget> {
    let key: rc_core::RegistryTarget =
        serde_json::from_str(&row.detail).map_err(|e| e.to_string())?;
    if settings_key::path(&key, &key.product) != row.source
        || settings_key::backup_path(&key, &row.id)? != row.destination
    {
        return Err("备份记录与来源不符".into());
    }
    Ok(key)
}
pub fn restore(db: &Store, id: &str) -> Result<()> {
    let row = db
        .read(true)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or("未找到隔离记录")?;
    if row.stage.starts_with("安装记录") {
        return registration::recover(db, &row, true);
    }
    if row.stage.starts_with("注册表") {
        let key = registry_record(&row)?;
        settings_key::rename(&key, id, true)?;
        return db.log(
            id,
            "注册表已恢复",
            &row.source,
            &row.destination,
            &row.detail,
        );
    }
    let p = Path::new(&row.source);
    let dst = dest(p, id)?;
    let identity = row.receipt()?.stamp;
    if !p.is_absolute()
        || dst != Path::new(&row.destination)
        || identity.is_none()
        || linked(&dst)
        || stamp(&dst) != identity
        || p.try_exists().unwrap_or(true)
    {
        return Err("来源已改变、路径冲突或备份不存在，已停止恢复".into());
    }
    db.log(id, "恢复中", &row.source, &row.destination, &row.detail)?;
    move_new(&dst, p)?;
    db.log(id, "已恢复", &row.source, &row.destination, &row.detail)?;
    let _ = std::fs::remove_dir(dst.parent().unwrap());
    Ok(())
}
#[test]
#[ignore = "creates a temporary, volatile registry key below HKCU Software"]
fn registry_round_trip() {
    use winreg::{RegKey, enums::*};
    struct Fixture(String);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.0);
        }
    }
    let publisher = format!("RustCleanTest-{}", Uuid::new_v4());
    let root = format!(r"Software\{publisher}");
    let (parent, created) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey_with_options_flags(&root, REG_OPTION_VOLATILE, KEY_ALL_ACCESS)
        .unwrap();
    assert_eq!(created, REG_CREATED_NEW_KEY);
    let _clean = Fixture(root);
    let app = App {
        id: "HKCU:64:demo".into(),
        name: "示例应用".into(),
        publisher,
        ..App::default()
    };
    let make_key = || {
        parent
            .create_subkey_with_options_flags(&app.name, REG_OPTION_VOLATILE, KEY_ALL_ACCESS)
            .unwrap()
            .0
    };
    make_key().set_value("Width", &320u32).unwrap();
    let db = Store::at(Path::new(":memory:")).unwrap();
    let item = settings_key::candidate(&app, &[]).unwrap();
    let mut other = app.clone();
    other.id = "HKLM:64:duplicate".into();
    assert!(settings_key::candidate(&app, &[other]).is_none());
    make_key().set_value("Width", &640u32).unwrap();
    assert!(isolate(&db, &app, &[], &item).is_err());
    make_key().set_value("Width", &320u32).unwrap();
    let id = isolate(&db, &app, &[], &item).unwrap();
    assert!(parent.open_subkey(&app.name).is_err());
    assert!(due(&db.read(true).unwrap(), 30, u64::MAX).is_empty());
    make_key().set_value("Width", &999u32).unwrap();
    assert!(restore(&db, &id).is_err());
    assert_eq!(make_key().get_value::<u32, _>("Width").unwrap(), 999);
    parent.delete_subkey(&app.name).unwrap();
    restore(&db, &id).unwrap();
    assert_eq!(make_key().get_value::<u32, _>("Width").unwrap(), 320);
    let id = isolate(&db, &app, &[], &item).unwrap();
    purge(&db, &id).unwrap();
    assert_eq!(parent.query_info().unwrap().sub_keys, 0);
    assert!(db.read(true).unwrap().is_empty())
}
#[test]
fn round_trip() {
    let dir = std::env::current_dir()
        .unwrap()
        .join(Uuid::new_v4().to_string());
    let p = dir.join("demo");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("example.txt"), "abc").unwrap();
    let app = App {
        location: Some(p.clone()),
        ..Default::default()
    };
    let db = Store::at(Path::new(":memory:")).unwrap();
    let mut item = Item {
        registry: None,
        path: p.clone(),
        risk: Risk::Review,
        reason: String::new(),
        bytes: 3,
        stamp: stamp(&p),
    };
    let id = isolate(&db, &app, &[], &item).unwrap();
    assert!(!p.exists());
    std::fs::create_dir(&p).unwrap();
    assert!(restore(&db, &id).is_err());
    std::fs::remove_dir(&p).unwrap();
    restore(&db, &id).unwrap();
    assert_eq!(std::fs::read(p.join("example.txt")).unwrap(), b"abc");
    item.stamp = None;
    assert!(isolate(&db, &app, &[], &item).is_err());
    item.stamp = stamp(&p);
    let id = isolate(&db, &app, &[], &item).unwrap();
    let path = dest(&p, &id).unwrap().join("example.txt");
    let row = db.read(true).unwrap().remove(0);
    let at = row.at + 30 * 86400;
    assert!(!row.expired(30, at - 1));
    assert!(row.expired(30, at));
    assert!(!row.expired(0, at));
    let mut settings = Settings::default();
    assert!(automatic(&db, &settings, at).unwrap().is_none());
    settings.auto_purge_since = Some(row.at);
    assert!(automatic(&db, &settings, at).unwrap().is_none());
    settings.auto_purge_since = Some(row.at - 1);
    std::fs::write(&path, "changed").unwrap();
    assert!(purge(&db, &id).is_err());
    std::fs::write(&path, "xyz").unwrap();
    assert!(purge(&db, &id).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"xyz");
    std::fs::write(&path, "abc").unwrap();
    assert!(
        automatic(&db, &settings, at)
            .unwrap()
            .unwrap()
            .contains("已清理 1 项")
    );
    assert!(!path.exists());
    assert!(purge(&db, &id).is_err());
    std::fs::remove_dir(dir).unwrap();
}
