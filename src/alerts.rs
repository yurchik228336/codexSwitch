use crate::{
    Result,
    codex::{self, Account},
    profiles::Settings,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

#[derive(Default, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    #[default]
    All,
    Active,
    Selected,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Rules {
    pub enabled: bool,
    pub scope: Scope,
    pub selected: BTreeSet<String>,
    pub short: bool,
    pub weekly: bool,
    pub other: bool,
    pub at_reset: bool,
    pub lead: u16,
    pub increase: bool,
    pub low: Option<u8>,
    pub sound: bool,
    pub quiet: Option<[u16; 2]>,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            enabled: false,
            scope: Scope::All,
            selected: BTreeSet::new(),
            short: true,
            weekly: true,
            other: false,
            at_reset: true,
            lead: 0,
            increase: false,
            low: None,
            sound: false,
            quiet: None,
        }
    }
}
impl Rules {
    pub fn deselect(&mut self, key: &str) -> bool {
        if !self.selected.remove(key) {
            return false;
        }
        if self.selected.is_empty() && self.scope == Scope::Selected {
            self.enabled = false
        }
        true
    }
    pub fn validate(&self) -> Result<()> {
        if self.lead > 1440
            || self.low.is_some_and(|x| x > 99)
            || self
                .quiet
                .is_some_and(|[a, b]| a >= 1440 || b >= 1440 || a == b)
            || self.selected.len() > 2000
            || self
                .selected
                .iter()
                .any(|id| !crate::transfer::valid_key(id))
        {
            return Err("Проверьте время, порог остатка и выбранные аккаунты.".into());
        }
        if self.enabled
            && ((!self.short && !self.weekly && !self.other)
                || (!self.at_reset && self.lead == 0 && !self.increase && self.low.is_none())
                || (self.scope == Scope::Selected && self.selected.is_empty()))
        {
            return Err("Выберите аккаунт, тип лимита и хотя бы одно событие.".into());
        }
        Ok(())
    }
    fn quiet_now(&self, local: u16) -> bool {
        self.quiet.is_some_and(|[start, end]| {
            if start < end {
                (start..end).contains(&local)
            } else {
                local >= start || local < end
            }
        })
    }
    fn matches(&self, id: &str, active: bool, mins: Option<i64>) -> bool {
        let scope = match self.scope {
            Scope::All => true,
            Scope::Active => active,
            Scope::Selected => self.selected.contains(id),
        };
        scope
            && match mins {
                Some(300) => self.short,
                Some(10080) => self.weekly,
                _ => self.other,
            }
    }
}

// Only counters, display names and deadlines are held here. No sign-in data.
#[derive(Clone)]
struct Meter {
    id: String,
    active: bool,
    label: String,
    limit: String,
    group: String,
    mins: Option<i64>,
    remaining: f64,
    reset: Option<u64>,
    updated: u64,
}

#[derive(Default)]
pub struct Snapshot {
    rules: Rules,
    meters: BTreeMap<u64, Meter>,
}
impl Snapshot {
    pub fn new(rows: &[Account], prefs: &Settings) -> Self {
        let mut meters = BTreeMap::new();
        if prefs.alerts.enabled {
            for (index, row) in rows.iter().enumerate() {
                if row.who.key.is_empty() || row.updated == 0 {
                    continue;
                }
                let name = if prefs.privacy {
                    format!("Аккаунт {}", index + 1)
                } else {
                    prefs
                        .aliases
                        .get(&row.who.key)
                        .cloned()
                        .unwrap_or_else(|| row.who.email.clone())
                };
                for (gi, g) in row.groups.iter().enumerate() {
                    for (wi, w) in g.windows.iter().enumerate() {
                        let mins = w.window_duration_mins;
                        let mut hash = DefaultHasher::new();
                        (&row.who.key, &g.name, wi, mins).hash(&mut hash);
                        let limit = match mins {
                            Some(300) => "5 часов".into(),
                            Some(10080) => "Неделя".into(),
                            Some(n) if n % 60 == 0 => format!("{} ч", n / 60),
                            Some(n) => format!("{n} мин"),
                            None => "Лимит".into(),
                        };
                        meters.entry(hash.finish()).or_insert_with(|| Meter {
                            id: row.who.key.clone(),
                            active: row.slot == "main",
                            label: name.clone(),
                            limit,
                            group: if gi == 0 {
                                String::new()
                            } else {
                                format!("{} · ", g.name)
                            },
                            mins,
                            remaining: 100. - w.used_percent,
                            reset: w.resets_at.map(|t| t as u64),
                            updated: row.updated,
                        });
                    }
                }
            }
        }
        Self {
            rules: prefs.alerts.clone(),
            meters,
        }
    }
}

#[derive(Default)]
pub struct Notice {
    pub lines: Vec<String>,
    pub sound: bool,
    pub refresh: bool,
}
impl Notice {
    pub fn message(&self) -> Option<String> {
        let first = self.lines.first()?;
        if self.lines.len() == 1 {
            return Some(first.clone());
        }
        let mut body = self
            .lines
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        if self.lines.len() > 2 {
            body.push_str(&format!("\nЕщё событий: {}", self.lines.len() - 2))
        }
        Some(body)
    }
}

pub struct Scheduler {
    pub next: Instant,
    snapshot: Snapshot,
    seen: BTreeMap<String, u64>,
    path: Option<PathBuf>,
    last: u64,
}
impl Scheduler {
    pub fn active(&self) -> bool {
        self.snapshot.rules.enabled && !self.snapshot.meters.is_empty()
    }
    pub fn new(path: Option<PathBuf>) -> Self {
        let seen = path
            .as_ref()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            next: Instant::now(),
            snapshot: Snapshot {
                rules: Rules::default(),
                meters: BTreeMap::new(),
            },
            seen,
            path,
            last: codex::now(),
        }
    }
    pub fn update(&mut self, snapshot: Option<Snapshot>) -> Notice {
        self.next = Instant::now() + Duration::from_secs(5);
        let mut local = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut local) };
        self.evaluate(snapshot, codex::now(), local.wHour * 60 + local.wMinute)
    }
    fn evaluate(&mut self, incoming: Option<Snapshot>, now: u64, local: u16) -> Notice {
        let rules = &incoming.as_ref().unwrap_or(&self.snapshot).rules;
        let mut out = Notice {
            sound: rules.sound,
            ..Default::default()
        };
        let last = std::mem::replace(&mut self.last, now);
        let mut dirty = false;
        self.seen.retain(|_, expiry| *expiry >= now);
        if rules.enabled {
            let mute = rules.quiet_now(local);
            let mut record = |key: String, expiry: u64, m: &Meter, body: String| {
                if self.seen.contains_key(&key) {
                    return;
                }
                self.seen.insert(key, expiry);
                dirty = true;
                if !mute {
                    out.lines
                        .push(format!("{} · {}{} — {body}", m.label, m.group, m.limit))
                }
            };
            let current = incoming.as_ref().unwrap_or(&self.snapshot);
            for (key, m) in &current.meters {
                if !rules.matches(&m.id, m.active, m.mins) {
                    continue;
                }
                let prev = self.snapshot.meters.get(key);
                let before = prev.and_then(|m| m.reset);
                let increased = rules.increase
                    && prev
                        .is_some_and(|old| m.updated > old.updated && m.remaining > old.remaining);
                let next = m.reset.unwrap_or(0);
                if let Some(t) = before
                    && t > last
                    && t <= now
                    && now - t < 3600
                {
                    out.refresh |= next == t;
                    if rules.at_reset && !increased {
                        record(
                            format!("time-{key}-{t}"),
                            t + 86400,
                            m,
                            "наступило время сброса".into(),
                        );
                    }
                }
                if next > now && rules.lead > 0 && next - now <= u64::from(rules.lead) * 60 {
                    record(
                        format!("lead-{key}-{next}"),
                        next + 3600,
                        m,
                        format!("до сброса {} мин", (next - now).div_ceil(60)),
                    );
                }
                if increased {
                    record(
                        format!("up-{key}-{}", m.updated),
                        now + 86400,
                        m,
                        format!("остаток вырос до {:.1}%", m.remaining),
                    );
                }
                if let Some(threshold) = rules.low
                    && m.remaining <= f64::from(threshold)
                    && (next == 0 || next > now)
                {
                    let until = if next == 0 { now + 86400 } else { next + 3600 };
                    record(
                        format!("low-{key}-{next}-{threshold}"),
                        until,
                        m,
                        format!("осталось {:.1}%", m.remaining),
                    );
                }
            }
        }
        if let Some(snapshot) = incoming {
            self.snapshot = snapshot;
        }
        if dirty
            && let Some(p) = &self.path
            && let Ok(raw) = serde_json::to_vec(&self.seen)
        {
            let tmp = p.with_extension("tmp");
            if fs::write(&tmp, raw).is_ok() {
                let _ = fs::rename(tmp, p);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(rules: Rules, remaining: f64, reset: u64, updated: u64) -> Snapshot {
        let meter = Meter {
            id: "1234567890abcdef".into(),
            active: false,
            label: "Demo".into(),
            group: String::new(),
            mins: Some(300),
            limit: "5 часов".into(),
            remaining,
            reset: Some(reset),
            updated,
        };
        Snapshot {
            rules,
            meters: BTreeMap::from([(1, meter)]),
        }
    }
    #[test]
    fn restart_does_not_repeat_low_or_lead() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.json");
        let rules = Rules {
            enabled: true,
            lead: 5,
            low: Some(10),
            ..Default::default()
        };
        let mut first = Scheduler::new(Some(path.clone()));
        assert_eq!(
            first
                .evaluate(Some(sample(rules.clone(), 8., 1000, 800)), 800, 0)
                .lines
                .len(),
            2
        );
        let stored = std::fs::read_to_string(&path).unwrap();
        assert!(!stored.contains("Demo") && !stored.contains("1234567890abcdef"));
        let mut second = Scheduler::new(Some(path));
        assert!(
            second
                .evaluate(Some(sample(rules, 7., 1000, 850)), 850, 0)
                .lines
                .is_empty()
        );
    }
    #[test]
    fn privacy_applies_to_notices_and_slots_follow_accounts() {
        let mut row = Account::unavailable("main".into(), String::new());
        row.who.key = "1234567890abcdef".into();
        row.who.email = "sample@example.org".into();
        row.updated = 500;
        row.groups.push(codex::Bucket {
            name: "codex".into(),
            windows: vec![codex::Window {
                window_duration_mins: Some(300),
                used_percent: 99.,
                resets_at: Some(555),
            }],
        });
        let prefs = Settings {
            privacy: true,
            alerts: Rules {
                enabled: true,
                scope: Scope::Active,
                low: Some(2),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut s = Scheduler::new(None);
        let n = s
            .evaluate(
                Some(Snapshot::new(std::slice::from_ref(&row), &prefs)),
                500,
                0,
            )
            .message()
            .unwrap();
        assert!(n.contains("Аккаунт 1") && !n.contains("sample@example.org"));
        row.slot = "p-test".into();
        s.evaluate(Some(Snapshot::new(&[row], &prefs)), 520, 0);
        assert!(s.evaluate(None, 555, 0).lines.is_empty());
    }
    #[test]
    fn no_repeat_and_deadline() {
        let mut s = Scheduler::new(None);
        let rules = Rules {
            enabled: true,
            lead: 2,
            ..Default::default()
        };
        assert!(
            s.evaluate(Some(sample(rules.clone(), 90., 1000, 700)), 700, 0)
                .message()
                .is_none()
        );
        assert!(
            s.evaluate(None, 885, 0)
                .message()
                .unwrap()
                .contains("2 мин")
        );
        assert!(
            s.evaluate(Some(sample(rules, 88., 1000, 895)), 895, 0)
                .message()
                .is_none()
        );
        let n = s.evaluate(None, 1001, 0);
        assert!(n.refresh && n.message().unwrap().contains("сброса"));
        assert!(!s.evaluate(None, 1010, 0).refresh);
    }
    #[test]
    fn quiet_hours_and_scope() {
        let mut r = Rules {
            enabled: true,
            scope: Scope::Active,
            quiet: Some([1320, 480]),
            ..Default::default()
        };
        assert!(!r.matches("abc", false, Some(300)));
        assert!(r.matches("abc", true, Some(300)));
        assert!(r.quiet_now(1320) && r.quiet_now(0) && !r.quiet_now(480));
        r.scope = Scope::Selected;
        assert!(r.validate().is_err());
        r.selected.insert("1234567890abcdef".into());
        assert!(r.validate().is_ok());
        assert!(r.matches("1234567890abcdef", false, Some(10080)));
        assert!(!r.matches("1234567890abcdef", true, Some(60)));
        let mut s = Scheduler::new(None);
        s.evaluate(Some(sample(r, 30., 550, 500)), 500, 0);
        assert!(s.evaluate(None, 550, 240).lines.is_empty());
        assert!(s.evaluate(None, 551, 490).lines.is_empty());
    }
    #[test]
    fn threshold_and_confirmed_increase() {
        let r = Rules {
            enabled: true,
            increase: true,
            low: Some(10),
            ..Default::default()
        };
        let mut s = Scheduler::new(None);
        assert!(
            s.evaluate(Some(sample(r.clone(), 9., 900, 400)), 400, 0)
                .message()
                .is_some()
        );
        assert!(
            s.evaluate(Some(sample(r.clone(), 8., 900, 500)), 500, 0)
                .message()
                .is_none()
        );
        let n = s.evaluate(Some(sample(r, 99., 2000, 905)), 905, 0);
        assert_eq!(n.lines.len(), 1);
        assert!(n.lines[0].contains("вырос"));
    }
}
