use super::*;
use rc_core::{Item, Risk};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

fn component(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\\', '/', ':', '\0']) && s.trim() == s
}
fn references(raw: &str, dir: &str) -> bool {
    if dir.len() < 4 {
        return false;
    }
    let value = expand(raw).replace('/', "\\").to_lowercase();
    value.match_indices(dir).any(|(i, _)| {
        let tail = &value[i + dir.len()..];
        (i == 0 || value[..i].ends_with(['"', ' ', ';', ',', '=']))
            && (tail.is_empty() || tail.starts_with(['\\', '"', ';']))
    })
}
/// References are evidence only. A service or a registry key can be shared.
pub fn associations(app: &App, cancel: &AtomicBool) -> Vec<Item> {
    let name = &app.name;
    let dir = app
        .folder()
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_lowercase();
    let mut rows = BTreeMap::new();
    let mut note = |path: String, why: &str| {
        rows.insert(
            path.clone(),
            Item {
                path: path.into(),
                reason: format!("{why} · 系统关联，仅供核对"),
                risk: Risk::Protected,
                bytes: 0,
                stamp: None,
            },
        );
    };
    for (label, hive) in [("HKCU", HKEY_CURRENT_USER), ("HKLM", HKEY_LOCAL_MACHINE)] {
        let root = RegKey::predef(hive);
        for (view, flag) in [("64", KEY_WOW64_64KEY), ("32", KEY_WOW64_32KEY)] {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if component(name) {
                let mut keys = vec![format!(r"SOFTWARE\{name}")];
                if component(&app.publisher) {
                    keys.push(format!(r"SOFTWARE\{}\{name}", app.publisher))
                }
                for k in keys {
                    if root.open_subkey_with_flags(&k, KEY_READ | flag).is_ok() {
                        note(format!(r"{label}:{view}\{k}"), "同名注册表项")
                    }
                }
            }
            if dir.len() < 4 {
                continue;
            }
            for key in [
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce",
            ] {
                if let Ok(k) = root.open_subkey_with_flags(key, KEY_READ | flag) {
                    for (n, _) in k.enum_values().flatten() {
                        if k.get_value::<String, _>(&n)
                            .is_ok_and(|v| references(&v, &dir))
                        {
                            note(format!(r"{label}:{view}\{key}\{n}"), "启动项引用安装路径")
                        }
                    }
                }
            }
        }
        if dir.len() < 4 {
            continue;
        }
        let env = if label == "HKCU" {
            "Environment"
        } else {
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
        };
        if let Ok(k) = root.open_subkey(env) {
            for (n, _) in k.enum_values().flatten() {
                if k.get_value::<String, _>(&n)
                    .is_ok_and(|v| references(&v, &dir))
                {
                    note(format!(r"{label}\{env}\{n}"), "环境变量引用安装路径")
                }
            }
        }
        for (key, sub, value, why) in [
            (
                r"SYSTEM\CurrentControlSet\Services",
                "",
                "ImagePath",
                "服务或驱动",
            ),
            (
                r"SOFTWARE\Classes\Applications",
                r"shell\open\command",
                "",
                "文件关联",
            ),
            (
                r"SOFTWARE\Classes\Directory\shell",
                "command",
                "",
                "资源管理器目录菜单",
            ),
            (
                r"SOFTWARE\Classes\*\shell",
                "command",
                "",
                "资源管理器文件菜单",
            ),
            (
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
                "",
                "",
                "应用路径",
            ),
        ] {
            let Ok(k) = root.open_subkey(key) else {
                continue;
            };
            for n in k.enum_keys().flatten() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let path = if sub.is_empty() {
                    n
                } else {
                    format!(r"{n}\{sub}")
                };
                if k.open_subkey(&path)
                    .and_then(|r| r.get_value::<String, _>(value))
                    .is_ok_and(|v| references(&v, &dir))
                {
                    note(format!(r"{label}\{key}\{path}"), why)
                }
            }
        }
    }
    if !app.id.is_empty() && list().iter().any(|v| v.id == app.id) {
        note(registry_path(app), "卸载登记仍存在")
    }
    rows.into_values().collect()
}
#[test]
fn exact_reference() {
    assert!(references(r#""D:\Demo\agent.exe" -v"#, r"d:\demo"));
    assert!(!references(r#"D:\DemoTools\agent.exe"#, r"d:\demo"));
    assert!(!references(r#"D:\App\agent.exe"#, ""));
}
