use crate::{
    Result,
    alerts::Rules,
    codex, desktop, diagnostics,
    platform::{Cli, move_new, regular},
    stopped,
    transfer::Entry,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn home() -> Result<PathBuf> {
    let dir = env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".codex")))
        .ok_or("Не удалось определить домашнюю папку Codex.")?;
    if !dir.is_absolute() {
        return Err("Укажите абсолютный путь в CODEX_HOME.".into());
    }
    Ok(dir)
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub aliases: BTreeMap<String, String>,
    pub privacy: bool,
    pub interval: Option<u32>,
    pub alerts: Rules,
    pub pending: Vec<Entry>,
}

pub struct Profiles {
    pub main: PathBuf,
    root: PathBuf,
    pub prefs: Settings,
    _lock: fs::File,
}
const AUTH: &str = "auth.json";
const PENDING: &str = "switch-pending";
fn valid(s: &str) -> bool {
    s.len() == 18 && s.starts_with("p-") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

impl Profiles {
    pub fn new(main: PathBuf) -> Result<Self> {
        let root = main.join("switch-profiles");
        fs::create_dir_all(&root)
            .inspect_err(|e| diagnostics::failure("profiles.directory.failed", e))
            .map_err(|_| "Не удалось создать каталог switch-profiles.")?;
        regular(&root, true)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("manager.lock"))
            .inspect_err(|e| diagnostics::failure("profiles.lock_open.failed", e))
            .map_err(|_| "Не удалось открыть каталог менеджера.")?;
        lock.try_lock()
            .inspect_err(|_| diagnostics::event("profiles.lock.failed"))
            .map_err(|_| "Codex Switch уже открыт. Перейдите к его окну.".to_owned())?;
        let prefs = fs::read(root.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Ok(Self {
            main,
            root,
            prefs,
            _lock: lock,
        })
    }
    pub fn save(&mut self, prefs: Settings) -> Result<()> {
        let tmp = self.root.join("settings.tmp");
        let s = serde_json::to_vec(&prefs).unwrap();
        fs::write(&tmp, s)
            .and_then(|_| fs::rename(tmp, self.root.join("settings.json")))
            .inspect_err(|e| diagnostics::failure("settings.save.failed", e))
            .map_err(|_| "Не удалось сохранить настройки.")?;
        self.prefs = prefs;
        Ok(())
    }
    pub fn directory(&self, slot: &str) -> Result<PathBuf> {
        if slot == "main" {
            return Ok(self.main.clone());
        }
        if valid(slot) && regular(&self.root.join(slot), true)? {
            return Ok(self.root.join(slot));
        }
        Err("Профиль не найден. Обновите список.".into())
    }
    pub fn discard_broken(&self, slot: &str) -> Result<()> {
        if !valid(slot) || !regular(&self.root, true)? {
            return Err("Удалять можно только дополнительные профили.".into());
        }
        let dir = self.directory(slot)?;
        if regular(&dir.join(PENDING), false)? {
            return Err("Сначала завершите восстановление после переключения.".into());
        }
        let auth = dir.join(AUTH);
        if regular(&auth, false)? {
            fs::remove_file(auth)
                .inspect_err(|e| diagnostics::failure("profile.remove.failed", e))
                .map_err(|_| "Не удалось удалить локальные данные входа.")?;
        }
        Ok(())
    }
    pub fn slots(&self) -> Result<Vec<String>> {
        let mut list = vec!["main".into()];
        for e in fs::read_dir(&self.root)
            .inspect_err(|e| diagnostics::failure("profiles.list.failed", e))
            .map_err(|_| "Не удалось открыть список профилей.")?
        {
            let e = e.map_err(|_| "Не удалось проверить профили.")?;
            let slot = e.file_name().to_string_lossy().to_string();
            if !valid(&slot) {
                continue;
            }
            let dir = self.directory(&slot)?;
            if regular(&dir.join(PENDING), false)? {
                if desktop::running()? {
                    return Err("Переключение было прервано. Закройте Codex и нажмите «Обновить» для восстановления.".into());
                }
                recover(&self.main, &dir)?;
            }
            if regular(&dir.join(AUTH), false)? {
                list.push(slot)
            }
        }
        list.sort();
        Ok(list)
    }
    fn check_store(&self) -> Result<()> {
        let cfg = self.main.join("config.toml");
        if cfg
            .try_exists()
            .inspect_err(|e| diagnostics::failure("config.access.failed", e))
            .map_err(|_| "Нет доступа к настройкам.")?
        {
            let src = fs::read_to_string(cfg)
                .inspect_err(|e| diagnostics::failure("config.read.failed", e))
                .map_err(|_| "Не удалось прочитать параметры Codex.")?;
            let settings = toml::from_str::<toml::Table>(src.trim_start_matches('\u{feff}'))
                .map_err(|_| "Проверьте синтаксис config.toml.")?;
            if let Some(v) = settings.get("cli_auth_credentials_store")
                && v.as_str() != Some("file")
            {
                return Err("Переключение доступно только для файлового хранилища Codex. Настройки не изменены.".into());
            }
        }
        Ok(())
    }
    pub fn add(
        &self,
        cli: &Cli,
        cancel: &AtomicBool,
        show_link: impl FnOnce(&str, u64),
    ) -> Result<String> {
        self.check_store()?;
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let slot = format!("p-{id:016x}");
        let dir = self.root.join(&slot);
        fs::create_dir(&dir)
            .inspect_err(|e| diagnostics::failure("profile.create.failed", e))
            .map_err(|_| "Не удалось создать профиль входа.")?;
        codex::add(cli, &dir, cancel, show_link)?;
        if !regular(&dir.join(AUTH), false)? {
            return Err("Codex не сохранил файловый профиль.".into());
        }
        Ok(slot)
    }

    pub fn activate(
        &self,
        cli: &Cli,
        slot: &str,
        key: &str,
        current: Option<&str>,
        cancel: &AtomicBool,
        inform: impl Fn(&str),
    ) -> Result<codex::Identity> {
        self.check_store()?;
        if !valid(slot) || key.is_empty() || current == Some("") {
            return Err("Выберите другой аккаунт.".into());
        }
        let dir = self.directory(slot)?;
        if !regular(&dir.join(AUTH), false)?
            || regular(&dir.join(PENDING), false)?
            || current.is_some() != regular(&self.main.join(AUTH), false)?
        {
            return Err("Состояние профилей изменилось. Нажмите «Обновить».".into());
        }
        desktop::close_and_wait(cancel, &inform)?;
        inform("checking");
        diagnostics::event("switch.check");
        // The two profiles have independent Codex homes. Drop both helpers
        // before the final process check and before moving any file.
        let (candidate, live) = std::thread::scope(|scope| -> Result<_> {
            let other = scope.spawn(|| codex::identify(cli, &dir, true, cancel));
            let active = codex::identify(cli, &self.main, false, cancel);
            Ok((
                other
                    .join()
                    .map_err(|_| "Не удалось проверить выбранный профиль.")??,
                active?,
            ))
        })?;
        if candidate.as_ref().map(|a| a.key.as_str()) != Some(key) {
            return Err("Аккаунт изменился. Обновите список.".into());
        }
        if current != live.as_ref().map(|a| a.key.as_str())
            || current.is_some() != regular(&self.main.join(AUTH), false)?
        {
            return Err(
                "Профиль Codex изменился или использует другое хранилище. Обновите список.".into(),
            );
        }
        let again = regular(&dir.join(AUTH), false)?;
        stopped(cancel)?;
        if !again || desktop::running()? {
            return Err("Проверьте, что Codex закрыт, и повторите попытку.".into());
        }
        stopped(cancel)?;
        inform("switching");
        exchange(&self.main, &dir)?;
        diagnostics::event("switch.verify");
        // Past this point cancellation must not interrupt verification or rollback.
        let verify = codex::identify(cli, &self.main, false, &AtomicBool::new(false));
        if let Ok(Some(active)) = verify
            && active.key == key
        {
            return Ok(active);
        }
        if desktop::running()? {
            return Err("Codex запустился во время проверки. Проверьте текущий профиль.".into());
        }
        diagnostics::event("switch.rollback");
        if live.is_some() {
            exchange(&self.main, &dir)?
        } else {
            move_new(&self.main.join(AUTH), &dir.join(AUTH))?
        }
        Err("Codex не подтвердил выбранный аккаунт. Прежнее состояние восстановлено.".into())
    }
}

// Treat Codex's file as opaque. Never read or duplicate its contents. All moves
// use the same volume, with no overwrite, including after an interrupted switch.
fn exchange(main: &Path, other: &Path) -> Result<()> {
    let (a, b, stage) = (main.join(AUTH), other.join(AUTH), other.join(PENDING));
    if regular(&stage, false)? || !regular(&b, false)? {
        return Err("Профиль не готов к переключению.".into());
    }
    if !regular(&a, false)? {
        return move_new(&b, &a);
    }
    move_new(&a, &stage)?;
    if let Err(e) = move_new(&b, &a) {
        diagnostics::event("profile.restore_original");
        move_new(&stage, &a)?;
        return Err(e);
    }
    if move_new(&stage, &b).is_err() {
        recover(main, other)?;
    }
    Ok(())
}
fn recover(main: &Path, other: &Path) -> Result<()> {
    diagnostics::event("profile.recover");
    let (a, b, stage) = (main.join(AUTH), other.join(AUTH), other.join(PENDING));
    match (regular(&a, false)?, regular(&b, false)?) {
        (false, true) => move_new(&stage, &a),
        (true, false) => move_new(&stage, &b),
        _ => Err("Неоднозначное состояние профилей. Файлы оставлены без изменений.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().to_owned();
        let b = a.join("other");
        fs::create_dir(&b).unwrap();
        fs::write(a.join(AUTH), "first").unwrap();
        fs::write(b.join(AUTH), "second").unwrap();
        (t, a, b)
    }
    #[test]
    fn roundtrip() {
        let (_t, a, b) = dirs();
        fs::write(a.join("config.toml"), "untouched").unwrap();
        exchange(&a, &b).unwrap();
        assert_eq!(fs::read(a.join(AUTH)).unwrap(), b"second");
        exchange(&a, &b).unwrap();
        assert_eq!(fs::read(b.join(AUTH)).unwrap(), b"second");
        assert_eq!(fs::read(a.join("config.toml")).unwrap(), b"untouched");
    }
    #[test]
    fn switch_survives_a_short_file_lock() {
        use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};
        let (_t, a, b) = dirs();
        let held = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(b.join(AUTH))
            .unwrap();
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            drop(held);
        });
        let result = exchange(&a, &b);
        release.join().unwrap();
        result.unwrap();
        assert_eq!(fs::read(a.join(AUTH)).unwrap(), b"second");
        assert_eq!(fs::read(b.join(AUTH)).unwrap(), b"first");
        assert!(!b.join(PENDING).exists());
    }
    #[test]
    fn persistent_lock_rolls_back_without_overwriting() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_t, a, b) = dirs();
        let held = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(b.join(AUTH))
            .unwrap();
        let err = exchange(&a, &b).unwrap_err();
        drop(held);
        assert!(err.contains("переместить файл профиля"));
        assert_eq!(fs::read(a.join(AUTH)).unwrap(), b"first");
        assert_eq!(fs::read(b.join(AUTH)).unwrap(), b"second");
        assert!(!b.join(PENDING).exists());
    }
    #[test]
    fn interruptions() {
        let (_t, a, b) = dirs();
        move_new(&a.join(AUTH), &b.join(PENDING)).unwrap();
        recover(&a, &b).unwrap();
        assert_eq!(fs::read(a.join(AUTH)).unwrap(), b"first");
        move_new(&a.join(AUTH), &b.join(PENDING)).unwrap();
        move_new(&b.join(AUTH), &a.join(AUTH)).unwrap();
        recover(&a, &b).unwrap();
        assert_eq!(fs::read(b.join(AUTH)).unwrap(), b"first");
    }
    #[test]
    fn never_overwrites() {
        let (_t, a, b) = dirs();
        fs::write(b.join(PENDING), "third").unwrap();
        assert!(exchange(&a, &b).is_err());
        assert!(recover(&a, &b).is_err());
        assert!(move_new(&a.join(AUTH), &b.join(AUTH)).is_err());
        assert_eq!(fs::read(b.join(AUTH)).unwrap(), b"second");
        assert_eq!(fs::read(a.join(AUTH)).unwrap(), b"first");
    }
    #[test]
    fn invalid_paths_and_store() {
        let (_t, a, _b) = dirs();
        let p = Profiles::new(a.clone()).unwrap();
        for bad in ["..", r"C:\Windows", "p-12345", "p-123456789abcdef/"] {
            assert!(p.directory(bad).is_err())
        }
        assert!(Profiles::new(a.clone()).is_err());
        fs::write(
            a.join("config.toml"),
            "cli_auth_credentials_store='keyring'",
        )
        .unwrap();
        assert!(p.check_store().is_err());
    }
}
