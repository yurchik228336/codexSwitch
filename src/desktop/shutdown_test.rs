//! Integration check using a dedicated instance of the test executable.
//! Never discovers or selects real Codex processes.
use super::*;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::WindowsAndMessaging::*,
};

unsafe extern "system" fn fixture_window(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    match message {
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION if w != 0 => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_TIMER => {
            unsafe { PostQuitMessage(1) };
            0
        }
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

#[test]
#[ignore = "Child process used only by graceful_close_fixture"]
fn window_fixture() {
    if std::env::var("CODEX_SWITCH_TEST_WINDOW").as_deref() != Ok("1") {
        return;
    }
    unsafe {
        let window = CreateWindowExW(
            0,
            windows_sys::core::w!("STATIC"),
            windows_sys::core::w!("Codex Switch test fixture"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            50,
            50,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!window.is_null());
        assert_ne!(
            SetWindowLongPtrW(window, GWLP_WNDPROC, fixture_window as *const () as isize),
            0
        );
        assert_ne!(SetTimer(window, 1, 12000, None), 0);
        std::fs::write("ready", b"ok").unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
        assert_eq!(msg.wParam, 0, "fixture timed out");
        DestroyWindow(window);
    }
}

#[test]
#[ignore = "Windows Restart Manager integration on the test process only"]
fn graceful_close_fixture() {
    let home = tempfile::tempdir().unwrap();
    let mut child = crate::platform::hidden(&std::env::current_exe().unwrap())
        .args([
            "--exact",
            "desktop::shutdown_test::window_fixture",
            "--ignored",
        ])
        .env("CODEX_SWITCH_TEST_WINDOW", "1")
        .current_dir(home.path())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !home.path().join("ready").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5) && child.try_wait().unwrap().is_none(),
            "Child failed to start"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let target = unique_process(child.id(), &child).unwrap();
    let rm = Shutdown::prepare(target).expect("Windows should isolate only the test process");
    let begin = Instant::now();
    rm.request(&AtomicBool::new(false));
    assert!(child.wait().unwrap().success());
    println!("Test application closed in {:?}", begin.elapsed());
}
