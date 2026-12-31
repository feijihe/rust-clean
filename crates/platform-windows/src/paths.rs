use super::*;
/// Resolve the executable explicitly. Never ask Windows to guess which component
/// of an unquoted path with spaces should be treated as the executable.
pub fn split_exe(raw: &str) -> Option<(&str, &str)> {
    let s = raw.trim();
    if let Some(q) = s.strip_prefix('"') {
        let (exe, args) = q.split_once('"')?;
        if !args.is_empty() && !args.starts_with(char::is_whitespace) {
            return None;
        }
        return Some((exe, args.trim()));
    }
    let lowered = s.to_ascii_lowercase();
    let (i, _) = lowered.match_indices(".exe").find(|(i, _)| {
        let tail = &s[i + 4..];
        tail.is_empty() || tail.starts_with(char::is_whitespace)
    })?;
    let (exe, args) = s.split_at(i + 4);
    if exe.contains('"') {
        return None;
    }
    Some((exe, args.trim()))
}
pub(super) fn icon_source(s: &str, location: Option<&Path>) -> Option<(PathBuf, i32)> {
    let (base, index) = s
        .rsplit_once(',')
        .and_then(|(base, suffix)| Some((base, suffix.trim().parse().ok()?)))
        .unwrap_or((s, 0));
    let file = PathBuf::from(expand(base.trim().trim_matches('"')));
    if file.is_absolute() {
        return Some((file, index));
    }
    // Resolve relative icons only within the registered installation, never
    // against RustClean's working directory or via a drive-relative prefix.
    if file.file_name().is_none()
        || !file.components().all(|part| {
            matches!(
                part,
                std::path::Component::CurDir | std::path::Component::Normal(_)
            )
        })
    {
        return None;
    }
    Some((location?.join(file), index))
}
pub fn icon_file(s: &str) -> Option<PathBuf> {
    icon_source(s, None).map(|(file, _)| file)
}
pub fn infer_location(icon: &str, command: &str) -> Option<PathBuf> {
    let from_icon =
        icon_file(icon).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")));
    let from_command = split_exe(command)
        .and_then(|(exe, _)| path(exe))
        .filter(|p| {
            let f = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            f.starts_with("unins") || f.starts_with("uninst") || f == "update.exe"
        });
    for candidate in [from_command, from_icon].into_iter().flatten() {
        let Some(dir) = candidate.parent() else {
            continue;
        };
        let s = dir.to_string_lossy().to_lowercase();
        if dir.components().count() < 4
            || !matches!(dir.components().next(),Some(std::path::Component::Prefix(pre)) if matches!(pre.kind(),std::path::Prefix::Disk(_)))
        {
            continue;
        }
        if s.split(['\\', '/']).any(|v| {
            matches!(
                v,
                "windows"
                    | "temp"
                    | "common files"
                    | "package cache"
                    | "installer"
                    | "windowsapps"
                    | "system32"
                    | "programdata"
                    | "downloads"
                    | "desktop"
            )
        }) {
            continue;
        }
        if matches!(
            dir.file_name()?.to_string_lossy().to_lowercase().as_str(),
            "programs" | "bin" | "appdata" | "local" | "roaming" | "tools" | "applications"
        ) {
            continue;
        }
        if candidate.is_file() {
            return Some(dir.to_owned());
        }
    }
    None
}
#[test]
fn command_parser() {
    let s = r#"D:\My Programs\示例\uninstall.exe /x "abc""#;
    assert_eq!(
        split_exe(s),
        Some((r"D:\My Programs\示例\uninstall.exe", r#"/x "abc""#))
    );
    assert!(split_exe(r#""D:\demo.exe"--x"#).is_none());
    assert_eq!(
        icon_file(r#""D:\My, App\demo.exe",-1"#).unwrap(),
        PathBuf::from(r"D:\My, App\demo.exe")
    );
    assert!(infer_location(r"C:\Windows\System32\msiexec.exe", "").is_none())
}
