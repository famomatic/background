use crate::RectI;
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, ScreenToClient, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, FindWindowExW, FindWindowW, GetClassNameW, GetWindowLongPtrW, GetWindowRect,
    IsWindowVisible, SendMessageTimeoutW, SetParent, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SMTO_NORMAL,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, WS_CHILD, WS_CLIPSIBLINGS, WS_POPUP,
    GWL_EXSTYLE, LWA_ALPHA, SetLayeredWindowAttributes, SystemParametersInfoW, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER,
    WS_EX_LAYERED,
};

/// Which window layout the shell is using.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Structure {
    /// A top-level `WorkerW` holds `SHELLDLL_DefView` (icons); the `WorkerW`
    /// created after it is the wallpaper layer.
    Classic,
    /// Windows 11 24H2 and later: `WorkerW` is a child of `Progman`.
    ProgmanChild,
}

#[derive(Debug, Clone, Copy)]
pub struct DesktopParent {
    pub hwnd: HWND,
    pub structure: Structure,
}

/// Finds the window to parent wallpaper windows to. Detects the layout from
/// the window tree instead of from the Windows version.
pub fn find_desktop_parent() -> Result<DesktopParent, String> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).map_err(|_| "Progman window not found".to_string())?;
        // Ask Progman to create the WorkerW wallpaper layer.
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, Some(&mut result));

        // Classic: find the top-level window that hosts the icons, then take
        // the WorkerW that follows it.
        struct Search {
            found: Option<HWND>,
        }
        unsafe extern "system" fn each(top: HWND, lp: LPARAM) -> BOOL {
            let s = &mut *(lp.0 as *mut Search);
            let defview = FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), None);
            if defview.is_ok() && class_of(top) != "Progman" {
                if let Ok(next) = FindWindowExW(None, Some(top), w!("WorkerW"), None) {
                    s.found = Some(next);
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
        let mut s = Search { found: None };
        let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize));
        if let Some(hwnd) = s.found {
            return Ok(DesktopParent { hwnd, structure: Structure::Classic });
        }
        // 24H2: the wallpaper WorkerW is a child of Progman.
        if let Ok(hwnd) = FindWindowExW(Some(progman), None, w!("WorkerW"), None) {
            return Ok(DesktopParent { hwnd, structure: Structure::ProgmanChild });
        }
        Err("no WorkerW found in either layout; run `embed-spike --dump` and report the output".into())
    }
}

/// Like [`attach`] for a window made by another library (e.g. winit), given as a
/// raw `HWND` value. The wallpaper WorkerW is layered, so the child must be
/// layered too or it is never composited (verified on 24H2).
pub fn attach_hwnd(hwnd: isize, parent: &DesktopParent, monitor: RectI) -> Result<(), String> {
    let window = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let ex = GetWindowLongPtrW(window, GWL_EXSTYLE);
        SetWindowLongPtrW(window, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
        SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA).map_err(|e| format!("SetLayeredWindowAttributes: {e}"))?;
    }
    attach(window, parent, monitor)
}

/// Makes Explorer repaint the real wallpaper after our windows are gone.
pub fn refresh_wallpaper() {
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, None, SPIF_UPDATEINIFILE);
    }
}

/// Makes `window` a child of the desktop layer and places it over `monitor`
/// (virtual-desktop pixels; the origin can be negative).
pub fn attach(window: HWND, parent: &DesktopParent, monitor: RectI) -> Result<(), String> {
    unsafe {
        SetParent(window, Some(parent.hwnd)).map_err(|e| format!("SetParent: {e}"))?;
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let style = (style & !WS_POPUP.0) | WS_CHILD.0 | WS_CLIPSIBLINGS.0;
        SetWindowLongPtrW(window, GWL_STYLE, style as isize);
        // Child coordinates are relative to the parent, so convert from screen.
        let mut p = POINT { x: monitor.left, y: monitor.top };
        let _ = ScreenToClient(parent.hwnd, &mut p);
        SetWindowPos(
            window,
            None,
            p.x,
            p.y,
            monitor.width(),
            monitor.height(),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        )
        .map_err(|e| format!("SetWindowPos: {e}"))
    }
}

/// Monitor rectangles in virtual-desktop pixels, primary first.
pub fn monitor_rects() -> Vec<(RectI, bool)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<(RectI, bool)>);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut info).as_bool() {
            let r = info.rcMonitor;
            out.push((RectI { left: r.left, top: r.top, right: r.right, bottom: r.bottom }, info.dwFlags & 1 != 0));
        }
        BOOL(1)
    }
    let mut v: Vec<(RectI, bool)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|(_, primary)| !*primary);
    v
}

/// A text dump of the desktop window tree, for diagnosing other Windows builds.
pub fn dump_tree() -> String {
    let mut out = String::new();
    unsafe {
        unsafe extern "system" fn top(h: HWND, lp: LPARAM) -> BOOL {
            let out = &mut *(lp.0 as *mut String);
            let class = class_of(h);
            if class == "Progman" || class == "WorkerW" {
                out.push_str(&format!("{class} {:?} {}\n", h.0, describe(h)));
                let _ = EnumChildWindows(Some(h), Some(child), LPARAM(lp.0));
            }
            BOOL(1)
        }
        unsafe extern "system" fn child(h: HWND, lp: LPARAM) -> BOOL {
            let out = &mut *(lp.0 as *mut String);
            out.push_str(&format!("    child {} {:?} {}\n", class_of(h), h.0, describe(h)));
            BOOL(1)
        }
        let _ = EnumWindows(Some(top), LPARAM(&mut out as *mut String as isize));
    }
    out
}

unsafe fn describe(h: HWND) -> String {
    let mut r = RECT::default();
    let _ = GetWindowRect(h, &mut r);
    format!("rect=({},{},{},{}) visible={}", r.left, r.top, r.right, r.bottom, IsWindowVisible(h).as_bool())
}

unsafe fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = GetClassNameW(h, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}
