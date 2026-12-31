use rc_core::{App, Registration, Result};
use rc_platform_windows::registration;
use rc_storage::{Record, Store};
use uuid::Uuid;

/// Only the registration is moved. No file or app configuration is removed here.
pub fn remove_registration(db: &Store, app: &App, preview: &Registration) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    let (src, dst) = registration::paths(preview, &id)?;
    let detail = serde_json::to_string(preview).map_err(|e| e.to_string())?;
    db.log(&id, "安装记录移除中", &src, &dst, &detail)?;
    if let Err(e) = registration::isolate(app, preview, &id) {
        db.log(&id, "安装记录移除失败", &src, &dst, &e)?;
        return Err(e);
    }
    db.log(&id, "安装记录隔离", &src, &dst, &detail)
        .map_err(|e| format!("安装记录已备份并移除，但日志更新失败，可从隔离区恢复。{e}"))?;
    Ok(id)
}

pub(super) fn recover(db: &Store, row: &Record, restore: bool) -> Result<()> {
    let record: Registration = serde_json::from_str(&row.detail).map_err(|e| e.to_string())?;
    let (src, dst) = registration::paths(&record, &row.id)?;
    if src != row.source || dst != row.destination {
        return Err("安装记录来源或备份路径不符".into());
    }
    registration::recover(&record, &row.id, restore)?;
    let stage = if restore {
        "安装记录已恢复"
    } else {
        "安装记录备份已清空"
    };
    db.log(&row.id, stage, &src, &dst, &row.detail)
}

#[test]
#[ignore = "creates an isolated synthetic HKCU Uninstall entry and removes it afterwards"]
fn registration_round_trip() {
    use crate::{due, purge, restore};
    use rc_platform_windows::list;
    use std::path::Path;
    use winreg::{RegKey, enums::*};

    struct Fixture(Vec<String>);
    impl Drop for Fixture {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(path);
            }
        }
    }
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let name = format!("RustClean-Test-{}", Uuid::new_v4());
    let path = format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{name}");
    let (key, created) = root.create_subkey(&path).unwrap();
    assert_eq!(created, REG_CREATED_NEW_KEY);
    let mut fixture = Fixture(vec![path.clone()]);
    let exe = std::env::current_exe().unwrap();
    let missing = exe.with_file_name(format!("{name}.exe"));
    let command = format!(r#""{}" /uninstall"#, missing.display());
    key.set_value("DisplayName", &name).unwrap();
    key.set_value("UninstallString", &command).unwrap();
    key.set_value("InstallLocation", &exe.parent().unwrap().to_str().unwrap())
        .unwrap();
    key.set_value("Size", &42u32).unwrap();
    let find = || {
        list()
            .into_iter()
            .find(|a| a.id == format!("HKCU:64:{name}"))
    };
    let app = find().unwrap();
    assert!(!app.missing());
    assert_eq!(app.missing_uninstaller.as_deref(), Some(missing.as_path()));
    let db = Store::at(Path::new(":memory:")).unwrap();
    key.set_value("QuietUninstallString", &exe.to_str().unwrap())
        .unwrap();
    assert!(registration::preview(&app).is_err());
    key.set_value("QuietUninstallString", &format!("{command} /silent"))
        .unwrap();
    let snapshot = registration::preview(&app).unwrap();
    key.set_value("Size", &99u32).unwrap();
    assert!(remove_registration(&db, &app, &snapshot).is_err());
    assert!(db.read(true).unwrap().is_empty());
    key.set_value("Size", &42u32).unwrap();
    key.set_value("WindowsInstaller", &1u32).unwrap();
    assert!(registration::preview(&app).is_err());
    key.delete_value("WindowsInstaller").unwrap();
    key.create_subkey("DoNotTouch").unwrap();
    assert!(registration::preview(&app).is_err());
    key.delete_subkey("DoNotTouch").unwrap();
    drop(key);
    let id = remove_registration(&db, &app, &snapshot).unwrap();
    let backup = format!(r"Software\RustClean-Uninstall-{id}");
    fixture.0.push(backup.clone());
    assert!(find().is_none());
    assert!(due(&db.read(true).unwrap(), 1, u64::MAX).is_empty());
    let (conflict, created) = root.create_subkey(&path).unwrap();
    assert_eq!(created, REG_CREATED_NEW_KEY);
    conflict.set_value("Size", &100u32).unwrap();
    assert!(restore(&db, &id).is_err());
    assert_eq!(conflict.get_value::<u32, _>("Size").unwrap(), 100);
    drop(conflict);
    root.delete_subkey(&path).unwrap();
    let saved = root
        .open_subkey_with_flags(format!(r"{backup}\{name}"), KEY_READ | KEY_WRITE)
        .unwrap();
    saved.set_value("Size", &7u32).unwrap();
    assert!(purge(&db, &id).is_err());
    assert!(restore(&db, &id).is_err());
    saved.set_value("Size", &42u32).unwrap();
    drop(saved);
    restore(&db, &id).unwrap();
    assert_eq!(find().unwrap(), app);
    assert!(root.open_subkey(&backup).is_err());
    let id = remove_registration(&db, &app, &snapshot).unwrap();
    fixture
        .0
        .push(format!(r"Software\RustClean-Uninstall-{id}"));
    purge(&db, &id).unwrap();
    assert!(db.read(true).unwrap().is_empty());
    assert!(find().is_none());
    assert!(exe.is_file());
}
