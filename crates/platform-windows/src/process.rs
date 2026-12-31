use rc_core::Result;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{Foundation::*, System::Threading::*, UI::WindowsAndMessaging::*},
    core::{BOOL, PWSTR},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32EnumProcesses(ids: *mut u32, capacity: u32, used: *mut u32) -> i32;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    pub image: PathBuf,
    created: u64,
}
impl Running {
    fn query(pid: u32, buf: &mut [u16]) -> Option<Self> {
        let mut len = buf.len() as u32;
        let mut start = FILETIME::default();
        // Only query access. No terminate rights. Close the handle on both success and error.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let result = QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .and_then(|_| {
                GetProcessTimes(
                    h,
                    &mut start,
                    &mut FILETIME::default(),
                    &mut FILETIME::default(),
                    &mut FILETIME::default(),
                )
            });
            let _ = CloseHandle(h);
            result.ok()?;
        }
        Some(Self {
            pid,
            image: OsString::from_wide(&buf[..len as usize]).into(),
            created: (start.dwHighDateTime as u64) << 32 | start.dwLowDateTime as u64,
        })
    }
    pub fn label(&self) -> String {
        format!("PID {}   {}", self.pid, self.image.display())
    }
}
fn normalized(p: &Path) -> String {
    p.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}
fn under(file: &str, root: &str) -> bool {
    file == root
        || file
            .strip_prefix(root)
            .is_some_and(|suffix| suffix.starts_with('\\'))
}
pub fn running(paths: &[PathBuf]) -> Result<Vec<Running>> {
    let roots: Vec<_> = paths
        .iter()
        .filter(|p| p.is_absolute() && p.components().count() >= 4)
        .filter_map(|p| p.canonicalize().ok())
        .map(|p| normalized(&p))
        .collect();
    if roots.is_empty() {
        return Ok(vec![]);
    }
    let mut ids = vec![0u32; 1024];
    loop {
        let mut bytes = 0;
        let capacity = std::mem::size_of_val(ids.as_slice()) as u32;
        // The system writes at most capacity bytes and reports the actual byte count.
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), capacity, &mut bytes) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if bytes < capacity {
            ids.truncate(bytes as usize / 4);
            break;
        }
        if ids.len() >= 1 << 20 {
            return Err("无法完整枚举进程".into());
        }
        ids.resize(ids.len() * 2, 0);
    }
    let mut buf = vec![0u16; 32768];
    Ok(ids
        .into_iter()
        .filter(|&id| id != 0 && id != std::process::id())
        .filter_map(|id| Running::query(id, &mut buf))
        .filter(|p| {
            let image = normalized(&p.image);
            roots.iter().any(|root| under(&image, root))
        })
        .collect())
}
pub fn request_close(process: &Running) -> Result<usize> {
    struct State<'a> {
        process: &'a Running,
        sent: usize,
    }
    unsafe extern "system" fn visit(window: HWND, param: LPARAM) -> BOOL {
        // EnumWindows synchronously borrows the state for this callback only.
        let state = unsafe { &mut *(param.0 as *mut State<'_>) };
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == state.process.pid
                && IsWindowVisible(window).as_bool()
                && Running::query(pid, &mut vec![0; 32768]).as_ref() == Some(state.process)
                && PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
            {
                state.sent += 1
            }
        }
        BOOL(1)
    }
    let mut state = State { process, sent: 0 };
    unsafe { EnumWindows(Some(visit), LPARAM((&mut state as *mut State<'_>) as isize)) }
        .map_err(|e| e.to_string())?;
    Ok(state.sent)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries() {
        assert!(under(r"d:\app\bin\editor.exe", r"d:\app"));
        assert!(!under(r"d:\app2\bin\editor.exe", r"d:\app"));
        assert!(under(r"d:\app\bin.exe", r"d:\app\bin.exe"));
    }
    #[test]
    fn native_query() {
        let p = Running::query(std::process::id(), &mut vec![0; 32768]).unwrap();
        assert_eq!(
            normalized(&p.image),
            normalized(&std::env::current_exe().unwrap())
        );
        assert!(running(&[p.image]).unwrap().iter().all(|r| r.pid != p.pid));
    }
}
