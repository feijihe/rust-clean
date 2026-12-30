#![windows_subsystem = "windows"]
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty()
        || args[0] == "--gui"
        || (args.len() == 1 && std::path::Path::new(&args[0]).is_absolute())
    {
        let target = args
            .last()
            .filter(|v| *v != "--gui")
            .map(|v| v.to_string_lossy().into_owned());
        rc_gui::run(target);
    } else {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // A GUI-subsystem executable has no console when launched from Explorer.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
        if let Err(e) = rc_cli::run() {
            eprintln!("RustClean: {e}");
            std::process::exit(1)
        }
    }
}
