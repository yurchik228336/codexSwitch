use crate::{Result, diagnostics, stopped};
use std::{
    ffi::OsString,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, ERROR_SUCCESS, FILETIME, INVALID_HANDLE_VALUE,
    },
    Storage::Packaging::Appx::{
        GetApplicationUserModelId, GetPackagePathByFullName, GetPackagesByPackageFamily,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        RemoteDesktop::ProcessIdToSessionId,
        RestartManager::{
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RM_UNIQUE_PROCESS, RmCancelCurrentTask,
            RmEndSession, RmGetList, RmMainWindow, RmOtherWindow, RmRegisterResources, RmShutdown,
            RmStartSession,
        },
        Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

const FAMILY: &str = "OpenAI.Codex_2p2nqsd0c76g0";
pub const APP_ID: &str = "OpenAI.Codex_2p2nqsd0c76g0!App";
const FAILED: &str = "Windows не дала проверить, закрыт ли Codex.";

fn text(wide: &[u16]) -> &[u16] {
    &wide[..wide.iter().position(|&x| x == 0).unwrap_or(wide.len())]
}

// Query the installed Store package without starting a PowerShell process.
pub fn installed_clis() -> Result<Vec<PathBuf>> {
    const DENIED: &str = "Windows отказала в доступе к пакету Codex (os error 5). Дождитесь окончания обновления Codex и нажмите F5.";
    let mut denied = false;
    let mut candidates = Vec::new();
    let family: Vec<u16> = FAMILY.encode_utf16().chain([0]).collect();
    let mut names = [null_mut(); 16];
    let mut count = names.len() as u32;
    let mut storage = [0u16; 2048];
    let mut length = storage.len() as u32;
    unsafe {
        match GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            names.as_mut_ptr(),
            &mut length,
            storage.as_mut_ptr(),
        ) {
            ERROR_SUCCESS => (),
            ERROR_ACCESS_DENIED => {
                diagnostics::failure(
                    "cli.enumerate.failed",
                    &io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32),
                );
                return Err(DENIED.into());
            }
            _ => return Ok(candidates),
        }
        let mut path = vec![0u16; 32768];
        for name in names.into_iter().take(count as usize) {
            let mut size = path.len() as u32;
            if name.is_null() {
                continue;
            }
            let status = GetPackagePathByFullName(name, &mut size, path.as_mut_ptr());
            if status != ERROR_SUCCESS {
                diagnostics::failure(
                    "cli.package_path.failed",
                    &io::Error::from_raw_os_error(status as i32),
                );
                denied |= status == ERROR_ACCESS_DENIED;
                continue;
            }
            let cli =
                PathBuf::from(OsString::from_wide(text(&path))).join(r"app\resources\codex.exe");
            // Metadata access may be restricted even when execution is allowed.
            if cli.is_absolute()
                && match cli.metadata() {
                    Ok(m) => m.is_file(),
                    Err(e) => {
                        diagnostics::failure("cli.metadata.failed", &e);
                        e.kind() == io::ErrorKind::PermissionDenied
                    }
                }
            {
                candidates.push(cli);
            }
        }
    }
    if candidates.is_empty() && denied {
        return Err(DENIED.into());
    }
    Ok(candidates)
}

fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0).then_some(id)
}

#[derive(Default)]
struct Activity {
    // Renderer processes belong to the desktop root. Only a verified root
    // may ever be registered with Windows for a graceful shutdown.
    desktop: Vec<(RM_UNIQUE_PROCESS, u32)>,
    other: bool,
}
impl Activity {
    fn open(&self) -> bool {
        self.other || !self.desktop.is_empty()
    }

    fn root(&self) -> Option<RM_UNIQUE_PROCESS> {
        let mut roots = self
            .desktop
            .iter()
            .filter(|(_, parent)| !self.desktop.iter().any(|(p, _)| p.dwProcessId == *parent));
        let root = roots.next()?.0;
        roots.next().is_none().then_some(root)
    }
}

fn classify(pid: u32, parent: u32, name: &str, activity: &mut Activity) {
    // codex.exe is also the CLI executable. A filename alone is never
    // sufficient to select an application for shutdown.
    let mut id = [0u16; 160];
    let mut length = id.len() as u32;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            activity.other = true;
            return;
        }
        let owner = OwnedHandle::from_raw_handle(handle);
        let mut path = vec![0u16; 32768];
        let mut n = path.len() as u32;
        if QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut n) == 0 {
            activity.other = true;
            return;
        }
        let path = String::from_utf16_lossy(&path[..n as usize]).to_ascii_lowercase();
        if !path.contains(r"\openai.codex_") || !path.ends_with(&format!(r"\app\{name}")) {
            activity.other |= name == "codex.exe" || path.contains(r"\openai.codex_");
            return;
        }
        if GetApplicationUserModelId(handle, &mut length, id.as_mut_ptr()) != ERROR_SUCCESS
            || !String::from_utf16_lossy(text(&id)).eq_ignore_ascii_case(APP_ID)
        {
            activity.other = true;
            return;
        }
        let Some(process) = unique_process(pid, &owner) else {
            activity.other = true;
            return;
        };
        activity.desktop.push((process, parent))
    }
}
fn unique_process(pid: u32, handle: &impl AsRawHandle) -> Option<RM_UNIQUE_PROCESS> {
    let mut process = RM_UNIQUE_PROCESS {
        dwProcessId: pid,
        ..Default::default()
    };
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe {
        GetProcessTimes(
            handle.as_raw_handle(),
            &mut process.ProcessStartTime,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then_some(process)
}
fn activity() -> Result<Activity> {
    let own = session(std::process::id()).ok_or(FAILED)?;
    let mut activity = Activity::default();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(FAILED.into());
        }
        let snapshot = OwnedHandle::from_raw_handle(snap);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while ok != 0 {
            let name = String::from_utf16_lossy(text(&entry.szExeFile)).to_ascii_lowercase();
            let pid = entry.th32ProcessID;
            let is_app = matches!(name.as_str(), "chatgpt.exe" | "codex.exe");
            let is_cli = name.starts_with("codex-") && name.contains("windows-msvc");
            if is_app || is_cli {
                match session(pid) {
                    Some(s) if s != own => (),
                    Some(_) if is_app => {
                        classify(pid, entry.th32ParentProcessID, &name, &mut activity)
                    }
                    _ => activity.other = true,
                }
            }
            ok = Process32NextW(snap, &mut entry);
        }
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(FAILED.into());
        }
    }
    Ok(activity)
}
pub fn running() -> Result<bool> {
    Ok(activity()?.open())
}

struct Shutdown(u32);
impl Drop for Shutdown {
    fn drop(&mut self) {
        unsafe {
            RmEndSession(self.0);
        }
    }
}

impl Shutdown {
    // Register the exact PID and start time, never a path shared by other
    // processes. Do not send a request if Windows reports extra affected apps.
    fn prepare(target: RM_UNIQUE_PROCESS) -> Option<Self> {
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let mut handle = 0;
        unsafe {
            if RmStartSession(&mut handle, 0, key.as_mut_ptr()) != ERROR_SUCCESS {
                return None;
            }
            let guard = Self(handle);
            if RmRegisterResources(handle, 0, null(), 1, &target, 0, null()) != ERROR_SUCCESS {
                return None;
            }
            let mut info = RM_PROCESS_INFO::default();
            let (mut needed, mut count, mut reboot) = (0, 1, 0);
            if RmGetList(handle, &mut needed, &mut count, &mut info, &mut reboot) != ERROR_SUCCESS
                || count != 1
                || reboot != 0
                || ![RmMainWindow, RmOtherWindow].contains(&info.ApplicationType)
                || info.Process.dwProcessId != target.dwProcessId
                || info.Process.ProcessStartTime.dwLowDateTime
                    != target.ProcessStartTime.dwLowDateTime
                || info.Process.ProcessStartTime.dwHighDateTime
                    != target.ProcessStartTime.dwHighDateTime
            {
                return None;
            }
            Some(guard)
        }
    }

    fn request(&self, cancel: &AtomicBool) {
        // Flags = 0 leaves a non-responsive application running. No forced
        // termination, including when the user cancels this operation.
        thread::scope(|scope| {
            let task = scope.spawn(|| unsafe { RmShutdown(self.0, 0, None) });
            let start = Instant::now();
            while !task.is_finished() {
                if cancel.load(Ordering::Acquire) || start.elapsed() >= Duration::from_secs(8) {
                    unsafe {
                        RmCancelCurrentTask(self.0);
                    }
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        })
    }
}

pub fn close_and_wait(cancel: &AtomicBool, inform: &impl Fn(&str)) -> Result<()> {
    stopped(cancel)?;
    diagnostics::event("desktop.check");
    let current = activity()?;
    if let Some(target) = current.root() {
        diagnostics::event("desktop.close");
        inform("closing");
        if let Some(request) = Shutdown::prepare(target) {
            stopped(cancel)?;
            request.request(cancel);
        }
    }
    let start = Instant::now();
    let mut clear = false;
    let mut notified = false;
    while start.elapsed() < Duration::from_secs(180) {
        stopped(cancel)?;
        if !running()? {
            if clear {
                diagnostics::event("desktop.closed");
                return Ok(());
            }
            clear = true;
        } else {
            clear = false;
            if !notified && start.elapsed() >= Duration::from_millis(900) {
                inform("waiting");
                diagnostics::event("desktop.wait");
                notified = true;
            }
        }
        thread::sleep(Duration::from_millis(if clear {
            120
        } else if notified {
            300
        } else {
            100
        }));
    }
    diagnostics::event("desktop.timeout");
    Err("Codex всё ещё работает. Выйдите через меню приложения и закройте Codex CLI.".into())
}

#[cfg(test)]
mod shutdown_test;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_desktop_root_can_close() {
        let mut state = Activity {
            other: true,
            ..Default::default()
        };
        assert!(state.root().is_none());
        for (pid, parent) in [(12, 11), (13, 12), (11, 1)] {
            state.desktop.push((
                RM_UNIQUE_PROCESS {
                    dwProcessId: pid,
                    ..Default::default()
                },
                parent,
            ));
        }
        assert_eq!(state.root().unwrap().dwProcessId, 11);
        state.desktop.push((
            RM_UNIQUE_PROCESS {
                dwProcessId: 21,
                ..Default::default()
            },
            1,
        ));
        assert!(state.root().is_none());
    }
    #[test]
    #[ignore = "Read-only detection of the running Windows Store app, never sends a close request"]
    fn detect_desktop() {
        let start = Instant::now();
        assert!(
            !installed_clis().unwrap().is_empty(),
            "Windows package missing"
        );
        println!("CLI discovery: {:?}", start.elapsed());
        let state = activity().unwrap();
        println!(
            "Desktop process count: {}, other clients: {}",
            state.desktop.len(),
            state.other
        );
        let target = state.root().expect("Expected one desktop app");
        assert!(
            Shutdown::prepare(target).is_some(),
            "Windows could not isolate the desktop process"
        );
    }
}
