//! Small Windows system queries and actions the wallpaper needs (PLAN §8.1, P5).

use crate::RectI;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, IsIconic, IsWindow, IsWindowVisible, SW_SHOWNORMAL,
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Hillview");

/// For each monitor: does the foreground window cover all of it (a game, a video, a maximised
/// window with the taskbar hidden)? Then nothing of the wallpaper is visible there and drawing
/// can stop. The desktop itself and our own windows never count.
pub fn covered_by_foreground(monitors: &[RectI]) -> Vec<bool> {
    let mut out = vec![false; monitors.len()];
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return out;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(fg, &mut name) as usize;
        let class = String::from_utf16_lossy(&name[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "SHELLDLL_DefView" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return out;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return out;
        }
        // A few pixels of slack: borderless windows are often off by the frame width.
        const SLACK: i32 = 8;
        for (i, m) in monitors.iter().enumerate() {
            out[i] = r.left <= m.left + SLACK && r.top <= m.top + SLACK && r.right >= m.right - SLACK && r.bottom >= m.bottom - SLACK;
        }
    }
    out
}

/// True while running on battery.
pub fn on_battery() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).is_ok() && s.ACLineStatus == 0 }
}

/// Is this window handle still a window (Explorer restarts take the desktop layer with them)?
pub fn window_alive(hwnd: isize) -> bool {
    unsafe { IsWindow(Some(HWND(hwnd as *mut core::ffi::c_void))).as_bool() }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn autostart_enabled() -> bool {
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)).0 == 0 }
}

/// Adds or removes the "start with Windows" entry. `command` is the full command line.
pub fn set_autostart(on: bool, command: &str) -> Result<(), String> {
    unsafe {
        if on {
            let data = wide(command);
            let e = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, Some(data.as_ptr() as *const _), (data.len() * 2) as u32);
            if e.0 != 0 {
                return Err(format!("registry error {}", e.0));
            }
        } else {
            let e = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
            if e.0 != 0 && e.0 != 2 {
                return Err(format!("registry error {}", e.0));
            }
        }
    }
    Ok(())
}

/// Opens a file with its default program (the config file in the user's editor).
pub fn open_path(path: &str) {
    let p = wide(path);
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}
