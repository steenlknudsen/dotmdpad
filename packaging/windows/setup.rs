#![windows_subsystem = "windows"]

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus};
use std::time::{SystemTime, UNIX_EPOCH};

const PAYLOAD: &[u8] = include_bytes!(env!("DOTMDPAD_SETUP_PAYLOAD"));
const PROGRAM: &str = "dotmdpad.exe";

const MB_OKCANCEL: u32 = 0x0001;
const MB_ICONERROR: u32 = 0x0010;
const MB_ICONINFORMATION: u32 = 0x0040;
const IDCANCEL: i32 = 2;
const IDOK: i32 = 1;

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(
        owner: *mut std::ffi::c_void,
        text: *const u16,
        caption: *const u16,
        flags: u32,
    ) -> i32;
}

fn message(text: &str, flags: u32) -> i32 {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    // SAFETY: Both strings are null-terminated and live for the duration of the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide("dotMDpad Setup").as_ptr(),
            flags,
        )
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn create() -> io::Result<Self> {
        let parent = std::path::absolute(std::env::temp_dir())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id();
        for attempt in 0..16 {
            let dir = parent.join(format!("dotmdpad-setup-{pid}-{now:x}-{attempt}"));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create a fresh setup directory",
        ))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join(PROGRAM));
        let _ = fs::remove_dir(&self.0);
    }
}

fn run_installer() -> io::Result<ExitStatus> {
    let scratch = Scratch::create()?;
    let exe = scratch.0.join(PROGRAM);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&exe)?
        .write_all(PAYLOAD)?;
    Command::new(exe)
        .current_dir(&scratch.0)
        .arg("--install")
        .status()
}

fn main() -> ExitCode {
    match message(
        "Install or update dotMDpad for your Windows account?\n\n\
         This adds dotMDpad to the Start menu and does not require administrator rights.",
        MB_OKCANCEL | MB_ICONINFORMATION,
    ) {
        IDOK => {}
        IDCANCEL => return ExitCode::SUCCESS,
        _ => return ExitCode::FAILURE,
    }

    match run_installer() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) if status.code() == Some(1) => ExitCode::FAILURE, // dotMDpad already showed the error.
        result => {
            let error = match result {
                Ok(status) => format!("dotMDpad exited unexpectedly ({status})."),
                Err(e) => format!("Could not start the dotMDpad installer: {e}"),
            };
            message(&error, MB_ICONERROR);
            ExitCode::FAILURE
        }
    }
}
