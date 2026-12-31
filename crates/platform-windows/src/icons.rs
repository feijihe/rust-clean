use super::{App, paths::icon_source};
use std::path::{Component, Path, PathBuf, Prefix};
use windows::{
    Win32::{
        Graphics::Gdi::*,
        Storage::FileSystem::GetDriveTypeW,
        UI::{
            Shell::SHDefExtractIconW,
            WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON},
        },
    },
    core::{HSTRING, Owned},
};

pub const SIZE: u32 = 48;

/// Everything needed to load an icon, independent of list order and selection.
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct IconSource {
    display: String,
    name: String,
    location: Option<PathBuf>,
}

impl From<&App> for IconSource {
    fn from(app: &App) -> Self {
        Self {
            // Some installers leave trailing bytes after the registry string.
            display: app
                .icon
                .split('\0')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_start_matches('@')
                .to_owned(),
            name: app.name.clone(),
            location: app.location.clone(),
        }
    }
}

impl IconSource {
    /// Read only icon resources. Never invoke a registered command or file handler.
    pub fn load_bgra(&self) -> Option<Vec<u8>> {
        let registered = icon_source(&self.display, self.location.as_deref());
        if let Some((ref file, index)) = registered
            && let Some(pixels) = extract(file, index)
        {
            return Some(pixels);
        }
        let dir = self.location.as_deref()?;
        if !local(dir) {
            return None;
        }
        if dir.is_file() {
            return extract(dir, 0);
        }
        let name = normalized(&self.name);
        let folder = normalized(dir.file_name()?.to_str()?);
        // Some installers move the .ico to the installation root on upgrade.
        if let Some((file, index)) = registered
            && file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ico"))
            && file.parent() != Some(dir)
            && let Some(filename) = file.file_name()
            && let Some(pixels) = extract(&dir.join(filename), index)
        {
            return Some(pixels);
        }
        // Bound the search to the root and its conventional binary directory.
        matching_icon(dir, &name, &folder).or_else(|| {
            let bin = dir.join("bin");
            if bin.symlink_metadata().ok()?.file_type().is_dir() {
                matching_icon(&bin, &name, &folder)
            } else {
                None
            }
        })
    }
}

fn matching_icon(dir: &Path, name: &str, folder: &str) -> Option<Vec<u8>> {
    let mut standalone = None;
    let mut icon_count = 0;
    let candidate = dir
        .read_dir()
        .ok()?
        .take(256)
        .flatten()
        .filter_map(|item| {
            let file = item.path();
            if file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ico"))
            {
                icon_count += 1;
                standalone = Some(file.clone());
            }
            let score = rank(&file, name, folder)?;
            Some((score, file))
        })
        .max();
    if let Some((_, file)) = candidate
        && let Some(pixels) = extract(&file, 0)
    {
        return Some(pixels);
    }
    // Use a lone .ico only for a folder named after this application.
    if icon_count == 1 && folder.chars().count() >= 3 && name.contains(folder) {
        return extract(&standalone?, 0);
    }
    None
}

fn normalized(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn rank(file: &Path, name: &str, folder: &str) -> Option<(u8, usize)> {
    let ext = file.extension()?.to_str()?;
    if !ext.eq_ignore_ascii_case("exe") && !ext.eq_ignore_ascii_case("ico") {
        return None;
    }
    let stem = normalized(file.file_stem()?.to_str()?);
    if stem.is_empty()
        || ["unins", "setup", "update", "msiexec", "crash"]
            .iter()
            .any(|s| stem.starts_with(s))
    {
        return None;
    }
    let priority = if stem == name {
        3
    } else if stem == folder {
        2
    } else if stem.chars().count() >= 3 && name.starts_with(&stem) {
        1
    } else {
        return None;
    };
    Some((priority, stem.len()))
}

fn local(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    if !path.is_absolute() {
        return false;
    }
    let root = HSTRING::from(format!("{}:\\", letter as char));
    // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_CDROM, DRIVE_RAMDISK. Skip mapped shares.
    matches!(unsafe { GetDriveTypeW(&root) }, 2 | 3 | 5 | 6)
}

fn extract(file: &Path, index: i32) -> Option<Vec<u8>> {
    if !local(file) || !file.is_file() {
        return None;
    }
    let file = HSTRING::from(file.as_os_str());
    // SHDefExtractIcon returns a private HICON. Owned releases it with DestroyIcon.
    unsafe {
        let mut icon = Owned::<HICON>::default();
        SHDefExtractIconW(&file, index, 0, Some(&mut *icon), None, SIZE)
            .ok()
            .ok()?;
        if icon.is_invalid() {
            return None;
        }
        render(*icon)
    }
}

struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

fn render(icon: HICON) -> Option<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE as i32,
            biHeight: -(SIZE as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // A top-down 32-bit DIB has no row padding. Drop the DC before its selected
    // bitmap, and flush GDI before reading or overwriting the bitmap's memory.
    unsafe {
        let bitmap =
            Owned::new(CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?);
        if bits.is_null() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let dc = MemoryDc(dc);
        if SelectObject(dc.0, (*bitmap).into()).is_invalid() {
            return None;
        }
        let draw = |background: u8| {
            let len = (SIZE * SIZE * 4) as usize;
            std::ptr::write_bytes(bits.cast::<u8>(), background, len);
            DrawIconEx(
                dc.0,
                0,
                0,
                icon,
                SIZE as i32,
                SIZE as i32,
                0,
                None,
                DI_NORMAL,
            )
            .ok()?;
            GdiFlush().ok().ok()?;
            Some(std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec())
        };
        let mut black = draw(0)?;
        let white = draw(255)?;
        recover_alpha(&mut black, &white);
        black
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] != 0)
            .then_some(black)
    }
}

// Drawing twice recovers transparency for both legacy AND masks and alpha icons.
// GPUI expects straight BGRA, while the black rendering has premultiplied color.
fn recover_alpha(black: &mut [u8], white: &[u8]) {
    for (b, w) in black
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(white.as_chunks::<4>().0)
    {
        let alpha = 255 - w[0].saturating_sub(b[0]);
        b[3] = alpha;
        if alpha != 0 && alpha != 255 {
            let a = u32::from(alpha);
            for c in &mut b[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_resources_and_rejects_nonlocal_paths() {
        assert_eq!(
            icon_source(r#""D:\My, App\示例.dll", -42"#, None),
            Some((PathBuf::from(r"D:\My, App\示例.dll"), -42))
        );
        assert_eq!(
            icon_source(r"C:\demo,1.ico", None),
            Some((PathBuf::from(r"C:\demo,1.ico"), 0))
        );
        assert!(!local(Path::new(r"\\server\share\demo.exe")));
        assert!(!local(Path::new(r"\\?\C:\demo.exe")));
        assert!(!local(Path::new(r"C:demo.exe")));
    }

    #[test]
    fn resolves_relative_icons_inside_the_application_only() {
        let dir = Some(Path::new(r"D:\Demo"));
        assert_eq!(
            icon_source(r".\res\icon.ico,0", dir),
            Some((PathBuf::from(r"D:\Demo\res\icon.ico"), 0))
        );
        assert!(icon_source(r"..\outside.dll", dir).is_none());
        assert!(icon_source(r"C:icon.ico", dir).is_none());
        assert!(icon_source("icon.ico", None).is_none());
        let source = IconSource::from(&App {
            icon: "icon.ico\0stale bytes".into(),
            ..Default::default()
        });
        assert_eq!(source.display, "icon.ico");
    }

    #[test]
    fn prefers_matching_executable_to_helpers() {
        let score = |file: &str| rank(Path::new(file), "myapp20", "myapp");
        assert!(score("My App.EXE") > score("my.exe"));
        assert!(score("My App.ico").is_some());
        assert!(score("My App Helper.exe").is_none());
        assert!(score("unins000.exe").is_none());
        assert!(score("My App.txt").is_none());
    }

    #[test]
    fn preserves_transparency_and_color() {
        let mut pixels = [0, 0, 0, 0, 64, 32, 128, 0, 2, 3, 4, 0];
        recover_alpha(
            &mut pixels,
            &[255, 255, 255, 0, 191, 159, 255, 0, 2, 3, 4, 0],
        );
        assert_eq!(pixels, [0, 0, 0, 0, 128, 64, 255, 128, 2, 3, 4, 255]);
    }

    #[test]
    #[ignore = "manually measure icon coverage against local Windows installations"]
    fn installed_icon_coverage() {
        let apps = crate::list();
        let mut distinct = std::collections::HashSet::new();
        let mut found = 0;
        for app in &apps {
            if let Some(pixels) = IconSource::from(app).load_bgra() {
                found += 1;
                distinct.insert(pixels);
            }
        }
        println!(
            "Loaded {found}/{} application icons ({} distinct)",
            apps.len(),
            distinct.len()
        );
    }

    #[test]
    fn extracts_distinct_shell_resources() {
        let load = |index| {
            IconSource::from(&App {
                icon: format!(r#""%SystemRoot%\System32\shell32.dll",{index}"#),
                ..Default::default()
            })
            .load_bgra()
            .unwrap()
        };
        let first = load(0);
        assert_eq!(first.len(), (SIZE * SIZE * 4) as usize);
        assert!(first.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
        assert!(first != load(3));
    }
}
