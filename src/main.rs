#![windows_subsystem = "windows"]
mod alerts;
mod codex;
mod desktop;
mod diagnostics;
mod native;
mod platform;
mod profiles;
mod transfer;

use codex::Account;
use profiles::Profiles;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::windows::{
        EventLoopBuilderExtWindows, IconExtWindows, WindowBuilderExtWindows, WindowExtWindows,
    },
    window::{Icon, Theme, WindowBuilder},
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

type Result<T> = std::result::Result<T, String>;
const CANCEL: &str = "Операция отменена.";
fn stopped(flag: &AtomicBool) -> Result<()> {
    if flag.load(Ordering::Acquire) {
        Err(CANCEL.into())
    } else {
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Action {
    op: String,
    slot: String,
    key: String,
    label: String,
    interval: u32,
    privacy: bool,
    launch: bool,
    restore: bool,
    sound: bool,
    alerts: Option<alerts::Rules>,
}

enum Signal {
    Ui(String),
    Limits(alerts::Snapshot),
    Test(bool),
}

fn load_slot(cli: &platform::Cli, home: &Path, slot: &str, stop: &AtomicBool) -> Option<Account> {
    match codex::inspect(cli, home, slot, stop) {
        Ok(Some(a)) => Some(a),
        Ok(None) if slot == "main" => None,
        Ok(None) => Some(Account::unavailable(
            slot.to_owned(),
            "Требуется повторный вход.".into(),
        )),
        Err(e) => {
            diagnostics::event("profile.inspect.failed");
            Some(Account::unavailable(slot.to_owned(), e))
        }
    }
}

// Fill free worker slots immediately, even when one account is taking longer.
// Only the manager thread commits results and talks to the WebView.
fn refresh(
    cli: &platform::Cli,
    p: &Profiles,
    accounts: &mut Vec<Account>,
    stop: &AtomicBool,
    emit: &impl Fn(Value),
) -> Result<()> {
    let slots = p.slots()?;
    let homes = slots
        .iter()
        .map(|slot| p.directory(slot))
        .collect::<Result<Vec<_>>>()?;
    let next = std::sync::atomic::AtomicUsize::new(0);
    accounts.retain(|a| slots.contains(&a.slot));
    thread::scope(|scope| {
        let (send, recv) = mpsc::channel();
        for _ in 0..slots.len().min(4) {
            let tx = send.clone();
            let (slots, homes, next) = (&slots, &homes, &next);
            scope.spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(slot) = slots.get(i) else { break };
                    let result = load_slot(cli, &homes[i], slot, stop);
                    if tx.send((i, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        let mut main_pending = !accounts.iter().any(|a| a.slot == "main");
        for (index, (i, item)) in recv.into_iter().enumerate() {
            stopped(stop)?;
            if slots[i] == "main" {
                main_pending = false
            }
            accounts.retain(|row| row.slot != slots[i]);
            if let Some(row) = item {
                accounts.push(row)
            }
            accounts.sort_by(|a, b| a.slot.cmp(&b.slot));
            if index + 1 < slots.len() {
                emit(
                    json!({"event":"progress","count":index+1,"total":slots.len(),"rows":accounts,"mainPending":main_pending}),
                );
            }
        }
        stopped(stop)
    })
}

// Limits and timestamps belong to identities. A switch moves the confirmed
// identity into the main slot without pretending the snapshots were refreshed.
fn apply_switch(rows: &mut [Account], slot: &str, verified: codex::Identity) {
    for row in rows.iter_mut() {
        if row.slot == "main" {
            row.slot = slot.to_owned()
        } else if row.slot == slot {
            row.slot = "main".into();
            row.who = verified.clone()
        }
    }
    rows.sort_by(|a, b| a.slot.cmp(&b.slot));
}

struct Manager {
    p: Profiles,
    accounts: Vec<Account>,
    owner: isize,
    pending_import: Option<transfer::Archive>,
    loaded: bool,
}
impl Manager {
    fn run(&mut self, a: Action, stop: &AtomicBool, emit: &impl Fn(Value)) -> Result<String> {
        let mut prefs = self.p.prefs.clone();
        let mut note = String::new();
        if a.op != "confirmImport" {
            self.pending_import = None
        }
        match a.op.as_str() {
            "alerts" => {
                prefs.alerts = a.alerts.ok_or("Не указаны настройки уведомлений.")?;
                prefs.alerts.validate()?;
                self.p.save(prefs)?;
                return Ok("Настройки уведомлений сохранены".into());
            }
            "discardBroken" => {
                if !self.accounts.iter().any(|r| {
                    r.slot != "main" && r.slot == a.slot && r.who.key == a.key && r.error.is_some()
                }) {
                    return Err("Состояние профиля изменилось. Обновите список.".into());
                }
                self.p.discard_broken(&a.slot)?;
                self.accounts.retain(|r| r.slot != a.slot);
                if !a.key.is_empty()
                    && !self.accounts.iter().any(|r| r.who.key == a.key)
                    && prefs.alerts.deselect(&a.key)
                {
                    self.p.save(prefs)?;
                }
                return Ok("Профиль удалён из менеджера".into());
            }
            "forget" => {
                prefs.pending.retain(|entry| entry.key != a.key);
                prefs.alerts.deselect(&a.key);
                self.p.save(prefs)?;
                return Ok("Профиль убран из списка".into());
            }
            "export" => {
                if !self.loaded {
                    return Err("Обновите список перед экспортом.".into());
                }
                let archive = transfer::Archive::from_accounts(&self.accounts, &prefs)?;
                if let Some(path) = native::pick(self.owner, true)? {
                    archive.write(&path)?;
                    note = format!("Экспортировано аккаунтов: {}", archive.accounts.len());
                }
                return Ok(note);
            }
            "import" => {
                if let Some(path) = native::pick(self.owner, false)? {
                    let archive = transfer::Archive::read(&path)?;
                    let preview = archive.merge(&self.accounts, &prefs, false)?;
                    emit(
                        json!({"event":"importPreview","total":archive.accounts.len(),"added":preview.added,"skipped":preview.skipped,"named":preview.named,"enabled":archive.alerts.enabled}),
                    );
                    self.pending_import = Some(archive);
                }
                return Ok(note);
            }
            "confirmImport" => {
                let archive = self.pending_import.take().ok_or("Выберите файл ещё раз.")?;
                let merged = archive.merge(&self.accounts, &prefs, a.restore)?;
                self.p.save(merged.settings)?;
                return Ok(format!(
                    "Добавлено: {} · Уже в списке: {}{}",
                    merged.added,
                    merged.skipped,
                    if a.restore {
                        " · Уведомления перенесены"
                    } else {
                        ""
                    }
                ));
            }
            _ => (),
        }
        if a.op == "settings" {
            if !matches!(a.interval, 0 | 1 | 5 | 15 | 30) {
                return Err("Проверьте интервал.".into());
            }
            prefs.privacy = a.privacy;
            prefs.interval = Some(a.interval);
            self.p.save(prefs)?;
            return Ok(note);
        }
        let target = self
            .accounts
            .iter()
            .find(|x| x.slot == a.slot && x.who.key == a.key && !a.key.is_empty());
        if a.op == "rename" {
            target.ok_or("Аккаунт не найден.")?;
            let label = a.label.trim();
            if label.is_empty() {
                prefs.aliases.remove(&a.key);
            } else {
                if label.chars().count() > 36 || label.chars().any(char::is_control) {
                    return Err("Укажите имя до 36 символов.".into());
                }
                prefs.aliases.insert(a.key, label.to_owned());
            }
            self.p.save(prefs)?;
            return Ok("Имя сохранено".into());
        }
        // Store updates can leave an old executable visible but inaccessible.
        // Resolve once per action and share that selection across its workers.
        let cli = &platform::find_codex()?;
        match a.op.as_str() {
            "refresh" => {
                self.loaded = false;
                refresh(cli, &self.p, &mut self.accounts, stop, emit)?;
                self.loaded = true;
            }
            "open" => {
                platform::launch(cli)?;
                return Ok(note);
            }
            "add" => {
                let slot = self.p.add(cli, stop, |url, deadline| {
                    emit(json!({"event":"loginLink", "url":url, "deadline":deadline}));
                })?;
                emit(json!({"event":"updating"}));
                if let Some(row) = load_slot(cli, &self.p.directory(&slot)?, &slot, stop) {
                    self.accounts.push(row);
                }
                note = "Вход завершён".into();
            }
            "switch" | "remove" => {
                let row = target.ok_or("Обновите список перед переключением.")?;
                if row.slot == "main" {
                    return Err("Это текущий профиль.".into());
                }
                if a.op == "switch" {
                    let current = self
                        .accounts
                        .iter()
                        .find(|x| x.slot == "main")
                        .map(|x| x.who.key.as_str());
                    let verified =
                        self.p
                            .activate(cli, &a.slot, &a.key, current, stop, |phase| {
                                emit(json!({"event":phase}))
                            })?;
                    apply_switch(&mut self.accounts, &a.slot, verified);
                    note = "Аккаунт переключён".into();
                    if a.launch
                        && let Err(e) = platform::launch(cli)
                    {
                        note.push_str(". ");
                        note.push_str(&e)
                    }
                } else {
                    codex::logout(cli, &self.p.directory(&a.slot)?, &a.key, stop)?;
                    self.accounts.retain(|row| row.slot != a.slot);
                    if !self.accounts.iter().any(|r| r.who.key == a.key)
                        && prefs.alerts.deselect(&a.key)
                    {
                        self.p.save(prefs.clone())?;
                    }
                    note = "Выход выполнен".into()
                }
            }
            _ => return Err("Неизвестная команда.".into()),
        }
        if transfer::reconcile(&self.accounts, &mut prefs) {
            self.p.save(prefs)?
        }
        Ok(note)
    }
}

fn main() {
    if let Err(e) = start() {
        diagnostics::event("app.start.failed");
        if env::args_os().any(|a| a == "--smoke-test") {
            std::process::exit(1)
        }
        platform::error(&e)
    }
}
fn start() -> Result<()> {
    let smoke = env::args_os().any(|a| a == "--smoke-test");
    let demo = smoke || env::args_os().any(|a| a == "--demo");
    let profiles = if demo {
        None
    } else {
        diagnostics::init();
        diagnostics::event("profiles.open");
        Some(Profiles::new(profiles::home()?)?)
    };
    let mut scheduler = alerts::Scheduler::new(
        profiles
            .as_ref()
            .map(|p| p.main.join("switch-profiles").join("alerts-seen.json")),
    );
    let event_loop = EventLoopBuilder::<Signal>::with_user_event()
        .with_msg_hook(native::on_message)
        .build();
    let icon = Icon::from_resource(1, None).ok();
    let window = WindowBuilder::new()
        .with_visible(!smoke)
        .with_title(if demo {
            "Codex Switch  ·  Демо"
        } else {
            "Codex Switch"
        })
        .with_theme(Some(Theme::Dark))
        .with_window_icon(icon.clone())
        .with_taskbar_icon(icon)
        .with_inner_size(LogicalSize::new(1090., 768.))
        .with_min_inner_size(LogicalSize::new(740., 550.))
        .build(&event_loop)
        .inspect_err(|_| diagnostics::event("window.create.failed"))
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let owner = window.hwnd();
    let mut tray = native::Tray::new(owner);
    let mut tray_until = None;
    let (tx, rx) = mpsc::channel::<Action>();
    let stop = Arc::new(AtomicBool::new(false));
    let busy = Arc::new(AtomicBool::new(false));
    let abort = stop.clone();
    let locked = busy.clone();
    thread::spawn(move || {
        let Some(p) = profiles else { return };
        let mut manager = Manager {
            p,
            accounts: vec![],
            owner,
            pending_import: None,
            loaded: false,
        };
        let emit = |v: Value| {
            let _ = proxy.send_event(Signal::Ui(v.to_string()));
        };
        for a in rx {
            diagnostics::action(&a.op);
            if a.op == "refresh" {
                emit(json!({"event":"prefs","prefs":manager.p.prefs}))
            }
            let status = manager.run(a, &abort, &emit);
            diagnostics::event(match &status {
                Err(e) if e == CANCEL => "action.cancelled",
                Err(_) => "action.failed",
                Ok(_) if manager.accounts.iter().any(|a| a.error.is_some()) => {
                    "action.done_with_profile_errors"
                }
                Ok(_) => "action.done",
            });
            let (msg, error) = match status {
                Ok(s) => (s, false),
                Err(s) => (s, true),
            };
            locked.store(false, Ordering::Release);
            emit(
                json!({"event":"state","rows":manager.accounts,"prefs":manager.p.prefs,"note":msg,"error":error}),
            );
            if !error {
                let _ = proxy.send_event(Signal::Limits(alerts::Snapshot::new(
                    &manager.accounts,
                    &manager.p.prefs,
                )));
            }
        }
    });
    let mut data = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("Нет папки LocalAppData.")?)
        .join("CodexSwitch");
    data.push(if demo { "Preview" } else { "WebView" });
    fs::create_dir_all(&data)
        .inspect_err(|e| diagnostics::failure("webview.directory.failed", e))
        .map_err(|_| "Не удалось создать каталог WebView2.")?;
    let mut context = WebContext::new(Some(data));
    let mut html = include_str!("../ui/index.html")
        .replace("/*STYLE*/", include_str!("../ui/style.css"))
        .replace(
            "/*DEMO*/",
            if demo {
                include_str!("../ui/demo.js")
            } else {
                ""
            },
        )
        .replace("/*SCRIPT*/", include_str!("../ui/app.js"));
    // Run the packaged UI against synthetic profiles only. Neither this run
    // nor --demo opens a profile store or starts Codex.
    let check = event_loop.create_proxy();
    if smoke {
        html = html.replace(
            "</body>",
            concat!(
                "<script>",
                include_str!("../tests/smoke.js"),
                "</script></body>"
            ),
        );
        let timeout = check.clone();
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_secs(20));
            let _ = timeout.send_event(Signal::Ui("failed".into()));
        });
    }
    let quit = stop.clone();
    let work = busy.clone();
    let web = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color((13, 16, 20, 255))
        .with_default_context_menus(false)
        .with_browser_accelerator_keys(false)
        .with_general_autofill_enabled(false)
        .with_devtools(false)
        .with_hotkeys_zoom(false)
        .with_navigation_handler(|s| s == "about:blank" || s.starts_with("data:text/html"))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |req| {
            if smoke {
                let _ = check.send_event(Signal::Ui(req.into_body()));
                return;
            }
            if demo || req.body().len() > 65536 {
                return;
            }
            if let Ok(a) = serde_json::from_str::<Action>(req.body()) {
                if a.op == "openLog" {
                    if let Err(e) = diagnostics::open() {
                        platform::error(&e);
                    }
                } else if a.op == "testNotice" {
                    let _ = check.send_event(Signal::Test(a.sound));
                } else if a.op == "cancel" {
                    stop.store(true, Ordering::Release)
                } else if !busy.swap(true, Ordering::AcqRel) {
                    stop.store(false, Ordering::Release);
                    let _ = tx.send(a);
                }
            }
        })
        .with_html(html)
        .build(&window)
        .inspect_err(|e| match e {
            wry::Error::Io(err) => diagnostics::failure("webview.create.failed", err),
            _ => diagnostics::event("webview.create.failed"),
        })
        .map_err(|e| format!("Ошибка WebView2. {e}"))?;
    diagnostics::event("app.ready");
    let mut closing = false;
    event_loop.run(move |mut event, _, flow| {
        let t = Instant::now();
        if tray_until.is_some_and(|until| t >= until) {
            tray.close();
            tray_until = None;
        }
        let notice = match event {
            Event::UserEvent(Signal::Limits(ref mut snapshot)) => {
                Some(scheduler.update(Some(std::mem::take(snapshot))))
            }
            Event::UserEvent(Signal::Test(sound)) => Some(alerts::Notice {
                lines: vec!["Проверка уведомлений · 5 часов — наступило время сброса".into()],
                sound,
                refresh: false,
            }),
            _ if scheduler.active() && t >= scheduler.next => Some(scheduler.update(None)),
            _ => None,
        };
        if let Some(notice) = notice
            && !closing
        {
            let message = notice.message();
            if let Some(text) = &message
                && tray.show(text, notice.sound)
            {
                tray_until = Some(t + Duration::from_secs(60));
            }
            if notice.refresh || message.is_some() {
                let payload = json!({"event":"notice","message":message,"refresh":notice.refresh});
                let _ = web.evaluate_script(&format!("window.deliver({payload})"));
            }
        }
        let next = scheduler
            .active()
            .then_some(scheduler.next)
            .into_iter()
            .chain(tray_until)
            .min();
        *flow = next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil);
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if work.load(Ordering::Acquire) {
                    closing = true;
                    quit.store(true, Ordering::Release);
                    window.set_visible(false);
                } else {
                    *flow = ControlFlow::Exit
                }
            }
            Event::UserEvent(Signal::Ui(data)) => {
                if smoke {
                    *flow = ControlFlow::ExitWithCode(if data == "passed" { 0 } else { 1 });
                    return;
                }
                if closing && !work.load(Ordering::Acquire) {
                    *flow = ControlFlow::Exit
                } else {
                    let _ = web.evaluate_script(&format!("window.deliver({data})"));
                }
            }
            Event::LoopDestroyed => tray.close(),
            _ => (),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn account(slot: &str, key: &str, time: u64) -> Account {
        let mut a = Account::unavailable(slot.into(), String::new());
        a.who.key = key.to_owned();
        a.updated = time;
        a
    }

    #[test]
    fn legacy_settings_and_confirmed_import_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("switch-profiles");
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("settings.json"),
            br#"{"interval":15,"privacy":true,"aliases":{"aaaa1111aaaa1111":"Work"}}"#,
        )
        .unwrap();
        let p = Profiles::new(dir.path().into()).unwrap();
        assert!(p.prefs.pending.is_empty() && !p.prefs.alerts.enabled);
        let key = "bbbb2222bbbb2222";
        let mut add = account("main", key, 100);
        add.who.email = "test@example.org".into();
        let mut incoming = profiles::Settings::default();
        incoming.alerts.enabled = true;
        incoming.alerts.scope = alerts::Scope::Selected;
        incoming.alerts.selected.insert(key.into());
        let archive = transfer::Archive::from_accounts(&[add], &incoming).unwrap();
        let mut manager = Manager {
            p,
            accounts: vec![],
            owner: 0,
            pending_import: Some(archive),
            loaded: false,
        };
        let confirm =
            || serde_json::from_str::<Action>(r#"{"op":"confirmImport","restore":true}"#).unwrap();
        let stop = AtomicBool::new(false);
        manager.run(confirm(), &stop, &|_| {}).unwrap();
        assert!(manager.run(confirm(), &stop, &|_| {}).is_err());
        drop(manager);
        let p = Profiles::new(dir.path().into()).unwrap();
        assert!(p.prefs.privacy && p.prefs.alerts.enabled && p.prefs.alerts.selected.contains(key));
        assert_eq!(p.prefs.interval, Some(15));
        assert_eq!(p.prefs.aliases["aaaa1111aaaa1111"], "Work");
        assert_eq!(p.prefs.pending[0].key, key);
        assert_eq!(p.slots().unwrap(), ["main"]);
        assert!(!dir.path().join("auth.json").exists());
    }
    #[test]
    fn switch_keeps_limit_timestamps_and_other_accounts() {
        let mut rows = vec![
            account("main", "first", 1),
            account("p-1", "second", 2),
            account("p-2", "third", 3),
        ];
        let mut verified = rows[1].who.clone();
        verified.plan = "pro".into();
        apply_switch(&mut rows, "p-1", verified);
        assert_eq!(rows[0].who.plan, "pro");
        let pairings = rows
            .iter()
            .map(|r| (r.slot.as_str(), r.who.key.as_str(), r.updated))
            .collect::<Vec<_>>();
        assert_eq!(
            pairings,
            [
                ("main", "second", 2),
                ("p-1", "first", 1),
                ("p-2", "third", 3)
            ]
        );
    }
    #[test]
    fn first_activation_leaves_no_spurious_account() {
        let mut rows = vec![account("p-1", "first", 42)];
        let who = rows[0].who.clone();
        apply_switch(&mut rows, "p-1", who);
        assert_eq!(rows[0].slot, "main");
        assert_eq!(rows[0].updated, 42);
    }
}
