//! Notification-area icon with a small menu (PLAN P5): pause, open the config, reload,
//! start with Windows, quit. A hidden window receives the icon's messages on the thread that
//! runs the event loop, and the menu choices are queued for the app to pick up.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP};
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, HICON, HWND_MESSAGE, ICONINFO, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCmd {
    Settings,
    TogglePause,
    OpenConfig,
    Reload,
    ToggleAutostart,
    Quit,
}

static QUEUE: Mutex<Vec<TrayCmd>> = Mutex::new(Vec::new());
static PAUSED: AtomicBool = AtomicBool::new(false);
static AUTOSTART: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static ICON: Mutex<isize> = Mutex::new(0);

const WM_TRAY: u32 = WM_APP + 1;
const ID_SETTINGS: usize = 6;
const ID_PAUSE: usize = 1;
const ID_CONFIG: usize = 2;
const ID_RELOAD: usize = 3;
const ID_AUTOSTART: usize = 4;
const ID_QUIT: usize = 5;

pub struct Tray {
    hwnd: HWND,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A 32x32 icon drawn in code: a sky disc, a sun and a dark hill.
fn make_icon() -> Option<HICON> {
    const N: i32 = 32;
    let mut px = vec![0u8; (N * N * 4) as usize]; // BGRA
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let r = (fx * fx + fy * fy).sqrt();
            if r > 15.5 {
                continue;
            }
            let t = y as f32 / N as f32;
            // Sky: deep blue at the top to warm orange at the horizon.
            let mut c = [40.0 + 200.0 * t * t, 60.0 + 110.0 * t * t, 130.0 - 40.0 * t];
            let (sx, sy) = (x as f32 + 0.5 - 21.0, y as f32 + 0.5 - 15.0);
            let sd = (sx * sx + sy * sy).sqrt();
            if sd < 5.0 {
                c = [255.0, 224.0, 120.0];
            } else if sd < 7.0 {
                let k = (7.0 - sd) / 2.0 * 0.5;
                c = [c[0] + (255.0 - c[0]) * k, c[1] + (220.0 - c[1]) * k, c[2] + (140.0 - c[2]) * k];
            }
            // Hill.
            let hill = 21.0 + 3.0 * ((x as f32) * 0.28).sin();
            if y as f32 > hill {
                c = [24.0, 34.0, 52.0];
            }
            let i = ((y * N + x) * 4) as usize;
            px[i] = c[2] as u8;
            px[i + 1] = c[1] as u8;
            px[i + 2] = c[0] as u8;
            px[i + 3] = 255;
        }
    }
    unsafe {
        let color: HBITMAP = CreateBitmap(N, N, 1, 32, Some(px.as_ptr() as *const _));
        let mask: HBITMAP = CreateBitmap(N, N, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TRAY {
        let ev = (lp.0 as u32) & 0xFFFF;
        if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
            show_menu(hwnd);
        }
        return LRESULT(0);
    }
    if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) {
        // Explorer restarted: its notification area is empty again.
        add_icon(hwnd);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let paused = PAUSED.load(Ordering::Relaxed);
    let auto = AUTOSTART.load(Ordering::Relaxed);
    let add = |id: usize, text: &str, checked: bool| {
        let t = wide(text);
        let _ = AppendMenuW(menu, if checked { MF_STRING | MF_CHECKED } else { MF_STRING }, id, PCWSTR(t.as_ptr()));
    };
    add(ID_SETTINGS, "설정 열기…", false);
    add(ID_PAUSE, if paused { "재개" } else { "일시정지" }, false);
    add(ID_CONFIG, "설정 파일 열기", false);
    add(ID_RELOAD, "설정 다시 읽기", false);
    add(ID_AUTOSTART, "Windows 시작 시 실행", auto);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    add(ID_QUIT, "종료", false);
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    // The menu closes properly only if its owner is the foreground window.
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, Some(0), hwnd, None).0 as usize;
    let _ = DestroyMenu(menu);
    let c = match cmd {
        ID_SETTINGS => TrayCmd::Settings,
        ID_PAUSE => TrayCmd::TogglePause,
        ID_CONFIG => TrayCmd::OpenConfig,
        ID_RELOAD => TrayCmd::Reload,
        ID_AUTOSTART => TrayCmd::ToggleAutostart,
        ID_QUIT => TrayCmd::Quit,
        _ => return,
    };
    if let Ok(mut q) = QUEUE.lock() {
        q.push(c);
    }
}

unsafe fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    if let Ok(i) = ICON.lock() {
        nid.hIcon = HICON(*i as *mut core::ffi::c_void);
    }
    let tip = wide("Hillview");
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

unsafe fn add_icon(hwnd: HWND) {
    let nid = icon_data(hwnd);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

impl Tray {
    /// Creates the icon. Call on the thread that runs the event loop.
    pub fn new() -> Option<Tray> {
        unsafe {
            if let Some(icon) = make_icon() {
                if let Ok(mut i) = ICON.lock() {
                    *i = icon.0 as isize;
                }
            }
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("HillviewTray"), ..Default::default() };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("HillviewTray"),
                w!("Hillview"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .ok()?;
            add_icon(hwnd);
            Some(Tray { hwnd })
        }
    }

    /// Tells the menu what to show as checked / which label to use.
    pub fn set_state(&self, paused: bool, autostart: bool) {
        PAUSED.store(paused, Ordering::Relaxed);
        AUTOSTART.store(autostart, Ordering::Relaxed);
    }

    /// Menu choices made since the last call.
    pub fn poll(&self) -> Vec<TrayCmd> {
        QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let nid = icon_data(self.hwnd);
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}
