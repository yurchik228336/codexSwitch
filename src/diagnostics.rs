//! Local diagnostics. Only static event names and numeric Windows codes may
//! reach the log. Never format actions, paths, RPC replies or error messages.
use crate::platform;
use std::{
    env, fs,
    io::{self, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME,
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
    System::SystemInformation::GetSystemTime,
};

const LIMIT: u64 = 512 * 1024;
static LOG: OnceLock<PathBuf> = OnceLock::new();
static WRITER: Mutex<()> = Mutex::new(());

pub fn init() {
    let Some(base) = env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return;
    };
    if base.is_absolute() {
        let _ = LOG.set(base.join("CodexSwitch").join("debug.log"));
        event("app.start");
    }
}

pub fn open() -> crate::Result<()> {
    let path = LOG.get().ok_or("Журнал недоступен.")?;
    // Reading the log must not rotate it or require write access.
    if !matches!(platform::regular(path, false), Ok(true)) {
        return Err("Не удалось открыть журнал в %LOCALAPPDATA%\\CodexSwitch.".into());
    }
    platform::open_log(path)
}

pub fn event(step: &'static str) {
    if let Some(path) = LOG.get() {
        let _ = record(path, step, None);
    }
}

pub fn failure(step: &'static str, error: &io::Error) {
    if let Some(path) = LOG.get() {
        let _ = record(path, step, error.raw_os_error());
    }
}

fn action_name(op: &str) -> &'static str {
    match op {
        "refresh" => "action.refresh",
        "add" => "action.add",
        "switch" => "action.switch",
        "remove" => "action.remove",
        "open" => "action.open",
        "import" | "confirmImport" => "action.import",
        "export" => "action.export",
        "discardBroken" => "action.discard",
        "settings" | "alerts" | "forget" | "rename" => "action.settings",
        _ => "action.unknown",
    }
}

pub fn action(op: &str) {
    event(action_name(op));
}

fn line(step: &'static str, code: Option<i32>) -> String {
    let mut t = SYSTEMTIME::default();
    unsafe { GetSystemTime(&mut t) };
    let os = code.map(|n| format!(" win32={n}")).unwrap_or_default();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z v{} {:?} {step}{os}\r\n",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        env!("CARGO_PKG_VERSION"),
        std::thread::current().id()
    )
}

fn record(path: &Path, step: &'static str, code: Option<i32>) -> io::Result<()> {
    let _guard = WRITER.lock().map_err(|_| io::ErrorKind::Other)?;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let entry = line(step, code);
    let mut file = log_file(path)?;
    if file.metadata()?.len() + entry.len() as u64 > LIMIT {
        drop(file);
        fs::rename(path, dir.join("debug.previous.log"))?;
        file = log_file(path)?;
    }
    file.write_all(entry.as_bytes())
}

fn log_file(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !platform::one_link(&file)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_lock_denial_is_logged() {
        // Run in a child so the real logger stays isolated from parallel tests.
        if env::var_os("CODEX_SWITCH_TEST_LOCK").is_some() {
            let home = tempfile::tempdir().unwrap();
            fs::create_dir_all(home.path().join("switch-profiles/manager.lock")).unwrap();
            init();
            assert!(crate::profiles::Profiles::new(home.path().into()).is_err());
            return;
        }
        let local = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "diagnostics::tests::windows_lock_denial_is_logged",
            ])
            .env("CODEX_SWITCH_TEST_LOCK", "1")
            .env("LOCALAPPDATA", local.path())
            .status()
            .unwrap();
        assert!(status.success());
        let text = fs::read_to_string(local.path().join("CodexSwitch/debug.log")).unwrap();
        assert!(text.contains("profiles.lock_open.failed win32=5"), "{text}");
        assert!(!text.contains("manager.lock"));
    }

    #[test]
    fn only_known_events_and_numeric_errors_reach_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("debug.log");
        record(&path, action_name("switch"), None).unwrap();
        record(&path, action_name("user@example.org\nsecret"), None).unwrap();
        record(&path, "server.spawn.failed", Some(5)).unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.contains("action.switch") && text.contains("action.unknown"));
        assert!(text.contains("server.spawn.failed win32=5"));
        assert!(!text.contains("secret") && !text.contains('@'));
        assert!(!text.contains(&*tmp.path().to_string_lossy()));
    }

    #[test]
    fn rotates_and_refuses_hard_links() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("debug.log");
        fs::write(&path, vec![b'x'; LIMIT as usize]).unwrap();
        record(&path, "app.start", None).unwrap();
        let old = tmp.path().join("debug.previous.log");
        assert_eq!(fs::metadata(old).unwrap().len(), LIMIT);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() < 200 && text.contains("app.start"));
        fs::hard_link(&path, tmp.path().join("other")).unwrap();
        assert!(record(&path, "action.switch", None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
}
