//! P0 spike: put a solid-colour window behind the desktop icons, one per
//! monitor. Verified on Windows 11 24H2 (Progman-child WorkerW layout).
//!
//! A plain child window of the wallpaper WorkerW is never composited there:
//! the WorkerW is WS_EX_LAYERED, and Wallpaper Engine's children are LAYERED too.
//! Hence WS_EX_LAYERED + SetLayeredWindowAttributes below. Real wgpu windows
//! should be created the same way (PLAN §8.1).
//!
//!   embed-spike [--seconds N] [--dump]
//!
//! Expected: each monitor shows its own colour behind the icons and taskbar for
//! N seconds (default 20), then the normal wallpaper returns.

#[cfg(not(windows))]
fn main() {
    eprintln!("embed-spike only runs on Windows");
}

#[cfg(windows)]
fn main() {
    use hillview_platform::win::embed;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    use windows::Win32::UI::WindowsAndMessaging::*;

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--dump") {
        print!("{}", embed::dump_tree());
        return;
    }
    let seconds: u32 = args
        .iter()
        .position(|a| a == "--seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);

    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_TIMER {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(h, m, w, l)
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let parent = match embed::find_desktop_parent() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        };
        println!("desktop layer: {:?} ({:?})", parent.hwnd.0, parent.structure);

        let hinst = GetModuleHandleW(PCWSTR::null()).unwrap();
        // BGR colours, one per monitor.
        let colors = [0x5456d6u32, 0xd9994d, 0x45c07a, 0x30b8e6];
        let mut windows_made = Vec::new();
        for (i, (rect, _primary)) in embed::monitor_rects().into_iter().enumerate() {
            // One window class per monitor so each has its own brush colour.
            let name: Vec<u16> = format!("HillviewSpike{i}\0").encode_utf16().collect();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(name.as_ptr()),
                hbrBackground: CreateSolidBrush(COLORREF(colors[i % colors.len()])),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_LAYERED,
                PCWSTR(name.as_ptr()),
                w!("Hillview spike"),
                WS_POPUP,
                0,
                0,
                16,
                16,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("CreateWindowExW");
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            match embed::attach(hwnd, &parent, rect) {
                Ok(()) => println!("monitor {i}: attached at {:?}", rect),
                Err(e) => eprintln!("monitor {i}: {e}"),
            }
            windows_made.push(hwnd);
        }
        if let Some(first) = windows_made.first() {
            SetTimer(Some(*first), 1, seconds * 1000, None);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for h in windows_made {
            let _ = DestroyWindow(h);
        }
        // Make Explorer repaint the real wallpaper.
        let _ = SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, None, SPIF_UPDATEINIFILE);
    }
}
