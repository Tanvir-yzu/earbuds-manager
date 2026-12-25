//! Minimal structured file logger writing `YYYY-MM-DD HH:MM:SS LEVEL [module] message`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init() -> Option<PathBuf> {
    let dir = crate::config::app_data_dir().join("logs");
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join("earbuds-manager.log");
    // Verify the path is writable once at startup.
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    let _ = LOG_PATH.set(path.clone());
    Some(path)
}

pub fn info(module: &str, message: impl AsRef<str>) {
    write("INFO", module, message.as_ref());
}

pub fn warn(module: &str, message: impl AsRef<str>) {
    write("WARN", module, message.as_ref());
}

pub fn error(module: &str, message: impl AsRef<str>) {
    write("ERROR", module, message.as_ref());
}

fn write(level: &str, module: &str, message: &str) {
    let Some(path) = LOG_PATH.get() else {
        return;
    };
    let line = format!(
        "{} {:<5} [{}] {}\n",
        timestamp(),
        level,
        module,
        message.replace(['\r', '\n'], " ")
    );
    // Open per write so restarts and multiple processes never hold a stale handle.
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

fn timestamp() -> String {
    #[cfg(windows)]
    {
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        "0000-00-00 00:00:00".to_string()
    }
}
