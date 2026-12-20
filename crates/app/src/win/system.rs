//! Small Windows conveniences: Start with Windows, single instance, log file, console.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::CreateMutexW;

use super::wide;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "knobTrac";

/// Is knobTrac set to start with Windows (for this user)?
pub fn autostart_enabled() -> bool {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let mut size = 0u32;
    // SAFETY: size query only.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        ) == 0
    }
}

/// Turn Start with Windows on or off. Uses the per-user Run key: no admin rights, and
/// removing the value undoes it completely.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let key_name = wide(RUN_KEY);
    let value = wide(RUN_VALUE);
    // SAFETY: the key handle is closed before returning; data pointers outlive the calls.
    unsafe {
        let mut key: HKEY = null_mut();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_name.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        ) != 0
        {
            return Err("could not open the Run key".into());
        }
        let r = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = wide(&format!("\"{}\"", exe.display()));
            RegSetValueExW(
                key,
                value.as_ptr(),
                0,
                REG_SZ,
                cmd.as_ptr() as *const u8,
                (cmd.len() * 2) as u32,
            )
        } else {
            let r = RegDeleteValueW(key, value.as_ptr());
            if r == 2 {
                0
            } else {
                r
            } // already absent is fine
        };
        RegCloseKey(key);
        if r == 0 {
            Ok(())
        } else {
            Err(format!("registry error {r}"))
        }
    }
}

/// Returns false if another knobTrac is already running for this user.
pub fn single_instance() -> bool {
    let name = wide("Local\\knobTrac.single-instance");
    // SAFETY: the mutex handle is intentionally kept for the life of the process.
    unsafe {
        let h = CreateMutexW(null(), 0, name.as_ptr());
        !(h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}

/// When started from a terminal with --console, print there too.
pub fn attach_console() {
    // SAFETY: harmless if there is no parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

static LOG: Mutex<Option<File>> = Mutex::new(None);

pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("knobTrac")
}

pub fn log_path() -> PathBuf {
    data_dir().join("knobtrac.log")
}

/// Open the log file, keeping one previous log, and never letting it grow past ~1 MB per run.
pub fn open_log() {
    let path = log_path();
    let _ = std::fs::create_dir_all(data_dir());
    if std::fs::metadata(&path)
        .map(|m| m.len() > 1_000_000)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(&path, path.with_extension("old.log"));
    }
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(&path) {
        *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }
}

pub fn log(msg: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[knobTrac {secs}] {msg}");
    println!("{line}");
    if let Some(f) = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(f, "{line}");
    }
}
