use rc_core::{App, Item, Result, Risk, now};
use rc_platform_windows as win;
use rc_storage::Store;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

pub fn discover(a: &App, all: &[App], drives: &[PathBuf], cancel: &rc_core::Progress) -> Vec<Item> {
    let settings = rc_storage::settings().unwrap_or_default();
    let extras: Vec<_> = settings
        .rules
        .into_iter()
        .filter(|r| r.name.eq_ignore_ascii_case(&a.name))
        .flat_map(|r| r.paths)
        .map(|p| PathBuf::from(win::expand(&p.to_string_lossy())))
        .filter(|p| p.is_absolute())
        .collect();
    let mut rows = rc_scanner::scan(a, all, &extras, drives, cancel);
    for row in &mut rows {
        if row.reason.contains("规则") || row.reason.contains("磁盘") || row.stamp.is_none() {
            row.risk = Risk::Protected;
        }
    }
    rows.extend(win::associations(a, cancel));
    if !cancel.checkpoint()
        && let Some(key) = win::settings_key::candidate(a, all)
    {
        rows.retain(|r| {
            !["32", "64"].iter().any(|view| {
                r.path.to_string_lossy().eq_ignore_ascii_case(&format!(
                    r"HKCU:{view}\SOFTWARE\{}\{}",
                    a.publisher, a.name
                ))
            })
        });
        rows.push(key);
    }
    if settings.other_users
        && rc_scanner::safe_component(&a.name)
        && let Some(current) = std::env::var_os("USERPROFILE").map(PathBuf::from)
        && let Some(parent) = current.parent()
        && let Ok(dirs) = parent.read_dir()
    {
        for dir in dirs.flatten() {
            if cancel.checkpoint() {
                break;
            }
            if !dir.file_type().is_ok_and(|f| f.is_dir())
                || rc_scanner::linked(&dir.path())
                || rc_scanner::key(&dir.path()) == rc_scanner::key(&current)
            {
                continue;
            }
            for sub in ["Local", "Roaming", "LocalLow"] {
                let path = dir.path().join("AppData").join(sub).join(&a.name);
                if path.exists() && !rc_scanner::linked(&path) {
                    rows.push(Item {
                        registry: None,
                        path,
                        risk: Risk::Protected,
                        reason: "其他用户同名目录，仅查看".into(),
                        stamp: None,
                        bytes: 0,
                    });
                }
            }
        }
    }
    rows
}
pub fn identify(q: &str, all: &[App], history: bool) -> Result<App> {
    match win::resolve(all, q) {
        Err(_)
            if history
                && rc_scanner::safe_component(q)
                && !all.iter().any(|a| a.name.eq_ignore_ascii_case(q)) =>
        {
            Ok(App {
                name: q.into(),
                ..Default::default()
            })
        }
        res => res,
    }
}
fn guid(s: &str) -> bool {
    s.len() == 38
        && s.starts_with('{')
        && s.ends_with('}')
        && s[1..37].bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
pub fn command(a: &App) -> Result<(PathBuf, String)> {
    if a.id.is_empty() {
        return Err("没有注册的卸载入口，请先扫描".into());
    }
    if a.msi {
        let id = a.id.splitn(3, ':').nth(2).unwrap_or("");
        let product = if guid(id) {
            id
        } else {
            let start = a.command.find('{').ok_or("缺少 MSI 产品编号")?;
            a.command
                .get(start..start + 38)
                .filter(|s| guid(s))
                .ok_or("无效 MSI 产品编号")?
        };
        return Ok((
            PathBuf::from(std::env::var_os("SystemRoot").ok_or("找不到系统目录")?)
                .join("System32/msiexec.exe"),
            format!("/x {product}"),
        ));
    }
    let raw = win::expand(a.command.trim());
    let (exe, args) = win::split_exe(&raw).ok_or("未找到可明确识别的卸载程序，请先扫描")?;
    let p = PathBuf::from(exe);
    if !p.is_absolute()
        || !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"))
        || !p.is_file()
        || rc_scanner::linked(&p)
    {
        return Err("官方卸载程序缺失、路径不明确或包含链接，请改用扫描".into());
    }
    let file = p
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if matches!(
        file.as_str(),
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "rundll32.exe"
            | "mshta.exe"
            | "reg.exe"
            | "regsvr32.exe"
    ) {
        return Err("不直接执行脚本或系统命令，请前往 Windows 设置核对".into());
    }
    Ok((p, args.trim().to_owned()))
}
pub fn preview(a: &App) -> Result<String> {
    let (exe, args) = command(a)?;
    Ok(format!("\"{}\" {}", exe.display(), args))
}
pub fn official(a: &App) -> Result<String> {
    let current = win::list()
        .into_iter()
        .find(|b| b.id == a.id)
        .ok_or("卸载记录已变化，请刷新")?;
    if current != *a {
        return Err("软件信息发生变化，请刷新".into());
    }
    let (exe, args) = command(&current)?;
    let db = Store::open()?;
    let id = format!("{}-{}", a.id, now());
    let record = |s: &str, detail: &str| db.log(&id, s, &a.name, &a.folder(), detail);
    record(
        "卸载前快照",
        &format!("{} | {} | {}", a.version, a.publisher, preview(a)?),
    )?;
    let mut cmd = Command::new(&exe);
    if !args.is_empty() {
        cmd.raw_arg(&args);
    }
    let code = match cmd.status() {
        Ok(s) => s.code().unwrap_or(-1),
        Err(e) if e.raw_os_error() == Some(740) && a.id.starts_with("HKLM:") => {
            if win::list().iter().all(|b| b != a) || command(a)? != (exe.clone(), args.clone()) {
                return Err("卸载入口已变化，取消执行".into());
            }
            win::run_vendor_with_uac(&exe, &args).inspect_err(|e| {
                let _ = record("提权取消或失败", e);
            })?
        }
        Err(e) => {
            record("启动失败", &e.to_string())?;
            return Err(e.to_string());
        }
    };
    let msg = match code {
        0 if win::list().iter().all(|v| v.id != a.id) => "官方卸载程序已退出，安装记录已移除",
        0 => "安装记录仍存在，请核对卸载结果",
        1641 | 3010 if a.msi => "卸载后需要重启，暂不清理",
        1602 if a.msi => "用户已取消卸载",
        _ => "卸载未确认完成，请检查退出码",
    };
    record(msg, &format!("退出码 {code}"))?;
    if code == 0 && msg.contains("已移除") {
        Ok(msg.into())
    } else {
        Err(format!("{msg} ({code})"))
    }
}
pub fn quarantine(a: &App, items: &[Item]) -> Result<Vec<String>> {
    let db = Store::open()?;
    let all = win::list();
    if items.is_empty() {
        return Err("未选择项目".into());
    }
    for item in items {
        if items
            .iter()
            .any(|other| item.path != other.path && item.path.starts_with(&other.path))
        {
            return Err("请勿同时选择上级和下级目录".into());
        }
    }
    let fresh = discover(a, &all, &[], &rc_core::Progress::default());
    for item in items {
        if !fresh.contains(item) || item.risk == Risk::Protected {
            return Err("项目已变化或受保护，请重新扫描".into());
        }
    }
    let paths: Vec<_> = items.iter().map(|i| i.path.clone()).collect();
    let active = win::process::running(&paths)?;
    if !active.is_empty() {
        return Err(format!(
            "以下程序仍在运行，请保存工作并退出后重试\n{}",
            active
                .iter()
                .map(|p| p.label())
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    items
        .iter()
        .map(|i| rc_quarantine::isolate(&db, a, &all, i))
        .collect()
}
pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        return Err("目录不存在".into());
    }
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn msi() {
        let a = App {
            id: "HKLM:64:{00112233-4455-6677-8899-AABBCCDDEEFF}".into(),
            msi: true,
            ..Default::default()
        };
        assert!(command(&a).unwrap().1.starts_with("/x {"));
        assert!(!guid("{foo}"));
    }
    #[test]
    fn no_shell() {
        let a = App {
            id: "test".into(),
            command: "cmd.exe /c echo".into(),
            ..Default::default()
        };
        assert!(command(&a).is_err());
    }
}
