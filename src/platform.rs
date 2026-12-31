use crate::{Result, desktop, diagnostics};
use std::{
    env,
    ffi::OsStr,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
};

pub fn hidden(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn windows() -> PathBuf {
    env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

pub fn open_log(path: &Path) -> Result<()> {
    Command::new(windows().join(r"System32\notepad.exe"))
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|_| {
            "Откройте %LOCALAPPDATA%\\CodexSwitch\\debug.log в текстовом редакторе.".into()
        })
}

fn access_error(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error().map(|code| code as u32),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    )
}

// Retry only failed Windows operations, never an RPC or an entire exchange.
fn retry_access<T>(mut perform: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut result = perform();
    for delay in [50, 100, 200, 400] {
        if !matches!(&result, Err(e) if access_error(e)) {
            break;
        }
        diagnostics::event("access.retry");
        thread::sleep(Duration::from_millis(delay));
        result = perform();
        if result.is_ok() {
            diagnostics::event("access.recovered");
        }
    }
    result
}

pub struct Cli {
    primary: PathBuf,
    alternatives: Vec<PathBuf>,
}

impl Cli {
    pub fn start<T>(&self, mut spawn: impl FnMut(&Path) -> io::Result<T>) -> Result<T> {
        retry_access(|| {
            let mut error = match spawn(&self.primary) {
                Ok(child) => return Ok(child),
                Err(e) => {
                    diagnostics::failure("server.spawn.failed", &e);
                    e
                }
            };
            for path in &self.alternatives {
                if !access_error(&error) && error.kind() != io::ErrorKind::NotFound {
                    break;
                }
                diagnostics::event("server.try_alternate_package");
                match spawn(path).inspect_err(|e| diagnostics::failure("server.alternate.failed", e)) {
                    Ok(child) => return Ok(child),
                    // A removed package must not mask a retryable denial.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => error = e,
                }
            }
            Err(error)
        })
        .map_err(|e| {
            if access_error(&e) {
                format!("Windows не разрешила запустить Codex App Server ({e}). Проверьте доступ к codex.exe и папке профиля. После обновления Codex нажмите F5.")
            } else {
                format!("Не удалось запустить Codex App Server. {e}")
            }
        })
    }
}

pub fn find_codex() -> Result<Cli> {
    // A denied Store executable must never redirect a profile to an arbitrary
    // second codex.exe from PATH. Only use other registered Codex packages.
    let mut installed = desktop::installed_clis()?.into_iter();
    if let Some(primary) = installed.next() {
        diagnostics::event("cli.store");
        return Ok(Cli {
            primary,
            alternatives: installed.collect(),
        });
    }
    diagnostics::event("cli.search_path");
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("codex.exe"))
        .find(|p| p.is_file())
        .map(|primary| Cli {
            primary,
            alternatives: Vec::new(),
        })
        .ok_or_else(|| {
            diagnostics::event("cli.not_found");
            "Не найден codex.exe. Установите Codex для Windows и повторите попытку.".into()
        })
}

pub fn launch(cli: &Cli) -> Result<()> {
    let cli = &cli.primary;
    let mut cmd = if cli
        .to_string_lossy()
        .to_lowercase()
        .contains(r"\openai.codex_")
    {
        let mut c = hidden(&windows().join("explorer.exe"));
        c.arg(format!(r"shell:AppsFolder\{}", desktop::APP_ID));
        c
    } else {
        let mut c = hidden(cli);
        c.arg("app");
        c
    };
    cmd.spawn()
        .inspect_err(|e| diagnostics::failure("desktop.launch.failed", e))
        .map(|_| ())
        .map_err(|_| "Не удалось открыть Codex. Запустите его через меню «Пуск».".into())
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}
pub fn error(message: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            wide("Codex Switch").as_ptr(),
            MB_ICONERROR,
        );
    }
}

pub fn login_url(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && matches!(
                u.host_str(),
                Some("auth.openai.com" | "auth0.openai.com" | "chatgpt.com")
            )
    })
}

pub fn regular(path: &Path, dir: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && if dir {
                    m.is_dir()
                } else {
                    m.is_file() && m.len() > 0 && single_link(path)
                } =>
        {
            Ok(true)
        }
        Ok(_) => {
            Err("Неподходящий файл или ссылка в каталоге профиля. Операция остановлена.".into())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => {
            diagnostics::failure("profile.metadata.failed", &e);
            Err("Нет доступа к каталогу профиля.".into())
        }
    }
}
fn single_link(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
    let Ok(f) = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)
        .inspect_err(|e| diagnostics::failure("profile.attributes.failed", e))
    else {
        return false;
    };
    one_link(&f)
}

pub fn one_link(f: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        GetFileInformationByHandle(f.as_raw_handle(), &mut info) != 0 && info.nNumberOfLinks == 1
    }
}

// Neither replace an existing destination nor copy files between volumes.
pub fn move_new(src: &Path, to: &Path) -> Result<()> {
    diagnostics::event(if to.ends_with("switch-pending") {
        "profile.stage"
    } else if src.ends_with("switch-pending") {
        "profile.unstage"
    } else {
        "profile.transfer"
    });
    let (src, to) = (wide(src), wide(to));
    retry_access(|| {
        if unsafe { MoveFileExW(src.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            let e = io::Error::last_os_error();
            diagnostics::failure("profile.move.failed", &e);
            return Err(e);
        }
        Ok(())
    })
    .map_err(|e| {
        if access_error(&e) {
            format!("Не удалось переместить файл профиля ({e}). Закройте Codex и Codex CLI, проверьте права на папки CODEX_HOME и switch-profiles и нажмите F5.")
        } else {
            format!("Не удалось переместить профиль ({e}). Закройте Codex и повторите попытку.")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_denial_retries_only_the_failed_operation() {
        for code in [5, 32, 33] {
            let mut attempts = 0;
            let result = retry_access(|| {
                attempts += 1;
                if attempts == 1 {
                    return Err(io::Error::from_raw_os_error(code));
                }
                Ok(42)
            });
            assert_eq!(result.unwrap(), 42);
            assert_eq!(attempts, 2);
        }
    }

    #[test]
    fn denied_cli_tries_another_registered_package_once() {
        let cli = Cli {
            primary: "old".into(),
            alternatives: vec!["new".into(), "unused".into()],
        };
        let mut calls = Vec::new();
        cli.start(|path| {
            calls.push(path.to_owned());
            if path == cli.primary {
                return Err(io::Error::from_raw_os_error(5));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, [Path::new("old"), Path::new("new")]);

        calls.clear();
        let err = cli
            .start(|path| {
                calls.push(path.to_owned());
                Err::<(), _>(io::Error::from_raw_os_error(193))
            })
            .unwrap_err();
        assert!(err.contains("193"));
        assert_eq!(calls, [Path::new("old")]);
    }

    #[test]
    fn permanent_denial_stops_and_identifies_the_step() {
        let cli = Cli {
            primary: "private-path".into(),
            alternatives: vec!["removed".into()],
        };
        let mut attempts = 0;
        let error = cli
            .start(|path| {
                if path != cli.primary {
                    return Err(io::Error::from_raw_os_error(2));
                }
                attempts += 1;
                Err::<(), _>(io::Error::from_raw_os_error(5))
            })
            .unwrap_err();
        assert_eq!(attempts, 5);
        assert!(error.contains("Codex App Server") && error.contains("os error 5"));
        assert!(!error.contains("private-path"));
    }

    #[test]
    fn only_openai_in_browser() {
        assert!(super::login_url(
            "https://auth.openai.com/oauth/authorize?x=1"
        ));
        for bad in [
            "https://auth.openai.com.fake.site",
            "file:///tmp",
            "http://auth.openai.com",
            "https://user@chatgpt.com",
            "javascript:alert()",
        ] {
            assert!(!super::login_url(bad));
        }
    }
}
