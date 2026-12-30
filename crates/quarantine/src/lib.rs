use rc_core::{App, Item, Result, Risk};
use rc_scanner::{linked, measure, protected, stamp};
use rc_storage::Store;
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use uuid::Uuid;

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
    let p = &item.path;
    if item.risk == Risk::Protected
        || protected(p, all, app)
        || item.stamp.is_none()
        || item.stamp != stamp(p)
        || measure(p, &AtomicBool::new(false)) != (item.bytes, false)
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
    let info =
        serde_json::to_string(&(&app.name, item.stamp, item.bytes)).map_err(|e| e.to_string())?;
    std::fs::create_dir(dir).map_err(|e| e.to_string())?;
    db.log(&id, "移动中", src, target, &info)?;
    if linked(dir) || linked(p) || stamp(p) != item.stamp {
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
        .find(|r| r.id == id && r.stage == "隔离")
        .ok_or("记录不可清空")?;
    let src = Path::new(&row.source);
    let target = dest(src, id)?;
    let (_, identity, total): (String, Option<(u64, u64, u64)>, u64) =
        serde_json::from_str(&row.detail).map_err(|e| e.to_string())?;
    if !src.is_absolute()
        || src.components().count() < 4
        || src
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || target != Path::new(&row.destination)
        || identity.is_none()
        || linked(&target)
        || measure(&target, &AtomicBool::new(false)) != (total, false)
        || stamp(&target) != identity
    {
        return Err("隔离内容已变化，拒绝永久删除".into());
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
pub fn restore(db: &Store, id: &str) -> Result<()> {
    let row = db
        .read(true)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or("未找到隔离记录")?;
    let p = Path::new(&row.source);
    let dst = dest(p, id)?;
    let (_, identity, _): (String, Option<(u64, u64, u64)>, u64) =
        serde_json::from_str(&row.detail).map_err(|e| e.to_string())?;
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
    std::fs::write(&path, "changed").unwrap();
    assert!(purge(&db, &id).is_err());
    std::fs::write(&path, "abc").unwrap();
    purge(&db, &id).unwrap();
    assert!(!path.exists());
    assert!(purge(&db, &id).is_err());
    std::fs::remove_dir(dir).unwrap();
}
