mod associations;
pub mod icons;
mod menu;
mod paths;
pub mod process;
pub mod registration;
pub mod settings_key;
pub use associations::associations;
pub use menu::context_menu;
pub use paths::split_exe;

/// Invoked only for a user-confirmed machine uninstaller returning ERROR_ELEVATION_REQUIRED.
pub fn run_vendor_with_uac(exe: &Path, args: &str) -> Result<i32> {
    use windows::{
        Win32::{
            Foundation::{CloseHandle, WAIT_OBJECT_0},
            System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
            UI::WindowsAndMessaging::SW_SHOWNORMAL,
        },
        core::{HSTRING, w},
    };
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // Keep the strings alive until the shell returns, then release its process handle once.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let launched = ShellExecuteExW(&mut info);
        if init.is_ok() {
            CoUninitialize()
        }
        launched.map_err(|e| e.to_string())?;
        if info.hProcess.is_invalid() {
            return Err("无法跟踪卸载程序".into());
        }
        let mut code = 0;
        let ok = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code).is_ok();
        let _ = CloseHandle(info.hProcess);
        if ok {
            Ok(code as i32)
        } else {
            Err("无法获取卸载结果".into())
        }
    }
}
use rc_core::{App, Result};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{Interface, PCWSTR},
};
use winreg::{RegKey, enums::*};
const KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

pub fn expand(s: &str) -> String {
    let mut result = String::new();
    for (i, part) in s.split('%').enumerate() {
        if i % 2 == 1 {
            result.push_str(&std::env::var(part).unwrap_or_else(|_| format!("%{part}%")))
        } else {
            result.push_str(part)
        }
    }
    result
}
fn path(value: &str) -> Option<PathBuf> {
    let p = PathBuf::from(expand(value.trim().trim_matches('"')));
    p.is_absolute().then_some(p)
}
pub fn list() -> Vec<App> {
    let mut all = Vec::new();
    for (root, label) in [(HKEY_CURRENT_USER, "HKCU"), (HKEY_LOCAL_MACHINE, "HKLM")] {
        for (flag, view) in [(KEY_WOW64_64KEY, "64"), (KEY_WOW64_32KEY, "32")] {
            let Ok(base) = RegKey::predef(root).open_subkey_with_flags(KEY, KEY_READ | flag) else {
                continue;
            };
            for id in base.enum_keys().flatten() {
                let Ok(k) = base.open_subkey_with_flags(&id, KEY_READ | flag) else {
                    continue;
                };
                let text = |field: &str| {
                    k.get_value::<String, _>(field)
                        .unwrap_or_default()
                        .trim()
                        .to_string()
                };
                let num = |field: &str| k.get_value::<u32, _>(field).unwrap_or_default();
                let name = text("DisplayName");
                if name.is_empty()
                    || num("SystemComponent") == 1
                    || !text("ParentKeyName").is_empty()
                {
                    continue;
                }
                let command = text("UninstallString");
                let location = path(&text("InstallLocation"));
                let icon = text("DisplayIcon");
                let inferred = location.is_none();
                let location = location.or_else(|| paths::infer_location(&icon, &command));
                let mut a = App {
                    id: format!("{label}:{view}:{id}"),
                    name,
                    publisher: text("Publisher"),
                    version: text("DisplayVersion"),
                    date: text("InstallDate"),
                    size_kb: num("EstimatedSize") as u64,
                    inferred: inferred && location.is_some(),
                    location,
                    msi: num("WindowsInstaller") == 1 || command.to_lowercase().contains("msiexec"),
                    command,
                    view: view.into(),
                    icon,
                    ..Default::default()
                };
                a.missing_uninstaller = registration::missing(&a);
                a.index();
                if label == "HKCU"
                    && view == "32"
                    && all.iter().any(|x: &App| {
                        x.id == format!("HKCU:64:{id}")
                            && x.command == a.command
                            && x.location == a.location
                    })
                {
                    continue;
                }
                all.push(a);
            }
        }
    }
    all.sort_by_cached_key(|a| a.name.to_lowercase());
    all
}
pub fn registry_path(a: &App) -> String {
    registration_path(&a.id)
}
fn registration_path(id: &str) -> String {
    let mut parts = id.splitn(3, ':');
    let root = parts.next().unwrap_or("");
    let wow = if parts.next() == Some("32") && root == "HKLM" {
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"
    } else {
        KEY
    };
    format!(r"{root}\{wow}\{}", parts.next().unwrap_or(""))
}
pub fn shortcut(file: &Path) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    let file: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // All COM interfaces are dropped before balancing the apartment initialization.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let read = || -> windows::core::Result<PathBuf> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let persist: IPersistFile = link.cast()?;
            persist.Load(PCWSTR(file.as_ptr()), STGM_READ)?;
            let mut buf = [0u16; 32768];
            link.GetPath(&mut buf, std::ptr::null_mut(), 0)?;
            let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            Ok(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
        };
        let res = read();
        if init.is_ok() {
            CoUninitialize()
        }
        res.map_err(|e| e.to_string())
    }
}
pub fn resolve(all: &[App], query: &str) -> Result<App> {
    let query = query.trim().trim_matches('"');
    if query.is_empty() {
        return Err("请指定名称或路径".into());
    }
    if let Some(a) = all.iter().find(|a| a.id.eq_ignore_ascii_case(query)) {
        return Ok(a.clone());
    }
    let mut p = PathBuf::from(query);
    if p.exists() && (p.is_absolute() || query.contains(['\\', '/'])) {
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            p = shortcut(&p)?
        }
        if !p.exists() {
            return Err("快捷方式目标不存在".into());
        }
        let file = p.is_file();
        if file && !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
            return Err("请选择目录、EXE 或快捷方式".into());
        }
        if !p.is_absolute() {
            p = std::path::absolute(p).map_err(|e| e.to_string())?
        }
        let name = if file { p.file_stem() } else { p.file_name() }
            .ok_or("无效的安装路径")?
            .to_string_lossy()
            .to_string();
        let dir = if file {
            p.parent().unwrap().to_owned()
        } else {
            p.clone()
        };
        let same = |x: &Path, y: &Path| {
            x.to_string_lossy()
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(y.to_string_lossy().trim_end_matches('\\'))
        };
        let candidates: Vec<_> = all
            .iter()
            .filter(|a| {
                a.location.as_ref().is_some_and(|d| same(d, &dir))
                    || (file && paths::icon_file(&a.icon).is_some_and(|x| same(&x, &p)))
            })
            .collect();
        if candidates.len() > 1 {
            return Err("多个程序共享该路径，请用列表中的标识选择".into());
        }
        if let Some(a) = candidates.first() {
            return Ok((*a).clone());
        }
        let mut a = App {
            name,
            location: Some(if file { p } else { dir }),
            ..Default::default()
        };
        a.index();
        return Ok(a);
    }
    let hits: Vec<_> = all
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case(query))
        .collect();
    match hits.as_slice() {
        [a] => Ok((*a).clone()),
        [] => Err("没有精确匹配，请使用搜索或选择目录".into()),
        _ => Err("存在同名软件，请指定唯一 ID".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous() {
        let a = App {
            name: "Test".into(),
            id: "a".into(),
            ..Default::default()
        };
        let mut b = a.clone();
        b.id = "b".into();
        assert!(resolve(&[a.clone(), b.clone()], "Test").is_err());
        assert_eq!(resolve(&[a, b], "b").unwrap().id, "b");
    }
    #[test]
    fn no_fuzzy_execution() {
        let a = App {
            name: "Test".into(),
            ..Default::default()
        };
        assert!(resolve(&[a], "Tes").is_err());
    }
}
