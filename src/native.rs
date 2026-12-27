use crate::Result;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null};
use windows_sys::{
    Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::Dialogs::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

fn fill(buffer: &mut [u16], text: &str) {
    let mut end = 0;
    for ch in text.chars() {
        if end + ch.len_utf16() >= buffer.len() {
            break;
        }
        end += ch.encode_utf16(&mut buffer[end..]).len();
    }
    buffer[end] = 0;
}

// Only the native dialog decides where to read or save. Never accept a path over IPC.
pub fn pick(owner: isize, save: bool) -> Result<Option<PathBuf>> {
    let mut file = vec![0u16; 32768];
    if save {
        fill(&mut file, "CodexSwitch-accounts.codexswitch")
    }
    let mut options = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrFilter: w!("Codex Switch (*.codexswitch)\0*.codexswitch\0"),
        nFilterIndex: 1,
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrDefExt: w!("codexswitch"),
        lpstrTitle: if save {
            w!("Экспорт аккаунтов")
        } else {
            w!("Импорт аккаунтов")
        },
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_DONTADDTORECENT
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        ..Default::default()
    };
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut options)
        } else {
            GetOpenFileNameW(&mut options)
        }
    };
    if ok == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(None)
        } else {
            Err("Не удалось открыть окно выбора файла.".into())
        };
    }
    let end = file
        .iter()
        .position(|c| *c == 0)
        .ok_or("Слишком длинный путь.")?;
    Ok(Some(PathBuf::from(OsString::from_wide(&file[..end]))))
}

const TRAY_EVENT: u32 = WM_APP + 722;
pub fn on_message(msg: *const std::ffi::c_void) -> bool {
    // Tao supplies a valid MSG for the duration of this hook.
    let msg = unsafe { &*msg.cast::<MSG>() };
    if msg.message != TRAY_EVENT {
        return false;
    }
    if matches!(msg.lParam as u32, NIN_BALLOONUSERCLICK | WM_LBUTTONUP) {
        unsafe {
            if IsIconic(msg.hwnd) != 0 {
                ShowWindow(msg.hwnd, SW_RESTORE);
            }
            SetForegroundWindow(msg.hwnd);
        }
    }
    true
}

pub struct Tray {
    owner: isize,
    visible: bool,
}
impl Tray {
    pub fn new(owner: isize) -> Self {
        Self {
            owner,
            visible: false,
        }
    }
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.owner as _,
            uID: 1,
            ..Default::default()
        }
    }
    pub fn show(&mut self, text: &str, sound: bool) -> bool {
        let mut info = self.data();
        info.uFlags = NIF_INFO | NIF_TIP | NIF_MESSAGE | NIF_ICON;
        info.uCallbackMessage = TRAY_EVENT;
        info.hIcon = unsafe { LoadIconW(GetModuleHandleW(null()), 1usize as _) };
        fill(&mut info.szTip, "Codex Switch");
        fill(&mut info.szInfoTitle, "Codex Switch · Лимиты");
        fill(&mut info.szInfo, text);
        info.dwInfoFlags =
            NIIF_INFO | NIIF_RESPECT_QUIET_TIME | if sound { 0 } else { NIIF_NOSOUND };
        self.visible = unsafe {
            (self.visible && Shell_NotifyIconW(NIM_MODIFY, &info) != 0)
                || Shell_NotifyIconW(NIM_ADD, &info) != 0
        };
        self.visible
    }
    pub fn close(&mut self) {
        if self.visible {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            self.visible = false;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn utf16_boundary() {
        let mut buf = [0u16; 4];
        super::fill(&mut buf, "Я🔔!");
        assert_eq!(String::from_utf16(&buf[..3]).unwrap(), "Я🔔");
        super::fill(&mut buf, "12🔔");
        assert_eq!(buf[2], 0);
    }
}
