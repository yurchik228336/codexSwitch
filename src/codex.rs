use crate::{Result, diagnostics, platform, stopped};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, Write},
    os::windows::io::AsRawHandle,
    path::Path,
    process::{Child, Stdio},
    sync::{
        atomic::AtomicBool,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct Server<'a> {
    child: Child,
    receiver: Receiver<Value>,
    cancel: &'a AtomicBool,
    next: u32,
}

impl Drop for Server<'_> {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        // Wake as soon as the process exits instead of rounding every RPC
        // helper shutdown to another polling interval.
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
        };
        if unsafe { WaitForSingleObject(self.child.as_raw_handle(), 800) } == WAIT_OBJECT_0 {
            return;
        }
        // Only our own short-lived stdio helper, never the user's Desktop or CLI.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl<'a> Server<'a> {
    fn start(
        cli: &platform::Cli,
        home: &Path,
        isolated: bool,
        cancel: &'a AtomicBool,
    ) -> Result<Self> {
        stopped(cancel)?;
        diagnostics::event(if isolated {
            "server.start.secondary"
        } else {
            "server.start.main"
        });
        let mut child = cli.start(|path| {
            let mut cmd = platform::hidden(path);
            cmd.env("CODEX_HOME", home).current_dir(home).args([
                "app-server",
                "--stdio",
                "-c",
                "features.plugins=false",
                "-c",
                "features.apps=false",
                "-c",
                "features.remote_plugin=false",
                "-c",
                "features.shell_snapshot=false",
            ]);
            if isolated {
                cmd.args(["-c", r#"cli_auth_credentials_store="file""#]);
            }
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        })?;
        let (tx, receiver) = mpsc::channel();
        let out = child.stdout.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(|x| x.ok()) {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && (v.get("id").is_some() || v["method"] == "account/login/completed")
                    && tx.send(v).is_err()
                {
                    break;
                }
            }
        });
        let mut rpc = Self {
            child,
            receiver,
            cancel,
            next: 0,
        };
        rpc.call("initialize",json!({
            "clientInfo":{"name":"codex_switch","title":"Codex Switch","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":false}
        }))?;
        rpc.send(json!({"method":"initialized"}))?;
        Ok(rpc)
    }
    fn send(&mut self, msg: Value) -> Result<()> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}")
            .inspect_err(|e| diagnostics::failure("server.stdin.failed", e))
            .map_err(|_| "Соединение с Codex прервано.".into())
    }
    fn read(&self, until: Instant) -> Result<Value> {
        loop {
            stopped(self.cancel)?;
            if Instant::now() >= until {
                diagnostics::event("server.timeout");
                return Err("Codex не ответил вовремя. Повторите попытку.".into());
            }
            match self.receiver.recv_timeout(Duration::from_millis(150)) {
                Ok(v) => return Ok(v),
                Err(RecvTimeoutError::Disconnected) => {
                    diagnostics::event("server.disconnected");
                    return Err(
                        "Codex App Server завершился. Проверьте версию и настройки Codex.".into(),
                    );
                }
                Err(RecvTimeoutError::Timeout) => (),
            }
        }
    }
    fn call(&mut self, method: &'static str, params: Value) -> Result<Value> {
        diagnostics::event(method);
        self.next += 1;
        self.send(json!({"method":method,"params":params,"id":self.next}))?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let reply = self.read(deadline)?;
            if reply["id"] != self.next || reply.get("method").is_some() {
                continue;
            }
            if let Some(err) = reply.get("error") {
                diagnostics::event("rpc.rejected");
                // Never pass through untrusted server messages or login URLs.
                let why = err["message"].as_str().unwrap_or("").to_ascii_lowercase();
                let message = if [
                    "401",
                    "expired",
                    "sign in",
                    "unauthorized",
                    "invalid_grant",
                    "logged out",
                ]
                .iter()
                .any(|s| why.contains(s))
                {
                    "Войдите в аккаунт заново."
                } else if why.contains("429") {
                    "Слишком много запросов. Повторите позже."
                } else if method == "account/rateLimits/read" {
                    "Лимиты недоступны. Проверьте сеть и обновите данные."
                } else if method == "account/login/start" {
                    "Не удалось начать вход. Закройте другие окна входа и повторите попытку."
                } else {
                    "Codex отклонил запрос. Проверьте вход и версию приложения."
                };
                return Err(message.into());
            }
            return reply
                .get("result")
                .cloned()
                .ok_or("Неожиданный ответ Codex.".into());
        }
    }
    fn identity(&mut self) -> Result<Option<Identity>> {
        let r = self.call("account/read", json!({"refreshToken":false}))?;
        let a = &r["account"];
        if a.is_null() {
            return Ok(None);
        }
        if a["type"] != "chatgpt" {
            return Err("Нужен вход в Codex через ChatGPT. Лимиты по API-ключу недоступны.".into());
        }
        let email = a["email"].as_str().unwrap_or_default().to_owned();
        let user = r["userId"].as_str().unwrap_or(&email);
        let workspace = a["workspaceName"].as_str().unwrap_or_default().to_owned();
        let workspace_id = r["workspaceRouting"]["chatgptAccountId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if user.is_empty() {
            return Err("Codex не вернул данные профиля. Войдите заново.".into());
        }
        let mut h = DefaultHasher::new();
        (
            user,
            if workspace_id.is_empty() {
                &workspace
            } else {
                &workspace_id
            },
        )
            .hash(&mut h);
        Ok(Some(Identity {
            key: format!("{:016x}", h.finish()),
            email,
            workspace,
            workspace_id,
            plan: a["planType"].as_str().unwrap_or_default().into(),
        }))
    }
    fn login(&mut self, show_link: impl FnOnce(&str, u64)) -> Result<()> {
        let start = self.call("account/login/start", json!({"type":"chatgpt"}))?;
        let id = start["loginId"]
            .as_str()
            .ok_or("Codex не смог начать вход.")?;
        let wait = || -> Result<()> {
            let url = start["authUrl"]
                .as_str()
                .filter(|url| platform::login_url(url))
                .ok_or("Неожиданный адрес входа. Проверьте версию Codex.")?;
            stopped(self.cancel)?;
            const WAIT_SECONDS: u64 = 300;
            let deadline = Instant::now() + Duration::from_secs(WAIT_SECONDS);
            show_link(url, now() + WAIT_SECONDS);
            loop {
                let msg = self.read(deadline).map_err(|err| {
                    if Instant::now() >= deadline {
                        "Время ожидания истекло. Запросите новую ссылку для входа.".to_owned()
                    } else {
                        err
                    }
                })?;
                if let Some(result) = login_outcome(&msg, id) {
                    return result;
                }
            }
        };
        let result = wait();
        if result.is_err() {
            let _ = self
                .send(json!({"id":100,"method":"account/login/cancel","params":{"loginId":id}}));
        }
        result
    }
}

fn login_outcome(msg: &Value, id: &str) -> Option<Result<()>> {
    if msg["method"] != "account/login/completed" || msg["params"]["loginId"] != id {
        return None;
    }
    Some(if msg["params"]["success"] == true {
        Ok(())
    } else {
        Err("Вход не завершён. Запросите новую ссылку и повторите попытку.".into())
    })
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub key: String,
    pub email: String,
    pub plan: String,
    pub workspace: String,
    #[serde(skip)]
    workspace_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub used_percent: f64,
    pub window_duration_mins: Option<i64>,
    pub resets_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Bucket {
    pub name: String,
    pub windows: Vec<Window>,
}

fn buckets(r: &Value) -> Result<Vec<Bucket>> {
    let mut groups = Vec::new();
    let map = r["rateLimitsByLimitId"].as_object();
    let default = map
        .and_then(|m| m.get("codex"))
        .filter(|v| v.is_object())
        .unwrap_or(&r["rateLimits"]);
    let mut add = |id: &str, source: &Value| {
        let windows: Vec<_> = ["primary", "secondary"]
            .iter()
            .filter_map(|field| {
                let mut w = serde_json::from_value::<Window>(source[*field].clone()).ok()?;
                w.used_percent = w.used_percent.clamp(0., 100.);
                w.window_duration_mins = w.window_duration_mins.filter(|v| *v > 0);
                w.resets_at = w.resets_at.filter(|v| *v > 0 && *v < 253402300800);
                Some(w)
            })
            .collect();
        if !windows.is_empty() {
            let name = source["limitName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            groups.push(Bucket {
                name: name.to_string(),
                windows,
            });
        }
    };
    add(default["limitId"].as_str().unwrap_or("codex"), default);
    if let Some(map) = map {
        for (id, snapshot) in map {
            if id != "codex" && default["limitId"] != *id && snapshot != default {
                add(id, snapshot)
            }
        }
    }
    if groups.is_empty() {
        return Err("Для этого аккаунта Codex не передал лимиты.".into());
    }
    Ok(groups)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub slot: String,
    #[serde(flatten)]
    pub who: Identity,
    pub groups: Vec<Bucket>,
    pub updated: u64,
    pub error: Option<String>,
    pub allowed: Option<bool>,
}
impl Account {
    pub fn unavailable(slot: String, err: String) -> Self {
        Self {
            slot,
            who: Identity::default(),
            groups: vec![],
            updated: 0,
            error: Some(err),
            allowed: None,
        }
    }
}
pub fn inspect(
    cli: &platform::Cli,
    home: &Path,
    slot: &str,
    cancel: &AtomicBool,
) -> Result<Option<Account>> {
    let mut rpc = Server::start(cli, home, slot != "main", cancel)?;
    let Some(mut who) = rpc.identity()? else {
        return Ok(None);
    };
    let mut allowed = None;
    let limits = rpc
        .call(
            "account/rateLimits/read",
            json!({"excludeResetCreditDetails":true}),
        )
        .and_then(|r| {
            if let Some(id) = r["accountId"].as_str()
                && !who.workspace_id.is_empty()
                && id != who.workspace_id
            {
                return Err("Во время обновления сменился профиль. Обновите данные.".into());
            }
            allowed = r["ordinaryUsageAllowed"].as_bool();
            if let Some(plan) = r["rateLimits"]["planType"].as_str() {
                who.plan = plan.into()
            }
            buckets(&r)
        });
    let (groups, updated, error) = match limits {
        Ok(g) => (g, now(), None),
        Err(e) => (vec![], 0, Some(e)),
    };
    Ok(Some(Account {
        slot: slot.into(),
        who,
        groups,
        updated,
        error,
        allowed,
    }))
}

pub fn identify(
    cli: &platform::Cli,
    home: &Path,
    isolated: bool,
    cancel: &AtomicBool,
) -> Result<Option<Identity>> {
    Server::start(cli, home, isolated, cancel)?.identity()
}
pub fn add(
    cli: &platform::Cli,
    home: &Path,
    cancel: &AtomicBool,
    show_link: impl FnOnce(&str, u64),
) -> Result<()> {
    let mut rpc = Server::start(cli, home, true, cancel)?;
    if rpc.identity()?.is_some() {
        return Err("В этом профиле уже выполнен вход. Обновите данные.".into());
    }
    rpc.login(show_link)
}
pub fn logout(cli: &platform::Cli, home: &Path, key: &str, cancel: &AtomicBool) -> Result<()> {
    let mut rpc = Server::start(cli, home, true, cancel)?;
    if rpc.identity()?.is_none_or(|a| a.key != key) {
        return Err("Профиль изменился. Обновите список.".into());
    }
    rpc.call("account/logout", Value::Null)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_completion_requires_matching_request() {
        let mut msg =
            json!({"method":"account/login/completed","params":{"loginId":"new","success":true}});
        assert!(login_outcome(&msg, "old").is_none());
        assert_eq!(login_outcome(&msg, "new"), Some(Ok(())));
        msg["params"]["success"] = json!(false);
        assert!(login_outcome(&msg, "new").unwrap().is_err());
        msg["method"] = json!("account/updated");
        assert!(login_outcome(&msg, "new").is_none());
    }
    #[test]
    #[ignore = "Request a link in a temporary empty profile and cancel without signing in"]
    fn isolated_login_link() {
        let cli = platform::find_codex().unwrap();
        let home = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let result = add(&cli, home.path(), &stop, |url, deadline| {
            assert!(platform::login_url(url));
            assert!(deadline > now());
            stop.store(true, std::sync::atomic::Ordering::Release);
        });
        assert_eq!(result, Err(crate::CANCEL.to_owned()));
        assert!(!home.path().join("auth.json").exists());
    }
    #[test]
    fn windows_and_buckets() {
        let w = json!({"usedPercent":27.5,"windowDurationMins":300,"resetsAt":1760000000});
        let a = json!({"limitId":"codex","primary":w,"secondary":{"usedPercent":100,"windowDurationMins":10080}});
        let r = json!({"rateLimits":a,"rateLimitsByLimitId":{"codex":a,"extra":{"primary":w,"limitName":"Extra"}}});
        let data = buckets(&r).unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].windows[1].window_duration_mins, Some(10080));
        assert_eq!(data[0].windows[0].used_percent, 27.5);
        assert_eq!(data[1].name, "Extra");
    }
    #[test]
    fn legacy_or_missing() {
        let r = json!({"rateLimits":{"secondary":{"usedPercent":103,"resetsAt":-1}}});
        let b = buckets(&r).unwrap();
        assert_eq!(b[0].windows[0].used_percent, 100.);
        assert!(b[0].windows[0].resets_at.is_none());
        assert!(buckets(&json!({"rateLimits":{"primary":null}})).is_err())
    }
    #[test]
    #[ignore = "Starts the installed Codex with a blank temporary home"]
    fn isolated_codex() {
        let cli = platform::find_codex().unwrap();
        let blank = tempfile::tempdir().unwrap();
        let user = identify(&cli, blank.path(), true, &AtomicBool::new(false)).unwrap();
        assert!(user.is_none());
    }
    #[test]
    #[ignore = "Uses the installed Codex account in read-only mode"]
    fn installed_codex() {
        let cli = platform::find_codex().unwrap();
        let home = crate::profiles::home().unwrap();
        let a = inspect(&cli, &home, "main", &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert!(a.error.is_none(), "{:?}", a.error);
        assert!(!a.who.key.is_empty());
        println!(
            "Codex windows (minutes): {:?}",
            a.groups[0]
                .windows
                .iter()
                .map(|w| w.window_duration_mins)
                .collect::<Vec<_>>()
        );
    }
}
