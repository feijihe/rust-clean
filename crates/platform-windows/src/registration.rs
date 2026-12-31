//! Detection is a hint, never permission to remove a registration.
mod backup;
use super::{App, expand, split_exe};
pub use backup::{isolate, paths, preview, recover};
use std::{
    io::ErrorKind,
    os::windows::fs::MetadataExt,
    path::{Component, PathBuf, Prefix},
};
use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::HSTRING};

pub fn missing(app: &App) -> Option<PathBuf> {
    if app.msi || app.command.is_empty() || app.id.is_empty() {
        return None;
    }
    let cmd = expand(&app.command);
    let (exe, _) = split_exe(&cmd)?;
    let path = PathBuf::from(exe);
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return None;
    };
    if !path.is_absolute()
        || !path.extension()?.eq_ignore_ascii_case("exe")
        || exe.contains(['%', '\0', '*', '?', '"', '<', '>', '|'])
        || exe[2..].contains(':')
        || exe.split(['\\', '/']).any(|s| s.ends_with(['.', ' ']))
        || path.components().count() < 4
    {
        return None;
    }
    // An offline volume, network path or denied access is not proof of absence.
    let root = HSTRING::from(format!("{}:\\", drive as char));
    if unsafe { GetDriveTypeW(&root) } != 3 || !matches!(path.try_exists(), Ok(false)) {
        return None;
    }
    for part in path.ancestors() {
        match part.symlink_metadata() {
            Ok(meta) if meta.file_attributes() & 0x400 == 0 && meta.is_dir() => {}
            Err(e) if e.kind() == ErrorKind::NotFound && part.parent().is_some() => {}
            _ => return None,
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_exe_is_independent_of_remaining_installation_files() {
        let file = std::env::current_exe().unwrap();
        let absent = file.with_file_name("RustClean missing test uninstall.exe");
        let mut app = App {
            id: "HKCU:64:Example".into(),
            location: file.parent().map(PathBuf::from),
            command: format!(r#""{}" /remove"#, absent.display()),
            ..App::default()
        };
        assert!(!app.missing());
        assert_eq!(missing(&app), Some(absent));
        app.msi = true;
        assert!(missing(&app).is_none());
        app.msi = false;
        app.command = file.display().to_string();
        assert!(missing(&app).is_none());
        for cmd in [
            "",
            "uninstall.exe",
            r"\\server\app\missing.exe",
            r"C:\App\..\bad.exe",
            r"C:\%UNKNOWN_RUSTCLEAN_VAR%\bad.exe",
            r"C:\App\bad.dll",
        ] {
            app.command = cmd.into();
            assert!(missing(&app).is_none(), "{cmd}");
        }
    }
}
