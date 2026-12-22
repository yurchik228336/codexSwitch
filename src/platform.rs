use crate::{Result, desktop};
use std::{
    env,
    ffi::OsStr,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};
use windows_sys::Win32::{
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

pub fn find_codex() -> Result<PathBuf> {
    if let Some(cli) = desktop::installed_cli() {
        return Ok(cli);
    }
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("codex.exe"))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Не найден codex.exe. Установите Codex для Windows и повторите попытку.".into()
        })
}

pub fn launch(cli: &Path) -> Result<()> {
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
        Err(_) => Err("Нет доступа к каталогу профиля.".into()),
    }
}
fn single_link(path: &Path) -> bool {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
    };
    let Ok(f) = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)
    else {
        return false;
    };
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        GetFileInformationByHandle(f.as_raw_handle(), &mut info) != 0 && info.nNumberOfLinks == 1
    }
}

// Neither replace an existing destination nor copy files between volumes.
pub fn move_new(src: &Path, to: &Path) -> Result<()> {
    if unsafe {
        MoveFileExW(
            wide(src).as_ptr(),
            wide(to).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(format!(
            "Не удалось переместить профиль ({}). Закройте Codex и повторите попытку.",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
