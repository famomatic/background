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
    WS_EX_LAYERED, HWND_BOTTOM, SWP_NOMOVE, SWP_NOSIZE,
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
    /// 24H2: wallpaper windows go directly behind this sibling (the icon layer,
    /// `SHELLDLL_DefView`), which keeps them above the wallpaper WorkerW and
    /// under the icons. `None` = ordinary child of `hwnd`.
    pub behind: Option<HWND>,
    /// 24H2: the wallpaper WorkerW, which must stay the bottom-most child.
    pub worker: Option<HWND>,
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
            return Ok(DesktopParent { hwnd, structure: Structure::Classic, behind: None, worker: None });
        }
        // 24H2: the wallpaper WorkerW is a child of Progman.
        // Windows hosts a layered icon layer (DefView) in Progman and draws the wallpaper in a
        // child WorkerW under it. Our windows are layered children of Progman placed between
        // the two, so they survive the WorkerW being recreated and never cover the icons.
        if let Ok(worker) = FindWindowExW(Some(progman), None, w!("WorkerW"), None) {
            let defview = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None)
                .map_err(|_| "Progman has a WorkerW but no SHELLDLL_DefView".to_string())?;
            return Ok(DesktopParent {
                hwnd: progman,
                structure: Structure::ProgmanChild,
                behind: Some(defview),
                worker: Some(worker),
            });
        }
        Err("no WorkerW found in either layout; run `embed-spike --dump` and report the output".into())
    }
}

/// Runs `f` with this thread in the system-DPI-aware context. The desktop layer (Progman) is
/// system aware; a child placed by a per-monitor-aware thread came out 1.5x too large on a 150 %
/// monitor (the picture was magnified and cropped). Placing it from a system-aware context with
/// the monitor's real pixel rectangle gives the right size and position.
fn with_system_dpi<T>(f: impl FnOnce() -> T) -> T {
    use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE};
    unsafe {
        let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let r = f();
        SetThreadDpiAwarenessContext(old);
        r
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

/// DPI scale (1.0 = 96 dpi) of the monitor at `rect` (virtual-desktop pixels, per-monitor DPI aware
/// process). Asking the monitor rather than the window: a child of the desktop layer reports the
/// DPI of its parent, not of the monitor it covers.
pub fn monitor_scale(rect: RectI) -> f32 {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let m = MonitorFromPoint(POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 }, MONITOR_DEFAULTTONEAREST);
        let (mut x, mut y) = (0u32, 0u32);
        match GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y) {
            Ok(()) if x > 0 => x as f32 / 96.0,
            _ => 1.0,
        }
    }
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
    with_system_dpi(|| attach_inner(window, parent, monitor))
}

fn attach_inner(window: HWND, parent: &DesktopParent, monitor: RectI) -> Result<(), String> {
    unsafe {
        SetParent(window, Some(parent.hwnd)).map_err(|e| format!("SetParent: {e}"))?;
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let style = (style & !WS_POPUP.0) | WS_CHILD.0 | WS_CLIPSIBLINGS.0;
        SetWindowLongPtrW(window, GWL_STYLE, style as isize);
        // Child coordinates are relative to the parent, so convert from screen.
        let mut p = POINT { x: monitor.left, y: monitor.top };
        let _ = ScreenToClient(parent.hwnd, &mut p);
        let flags = SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW;
        SetWindowPos(
            window,
            parent.behind,
            p.x,
            p.y,
            monitor.width(),
            monitor.height(),
            if parent.behind.is_some() { flags } else { flags | SWP_NOZORDER },
        )
        .map_err(|e| format!("SetWindowPos: {e}"))?;
        // New children land on top of siblings; keep the wallpaper layer at the bottom.
        if let Some(worker) = parent.worker {
            let _ = SetWindowPos(worker, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        Ok(())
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

/// PCI ids `(vendor, device)` of the GPU that drives the primary monitor.
///
/// Rendering on any other GPU makes every frame cross adapters (copied through system memory by
/// the compositor): about 100 ms of GPU time per frame on a 4K + 1440p pair here, i.e. 97 %
/// busy at 30 fps on the integrated GPU while the monitors hang off the discrete one.
pub fn display_adapter() -> Option<(u32, u32)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut first_with_output = None;
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(desc) = adapter.GetDesc1() else { continue };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else { break };
                let Ok(od) = output.GetDesc() else { continue };
                if !od.AttachedToDesktop.as_bool() {
                    continue;
                }
                let ids = (desc.VendorId, desc.DeviceId);
                // The primary monitor's origin is (0, 0).
                if od.DesktopCoordinates.left == 0 && od.DesktopCoordinates.top == 0 {
                    return Some(ids);
                }
                first_with_output.get_or_insert(ids);
            }
        }
        first_with_output
    }
}
