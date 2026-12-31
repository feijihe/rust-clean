use rc_core::{App, Item, Risk};
use std::{
    collections::BTreeMap,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;
pub fn stamp(p: &Path) -> Option<(u64, u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(p)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The file remains open until after GetFileInformationByHandle returns.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    Some((
        info.dwVolumeSerialNumber as u64,
        (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64,
        file.metadata().ok()?.last_write_time(),
    ))
}
pub fn key(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}
pub fn safe_component(s: &str) -> bool {
    !s.is_empty()
        && !s.ends_with([' ', '.'])
        && !s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && s != ".."
        && s != "."
}
pub fn linked(p: &Path) -> bool {
    p.ancestors().any(|a| {
        a.symlink_metadata()
            .map_or(true, |m| m.file_attributes() & 0x400 != 0)
    })
}
fn named(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
fn resolved(p: &Path) -> Option<String> {
    let real = p.canonicalize().ok()?;
    let value = key(&real);
    Some(value.strip_prefix(r"\\?\").unwrap_or(&value).to_owned())
}
fn related(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('\\'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('\\'))
}
pub fn protected(p: &Path, others: &[App], app: &App) -> bool {
    if !p.is_absolute() || p.components().count() < 4 || linked(p) || p.to_str().is_none() {
        return true;
    }
    let Some(k) = resolved(p) else { return true };
    if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from)
        && let Some(parent) = profile.parent()
        && let Some(users) = resolved(parent)
        && let Some(current) = resolved(&profile)
        && k.starts_with(&(users + "\\"))
        && !k.starts_with(&(current + "\\"))
    {
        return true;
    }
    if k.contains("\\rustclean")
        || k.contains("\\.rustclean-")
        || matches!(
            named(p).as_str(),
            "programs"
                | "local"
                | "locallow"
                | "roaming"
                | "appdata"
                | "package cache"
                | "packages"
                | "temp"
                | "bin"
                | "program files"
                | "program files (x86)"
        )
        || app.name.to_ascii_lowercase().contains("redistributable")
        || !matches!(p.components().next(),Some(std::path::Component::Prefix(pre)) if matches!(pre.kind(),std::path::Prefix::Disk(_)))
        || k.as_bytes().get(1) != Some(&b':')
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return true;
    }
    for v in [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "PUBLIC",
        "OneDrive",
    ] {
        if let Some(root) = std::env::var_os(v) {
            let root = Path::new(&root);
            let r = resolved(root).unwrap_or_else(|| key(root));
            if k == r
                || r.starts_with(&(k.clone() + "\\"))
                || (matches!(
                    v,
                    "SystemRoot" | "CommonProgramFiles" | "CommonProgramFiles(x86)" | "OneDrive"
                ) && k.starts_with(&(r + "\\")))
            {
                return true;
            }
        }
    }

    if k.split('\\').any(|s| {
        matches!(
            s,
            "windows"
                | "system32"
                | "drivers"
                | "common files"
                | "windowsapps"
                | "winsxs"
                | "microsoft shared"
                | "documents"
                | "downloads"
                | "desktop"
                | "pictures"
                | "videos"
                | "music"
                | "saved games"
                | "recovery"
                | "users profile"
                | "system volume information"
                | "$recycle.bin"
                | "dotnet"
                | "microsoft"
                | "windows defender"
                | "edgewebview"
                | "shared"
                | "steamapps"
                | "userdata"
                | "user data"
        )
    }) {
        return true;
    }
    if std::env::current_exe().is_ok_and(|e| related(&k, &key(&e))) {
        return true;
    }
    others.iter().any(|a| {
        a.id != app.id
            && a.location.as_ref().is_some_and(|d| {
                related(&k, &key(d))
                    || (d.to_string_lossy().contains('~')
                        && resolved(d).is_some_and(|r| related(&k, &r)))
            })
    })
}
pub fn measure(p: &Path, cancel: &rc_core::Progress) -> (u64, bool) {
    let mut sum = 0;
    let mut blocked = false;
    for entry in WalkDir::new(p)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| {
            let skip = !e
                .path()
                .symlink_metadata()
                .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
                || named(e.path()).starts_with(".rustclean-");
            blocked |= skip;
            !skip
        })
    {
        if cancel.checkpoint() {
            return (sum, true);
        }
        let Ok(e) = entry else { return (sum, true) };
        if e.file_type().is_file() {
            match e.metadata() {
                Ok(m) => sum += m.len(),
                Err(_) => return (sum, true),
            }
        }
    }
    (sum, blocked)
}
pub fn scan(
    app: &App,
    others: &[App],
    extra: &[PathBuf],
    drives: &[PathBuf],
    cancel: &rc_core::Progress,
) -> Vec<Item> {
    let mut names = vec![app.name.clone()];
    if let Some(d) = &app.location
        && let Some(s) = d.file_name().and_then(|s| s.to_str())
    {
        names.push(s.into())
    }
    names.retain(|s| safe_component(s) && s.chars().count() > 1);
    let mut out = BTreeMap::new();
    let mut add = |p: PathBuf, reason: &str, cache: bool| {
        if cancel.checkpoint() || !p.exists() || out.contains_key(&key(&p)) {
            return;
        }
        let blocked = protected(&p, others, app);
        let (bytes, partial) = if blocked {
            (0, false)
        } else {
            measure(&p, cancel)
        };
        let risk = if blocked || partial {
            Risk::Protected
        } else if cache && !app.id.is_empty() {
            Risk::Cache
        } else {
            Risk::Review
        };
        out.insert(
            key(&p),
            Item {
                registry: None,
                stamp: stamp(&p),
                path: p,
                risk,
                reason: if blocked || partial {
                    "保护路径、共享目录、链接或无法完整读取".into()
                } else {
                    reason.into()
                },
                bytes,
            },
        );
    };
    if let Some(d) = &app.location {
        add(d.clone(), "安装目录，可能含个人文件", false)
    }
    for var in [
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "ProgramData",
        "USERPROFILE",
    ] {
        let Some(root) = std::env::var_os(var).map(PathBuf::from) else {
            continue;
        };
        let mut roots = vec![root.clone()];
        if var == "USERPROFILE" {
            roots = vec![root.join("AppData/LocalLow"), root.join("Desktop")]
        }
        if var == "APPDATA" {
            roots.push(root.join("Microsoft/Windows/Start Menu/Programs"))
        }
        if var == "ProgramData" {
            roots.push(root.join("Microsoft/Windows/Start Menu/Programs"))
        }
        if safe_component(&app.publisher) {
            roots.push(root.join(&app.publisher))
        }
        for base in roots {
            for name in &names {
                let d = base.join(name);
                add(base.join(format!("{name}.lnk")), "同名快捷方式", false);
                add(d.clone(), "同名目录，需核对配置和用户数据", false);
                for sub in ["Cache", "Code Cache", "GPUCache", "ShaderCache", "Temp"] {
                    add(
                        d.join(sub),
                        "匹配程序名称的缓存子目录",
                        !app.publisher.is_empty()
                            && base == root.join(&app.publisher)
                            && app.location.is_some(),
                    )
                }
            }
        }
    }
    for p in extra {
        add(p.clone(), "自定义规则，需确认", false)
    }
    for root in drives {
        for e in WalkDir::new(root)
            .follow_links(false)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                !cancel.checkpoint()
                    && !matches!(
                        named(e.path()).as_str(),
                        "windows" | "$recycle.bin" | "system volume information" | "rustclean"
                    )
                    && e.path()
                        .symlink_metadata()
                        .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
            })
            .flatten()
        {
            if cancel.checkpoint() {
                break;
            }
            if names.iter().any(|n| n.to_lowercase() == named(e.path())) {
                add(e.into_path(), "磁盘同名项，仅供核对", false)
            }
        }
    }
    out.into_values().collect()
}
#[test]
fn guard() {
    assert!(related(r"d:\demo", r"d:\demo\cache"));
    assert!(!related(r"d:\demo", r"d:\demo2"));
    assert!(!safe_component(r"..\Windows"));
    assert!(protected(Path::new(r"C:\"), &[], &App::default()));
    assert!(protected(
        Path::new(r"C:\Windows\System32"),
        &[],
        &App::default()
    ));
}
