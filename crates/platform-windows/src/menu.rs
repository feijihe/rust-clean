use super::*;
const CLASSES: [&str; 3] = ["Directory", "exefile", "lnkfile"];
const OWNER: &str = "RustClean.Owner";
fn base(class: &str) -> String {
    format!(r"Software\Classes\{class}\shell\RustClean")
}
fn exec(path: &str, verb: &str) -> String {
    format!(r#""{path}" --gui {verb} "%1""#)
}
fn configure(root: &RegKey, path: &str, enable: bool) -> std::io::Result<()> {
    for class in CLASSES {
        let key = base(class);
        match root.open_subkey(&key) {
            Ok(k) if k.get_value::<String, _>(OWNER).unwrap_or_default() != path => {
                return Err(std::io::Error::other("右键菜单已被其他程序或其他路径占用"));
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    for class in CLASSES {
        let key = base(class);
        if !enable {
            if let Ok(k) = root.open_subkey(&key)
                && k.get_value::<String, _>(OWNER).as_deref().ok() == Some(path)
            {
                root.delete_subkey_all(&key)?
            }
            continue;
        }
        let (k, _) = root.create_subkey(&key)?;
        k.set_value(OWNER, &path)?;
        k.set_value("MUIVerb", &"RustClean 净卸")?;
        k.set_value("SubCommands", &"")?;
        for (verb, title) in [
            ("uninstall", "卸载此应用…"),
            ("scan", "扫描关联文件"),
            ("info", "查看软件信息"),
        ] {
            let (v, _) = k.create_subkey(format!(r"shell\{verb}"))?;
            v.set_value("MUIVerb", &title)?;
            v.create_subkey("command")?
                .0
                .set_value("", &exec(path, verb))?;
        }
    }
    Ok(())
}
pub fn context_menu(enable: bool) -> Result<()> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_str().ok_or("程序路径不可用")?;
    if exe.contains('%') {
        return Err("含百分号的路径不支持注册菜单".into());
    }
    configure(&RegKey::predef(HKEY_CURRENT_USER), exe, enable).map_err(|e| e.to_string())
}
#[test]
fn quotes() {
    assert_eq!(
        exec(r"C:\My Tools\r.exe", "scan"),
        r#""C:\My Tools\r.exe" --gui scan "%1""#
    )
}
