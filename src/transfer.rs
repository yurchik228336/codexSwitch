use crate::{
    Result,
    alerts::{Rules, Scope},
    codex::{self, Account},
    profiles::Settings,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::Path,
};

const FORMAT: &str = "codex-switch.profiles";
const MAX: u64 = 4 * 1024 * 1024;
const COUNT: usize = 2000;
const INVALID: &str =
    "Файл повреждён или имеет неподдерживаемый формат. Выберите экспорт Codex Switch.";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub key: String,
    pub email: String,
    pub workspace: String,
    pub alias: String,
}

pub fn valid_key(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn valid_text(value: &str, limit: usize) -> bool {
    value.chars().count() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn check_entries(entries: &[Entry]) -> Result<()> {
    if entries.is_empty() || entries.len() > COUNT {
        return Err(INVALID.into());
    }
    for x in entries {
        if !valid_key(&x.key)
            || !valid_text(&x.email, 320)
            || !valid_text(&x.workspace, 256)
            || !valid_text(&x.alias, 36)
            || !x.email.is_empty()
                && (!x.email.contains('@') || x.email.contains(char::is_whitespace))
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

// The file format deliberately accepts only display metadata and alert rules.
// No sign-in material, file paths or URLs are imported into the manager.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Archive {
    format: String,
    version: u8,
    created_at: u64,
    pub accounts: Vec<Entry>,
    pub alerts: Rules,
}

pub struct Merge {
    pub settings: Settings,
    pub added: usize,
    pub skipped: usize,
    pub named: usize,
}
impl Archive {
    pub fn from_accounts(rows: &[Account], prefs: &Settings) -> Result<Self> {
        if rows.iter().any(|r| r.who.key.is_empty()) {
            return Err("Не все профили распознаны. Обновите список перед экспортом.".into());
        }
        let mut keys = BTreeSet::new();
        let accounts: Vec<_> = rows
            .iter()
            .map(|r| Entry {
                key: r.who.key.clone(),
                email: r.who.email.clone(),
                workspace: r.who.workspace.clone(),
                alias: prefs.aliases.get(&r.who.key).cloned().unwrap_or_default(),
            })
            .chain(prefs.pending.iter().cloned())
            .filter(|x| keys.insert(x.key.clone()))
            .collect();
        if accounts.is_empty() {
            return Err("Нет аккаунтов для экспорта.".into());
        }
        check_entries(&accounts)?;
        let mut alerts = prefs.alerts.clone();
        alerts.selected.retain(|key| keys.contains(key));
        if alerts.scope == Scope::Selected && alerts.selected.is_empty() {
            alerts.enabled = false
        }
        alerts.validate()?;
        Ok(Self {
            format: FORMAT.into(),
            version: 1,
            created_at: codex::now(),
            accounts,
            alerts,
        })
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        check_path(path)?;
        let raw = serde_json::to_vec_pretty(self).map_err(|_| INVALID)?;
        if raw.len() as u64 > MAX {
            return Err("Размер файла превышает 4 МБ.".into());
        }
        let tmp = path.with_file_name(format!(
            ".codex-switch-{}-{}.tmp",
            std::process::id(),
            codex::now()
        ));
        let mut out = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|_| "Не удалось сохранить файл. Выберите доступную папку.")?;
        let saved = out.write_all(&raw).and_then(|_| out.sync_all());
        drop(out);
        if saved.and_then(|_| fs::rename(&tmp, path)).is_err() {
            let _ = fs::remove_file(tmp);
            return Err("Не удалось сохранить экспорт. Проверьте права и свободное место.".into());
        }
        Ok(())
    }

    pub fn read(path: &Path) -> Result<Self> {
        check_path(path)?;
        let file = fs::File::open(path).map_err(|_| "Не удалось открыть выбранный файл.")?;
        let mut raw = Vec::new();
        file.take(MAX + 1)
            .read_to_end(&mut raw)
            .map_err(|_| INVALID)?;
        if raw.len() as u64 > MAX {
            return Err("Размер файла превышает 4 МБ.".into());
        }
        let data: Self = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        if data.version != 1 || data.format != FORMAT {
            return Err(INVALID.into());
        }
        check_entries(&data.accounts)?;
        data.alerts.validate()?;
        if data
            .alerts
            .selected
            .iter()
            .any(|k| !data.accounts.iter().any(|x| x.key == *k))
        {
            return Err(INVALID.into());
        }
        Ok(data)
    }

    pub fn merge(&self, rows: &[Account], prefs: &Settings, include_rules: bool) -> Result<Merge> {
        let mut settings = prefs.clone();
        let mut keys: BTreeSet<_> = rows
            .iter()
            .map(|a| a.who.key.clone())
            .chain(settings.pending.iter().map(|a| a.key.clone()))
            .collect();
        let (mut added, mut named) = (0, 0);
        for x in &self.accounts {
            if keys.insert(x.key.clone()) {
                settings.pending.push(x.clone());
                added += 1;
            } else if !x.alias.is_empty()
                && !settings.aliases.contains_key(&x.key)
                && rows.iter().any(|a| a.who.key == x.key)
            {
                settings.aliases.insert(x.key.clone(), x.alias.clone());
                named += 1
            }
        }
        if keys.len() > COUNT {
            return Err("Слишком много профилей для импорта.".into());
        }
        if include_rules {
            settings.alerts = self.alerts.clone()
        }
        Ok(Merge {
            settings,
            added,
            named,
            skipped: self.accounts.len() - added,
        })
    }
}
fn check_path(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("codexswitch"))
        || path
            .file_name()
            .is_none_or(|s| s.to_string_lossy().contains(':'))
    {
        return Err("Выберите файл с расширением .codexswitch.".into());
    }
    Ok(())
}

pub fn reconcile(rows: &[Account], prefs: &mut Settings) -> bool {
    let count = prefs.pending.len();
    prefs.pending.retain(|x| {
        if !rows.iter().any(|r| r.who.key == x.key) {
            return true;
        }
        if !x.alias.is_empty() {
            prefs
                .aliases
                .entry(x.key.clone())
                .or_insert_with(|| x.alias.clone());
        }
        false
    });
    count != prefs.pending.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(key: &str, email: &str) -> Account {
        let mut r = Account::unavailable("main".into(), "hidden".into());
        r.who.email = email.into();
        r.who.key = key.into();
        r
    }
    #[test]
    fn roundtrip_merge_and_link() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("проба.codexswitch");
        let a = row("aaaaaaaaaaaaaaaa", "a@example.org");
        let b = row("bbbbbbbbbbbbbbbb", "b@example.org");
        let mut p = Settings::default();
        p.aliases.insert(b.who.key.clone(), "Личный".into());
        p.alerts.enabled = true;
        let archive = Archive::from_accounts(&[a.clone(), b.clone(), a.clone()], &p).unwrap();
        assert_eq!(archive.accounts.len(), 2);
        archive.write(&path).unwrap();
        let s = fs::read_to_string(&path).unwrap();
        assert!(!s.contains("hidden") && !s.contains("slot") && !s.contains("token"));
        let restored = Archive::read(&path).unwrap();
        let m = restored
            .merge(std::slice::from_ref(&a), &Settings::default(), false)
            .unwrap();
        assert_eq!((m.added, m.skipped), (1, 1));
        assert!(!m.settings.alerts.enabled);
        let mut again = restored.merge(&[a], &m.settings, true).unwrap();
        assert_eq!(again.added, 0);
        assert!(again.settings.alerts.enabled);
        assert_eq!(again.settings.pending.len(), 1);
        assert!(reconcile(std::slice::from_ref(&b), &mut again.settings));
        assert!(again.settings.pending.is_empty());
        assert_eq!(again.settings.aliases[&b.who.key], "Личный");
    }
    #[test]
    fn reject_bad_files_and_keep_alias() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("bad.codexswitch");
        let a = row("1111111111111111", "a@example.org");
        let mut p = Settings::default();
        p.aliases.insert(a.who.key.clone(), "First".into());
        let archive = Archive::from_accounts(std::slice::from_ref(&a), &p).unwrap();
        assert!(archive.write(&t.path().join("other.json")).is_err());
        p.aliases.insert(a.who.key.clone(), "Keep".into());
        assert_eq!(
            archive
                .merge(&[a], &p, false)
                .unwrap()
                .settings
                .aliases
                .values()
                .next()
                .unwrap(),
            "Keep"
        );
        let mut obj = serde_json::to_value(archive).unwrap();
        for change in ["../bad", "", "aaaaaaaaaaaaaaaa\n"] {
            obj["accounts"][0]["key"] = change.into();
            fs::write(&path, obj.to_string()).unwrap();
            assert!(Archive::read(&path).is_err());
        }
        obj["accounts"][0]["key"] = "1111111111111111".into();
        obj["accounts"][0]["extra"] = true.into();
        fs::write(&path, obj.to_string()).unwrap();
        assert!(Archive::read(&path).is_err());
        fs::write(&path, vec![0; MAX as usize + 1]).unwrap();
        assert!(Archive::read(&path).is_err());
    }
}
