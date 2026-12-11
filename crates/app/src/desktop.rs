//! P0 spike: one wgpu window per monitor, parented to the desktop layer.
//! Draws the sky; each window shows its own monitor's part of the shared sky space.

use crate::{cli::Args, common, frameapi};
use hillview_platform::win::{embed, system, tray};
use hillview_platform::RectI;
use std::path::PathBuf;
use std::time::SystemTime;
use hillview_core::config::Config;
use hillview_core::layout::RectF;
use hillview_core::sky::{SkyFrame, SkySpace};
use hillview_core::time::TimeSource;
use hillview_render::Gpu;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    platform::windows::WindowAttributesExtWindows,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowId},
};

/// What it takes to render one monitor at preview size.
struct Preview {
    renderer: common::Renderer,
    off: hillview_render::offscreen::Offscreen,
    size: (u32, u32),
}

struct Mon {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pass: common::Renderer,
    gpu: Arc<Gpu>,
    /// Small offscreen renderer for the frame API, made when someone first asks.
    preview: Option<Preview>,
    /// Consecutive frames the surface was unusable (lost/outdated): a few are normal, many mean
    /// the swapchain is gone.
    bad_frames: u32,
}

struct App {
    args: Args,
    cfg: Config,
    /// 0 none, 1 rain, 2 snow: falling things need a steadier frame rate.
    fx_kind: u8,
    tray: Option<tray::Tray>,
    /// The frame server (`[api]`), and when the next preview frame is due while someone is asking.
    api: Option<frameapi::Api>,
    next_preview: Instant,
    /// The settings window (its own process), if one is open.
    settings_proc: Option<std::process::Child>,
    /// Paused from the tray.
    paused: bool,
    /// Per monitor: a window covers it completely (nothing to draw).
    covered: Vec<bool>,
    on_battery: bool,
    last_poll: Instant,
    /// Monitor layout and desktop layer the windows were made for; a change means rebuild.
    rects_sig: Vec<RectI>,
    parent_hwnd: isize,
    cfg_path: Option<PathBuf>,
    cfg_seen: Option<SystemTime>,
    /// Rendering on a GPU that does not drive the monitors: every presented frame is a cross-GPU
    /// copy, so the extra frame rates for rain and music are kept lower.
    cross_gpu: bool,
    audio: crate::audio::Source,
    /// The music is moving things: draw smoothly.
    audio_busy: bool,
    weather: crate::live::WeatherSource,
    /// Smallest centimetres-per-rendered-pixel over the monitors: sets how often motion is visible.
    min_cm_per_px: f32,
    time: TimeSource,
    space: Option<SkySpace>,
    mons: Vec<Mon>,
    started: Instant,
    next_frame: Instant,
}

pub fn run(args: Args) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    let cfg_path = args.config.clone().or_else(common::default_config_path);
    let (mut cfg, notes) = common::load_config(cfg_path.as_deref());
    for n in &notes {
        eprintln!("config: {n}");
    }
    let audio = crate::audio::Source::new(&cfg, args.audio.as_deref())?;
    let (weather, wnotes) = crate::live::setup(&mut cfg, args.weather.as_deref(), true);
    for n in &wnotes {
        eprintln!("{n}");
    }
    let time = common::time_source_at(&mut cfg, args.at.as_deref())?;
    let api = if cfg.api.enabled {
        match frameapi::Api::start(cfg.api.port, event_loop.create_proxy()) {
            Ok(a) => {
                eprintln!("frame api: http://127.0.0.1:{}/info", cfg.api.port);
                Some(a)
            }
            Err(e) => {
                eprintln!("frame api: cannot start ({e})");
                None
            }
        }
    } else {
        None
    };
    let cfg_seen = cfg_path.as_deref().and_then(common::mtime);
    let mut app = App {
        tray: None,
        api,
        next_preview: Instant::now(),
        settings_proc: None,
        paused: false,
        covered: Vec::new(),
        on_battery: false,
        last_poll: Instant::now(),
        rects_sig: Vec::new(),
        parent_hwnd: 0,
        cfg_path,
        cfg_seen,
        args, cfg, fx_kind: 0, cross_gpu: false, audio, audio_busy: false, weather, min_cm_per_px: f32::MAX, time, space: None, mons: Vec::new(), started: Instant::now(), next_frame: Instant::now() };
    let r = event_loop.run_app(&mut app).map_err(|e| e.to_string());
    app.mons.clear();
    embed::refresh_wallpaper();
    r
}

impl App {
    fn setup(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let parent = embed::find_desktop_parent()?;
        eprintln!("desktop layer: {:?} ({:?})", parent.hwnd.0, parent.structure);
        self.parent_hwnd = parent.hwnd.0 as isize;
        self.rects_sig = embed::monitor_rects().into_iter().map(|(r, _)| r).collect();
        let instance = hillview_render::desktop_instance();
        let mut gpu: Option<Arc<Gpu>> = None;
        let mut cm: Vec<([f32; 2], [f32; 2])> = Vec::new();
        let mut primary_scale = 1.0f32;
        for (i, (rect, _primary)) in embed::monitor_rects().into_iter().enumerate() {
            let attrs = Window::default_attributes()
                .with_title("Hillview")
                .with_decorations(false)
                .with_visible(false)
                .with_no_redirection_bitmap(true)
                .with_inner_size(winit::dpi::PhysicalSize::new(rect.width() as u32, rect.height() as u32));
            let window = Arc::new(el.create_window(attrs).map_err(|e| format!("window: {e}"))?);
            let RawWindowHandle::Win32(h) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
                return Err("not a Win32 window".into());
            };
            embed::attach_hwnd(h.hwnd.get(), &parent, rect)?;
            let surface = instance.create_surface(window.clone()).map_err(|e| format!("surface: {e}"))?;
            let gpu = match &gpu {
                Some(g) => g.clone(),
                None => {
                    let g = Gpu::with_instance_preferring(instance.clone(), Some(&surface), if self.cfg.display.gpu == "low-power" { None } else { embed::display_adapter() })?;
                    eprintln!("GPU: {}", g.describe());
                    gpu = Some(g.clone());
                    g
                }
            };
            // The swapchain follows the monitor's real pixels, whatever size the window reports.
            let size = winit::dpi::PhysicalSize::new(rect.width() as u32, rect.height() as u32);
            let info = gpu.adapter.get_info();
            let cross = embed::display_adapter().is_some_and(|d| d != (info.vendor, info.device));
            self.cross_gpu = cross;
            // 0 = auto: presenting across GPUs is the expensive part, so render at half size then.
            let rs = match self.cfg.display.render_scale {
                x if x <= 0.0 => if cross { 0.5 } else { 1.0 },
                x => x.clamp(0.25, 1.0),
            };
            let sw = ((size.width as f32 * rs).round() as u32).max(1);
            let sh = ((size.height as f32 * rs).round() as u32).max(1);
            let mut config = surface
                .get_default_config(&gpu.adapter, sw, sh)
                .ok_or("surface not supported")?;
            let caps = surface.get_capabilities(&gpu.adapter);
            if let Some(f) = caps.formats.iter().copied().find(|f| !f.has_srgb_suffix()) {
                config.format = f;
            }
            eprintln!(
                "monitor {i}: rect {:?}, window {}x{}, scale {}, format {:?}",
                rect, size.width, size.height, embed::monitor_scale(rect), config.format
            );
            // Physical size is estimated from the pixel size at 96 dpi x scale; the real EDID size comes in P5.
            let scale = embed::monitor_scale(rect);
            if i == 0 {
                primary_scale = scale;
            }
            let cm_per_px = 2.54 / (96.0 * scale);
            self.min_cm_per_px = self.min_cm_per_px.min(cm_per_px);
            let pos_cm_per_px = 2.54 / (96.0 * primary_scale);
            cm.push((
                [rect.left as f32 * pos_cm_per_px, rect.top as f32 * pos_cm_per_px],
                [rect.width() as f32 * cm_per_px, rect.height() as f32 * cm_per_px],
            ));
            surface.configure(&gpu.device, &config);
            let pass = common::Renderer::new(gpu.clone(), config.format, self.args.shader_dir.as_deref())?;
            self.mons.push(Mon { window, surface, config, pass, gpu, preview: None, bad_frames: 0 });
        }
        self.space = Some(common::sky_space(&self.cfg, &cm));
        if let Some(api) = &self.api {
            api.set_monitors(
                embed::monitor_rects()
                    .into_iter()
                    .enumerate()
                    .map(|(i, (r, primary))| frameapi::MonInfo {
                        index: i,
                        x: r.left,
                        y: r.top,
                        width: r.width() as u32,
                        height: r.height() as u32,
                        scale: embed::monitor_scale(r),
                        primary,
                    })
                    .collect(),
            );
        }
        Ok(())
    }

    /// Once a second: tray choices, monitor changes, Explorer restarts, config edits, full-screen
    /// windows and the power source.
    fn poll(&mut self, el: &ActiveEventLoop) {
        let mut reload = false;
        let cmds = self.tray.as_ref().map(|t| t.poll()).unwrap_or_default();
        for c in cmds {
            match c {
                tray::TrayCmd::Settings => {
                    // One window at a time: a finished process can be replaced.
                    let open = self.settings_proc.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
                    if !open {
                        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "hillview.exe".into()));
                        cmd.arg("--settings");
                        if let Some(p) = &self.args.config {
                            cmd.arg("--config").arg(p);
                        }
                        match cmd.spawn() {
                            Ok(c) => self.settings_proc = Some(c),
                            Err(e) => eprintln!("settings: cannot start the settings window: {e}"),
                        }
                    }
                }
                tray::TrayCmd::TogglePause => self.paused = !self.paused,
                tray::TrayCmd::Reload => reload = true,
                tray::TrayCmd::OpenConfig => {
                    if let Some(p) = &self.cfg_path {
                        if !p.exists() {
                            if let Some(dir) = p.parent() {
                                let _ = std::fs::create_dir_all(dir);
                            }
                            let _ = std::fs::write(p, include_str!("../../../config.example.toml"));
                        }
                        system::open_path(&p.to_string_lossy());
                    }
                }
                tray::TrayCmd::ToggleAutostart => {
                    let on = !system::autostart_enabled();
                    let exe = std::env::current_exe().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
                    if let Err(e) = system::set_autostart(on, &format!("\"{exe}\" --desktop --seconds 0")) {
                        eprintln!("autostart: {e}");
                    }
                }
                tray::TrayCmd::Quit => {
                    el.exit();
                    return;
                }
            }
        }
        // The config file was edited.
        if let Some(p) = self.cfg_path.clone() {
            let m = common::mtime(&p);
            if m != self.cfg_seen {
                self.cfg_seen = m;
                reload = true;
            }
        }
        if reload {
            let (mut cfg, mut notes) = common::load_config(self.cfg_path.as_deref());
            if let Ok(a) = crate::audio::Source::new(&cfg, self.args.audio.as_deref()) {
                self.audio = a;
            }
            let (weather, wnotes) = crate::live::setup(&mut cfg, self.args.weather.as_deref(), true);
            self.weather = weather;
            notes.extend(wnotes);
            for n in &notes {
                eprintln!("config: {n}");
            }
            self.time.set_zone(cfg.zone());
            self.cfg = cfg;
            eprintln!("config reloaded");
        }
        // Monitors plugged or unplugged, resolution or DPI changed, or Explorer restarted (its
        // desktop layer is a new window): make the windows again.
        let rects: Vec<RectI> = embed::monitor_rects().into_iter().map(|(r, _)| r).collect();
        let gpu_gone = self.mons.iter().any(|m| m.gpu.is_lost() || m.bad_frames > 30);
        let stale = self.mons.is_empty() || rects != self.rects_sig || !system::window_alive(self.parent_hwnd) || gpu_gone;
        if stale || reload {
            if stale {
                eprintln!("{}: rebuilding the wallpaper windows", if gpu_gone { "GPU lost or surface dead" } else { "desktop changed" });
            }
            self.mons.clear();
            self.space = None;
            self.min_cm_per_px = f32::MAX;
            if let Err(e) = self.setup(el) {
                eprintln!("rebuild failed ({e}); trying again in a second");
                self.mons.clear();
                self.rects_sig.clear();
            }
        }
        let covered = system::covered_by_foreground(&rects);
        if covered != self.covered {
            eprintln!("covered monitors: {covered:?}");
        }
        self.covered = covered;
        self.on_battery = system::on_battery();
        if let Some(t) = &self.tray {
            t.set_state(self.paused, system::autostart_enabled());
        }
    }

    /// The sky and weather for this moment (also updates what decides the frame rate).
    fn make_frame(&mut self) -> Option<(SkyFrame, f32)> {
        let space = self.space.as_ref()?;
        let real = self.started.elapsed().as_secs_f64();
        let mut frame = SkyFrame::compute(space, &self.cfg, self.time.now(), real);
        frame.apply_weather(&self.weather.current(self.time.is_real_time()), real, self.cfg.scene.view_azimuth);
        self.fx_kind = frame.fx.kind;
        frame.apply_audio(&self.audio.levels(real), &self.cfg.audio);
        self.audio_busy = frame.audio[3] > 0.0 && frame.audio[..3].iter().any(|l| *l > 0.03);
        Some((frame, real as f32))
    }

    /// Frames for the frame API: only for monitors someone asked for in the last few seconds.
    fn render_previews(&mut self) {
        let Some(api) = self.api.clone() else { return };
        let wanted = api.wanted();
        if wanted.is_empty() {
            return;
        }
        let Some((frame, t)) = self.make_frame() else { return };
        let Some(space) = self.space.as_ref() else { return };
        for n in wanted {
            let (Some(m), Some(rect)) = (self.mons.get_mut(n), self.rects_sig.get(n)) else { continue };
            let (pw, ph) = frameapi::MonInfo { index: n, x: 0, y: 0, width: rect.width() as u32, height: rect.height() as u32, scale: 1.0, primary: false }.preview_size();
            if m.preview.as_ref().is_none_or(|p| p.size != (pw, ph)) {
                match common::Renderer::new(m.gpu.clone(), hillview_render::offscreen::FORMAT, self.args.shader_dir.as_deref()) {
                    Ok(renderer) => {
                        m.preview = Some(Preview { renderer, off: hillview_render::offscreen::Offscreen::new(&m.gpu, (pw, ph)), size: (pw, ph) });
                    }
                    Err(e) => {
                        eprintln!("frame api: preview renderer: {e}");
                        continue;
                    }
                }
            }
            let Some(p) = m.preview.as_mut() else { continue };
            let whole = RectF { x: 0.0, y: 0.0, w: pw as f32, h: ph as f32 };
            p.renderer.draw(&p.off.view, (pw, ph), &[whole], &space.monitors[n..=n], n, &self.cfg, &frame, t);
            match p.off.read_rgba(&m.gpu).and_then(|rgba| frameapi::encode_jpeg(&rgba, pw, ph)) {
                Ok(jpeg) => api.publish(n, jpeg),
                Err(e) => eprintln!("frame api: {e}"),
            }
        }
    }

    fn draw(&mut self) {
        if self.paused {
            return;
        }
        let Some((frame, t)) = self.make_frame() else { return };
        let Some(space) = self.space.as_ref() else { return };
        for (i, m) in self.mons.iter_mut().enumerate() {
            if self.covered.get(i).copied().unwrap_or(false) {
                continue;
            }
            let (w, h) = (m.config.width, m.config.height);
            let tex = match m.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                    m.bad_frames = 0;
                    t
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    m.bad_frames += 1;
                    m.surface.configure(m.pass.device(), &m.config);
                    continue;
                }
                _ => continue,
            };
            let view = tex.texture.create_view(&Default::default());
            let whole = RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
            m.pass.draw(&view, (w, h), &[whole], &space.monitors[i..=i], i, &self.cfg, &frame, t);
            m.window.pre_present_notify();
            m.pass.queue().present(tex);
        }
    }
}

impl ApplicationHandler for App {
    /// The frame API wakes the loop when a request needs a frame.
    fn user_event(&mut self, _el: &ActiveEventLoop, _event: ()) {}

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.mons.is_empty() {
            return;
        }
        if let Err(e) = self.setup(el) {
            eprintln!("error: {e}");
            el.exit();
            return;
        }
        self.tray = tray::Tray::new();
        if self.tray.is_none() {
            eprintln!("tray: could not create the notification icon");
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            // Drawing happens once per tick in `about_to_wait` (all monitors together): a redraw
            // request per window used to draw every monitor once per window.
            WindowEvent::RedrawRequested => {}
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let secs = self.args.seconds.unwrap_or(20);
        if secs > 0 && self.started.elapsed() >= Duration::from_secs(secs as u64) {
            el.exit();
            return;
        }
        let now = Instant::now();
        if now.duration_since(self.last_poll) >= Duration::from_millis(1000) {
            self.last_poll = now;
            self.poll(el);
        }
        // Frames for the frame API (they ignore pause and full-screen windows: someone asked).
        let asking = self.api.as_ref().is_some_and(|a| !a.wanted().is_empty());
        if asking && now >= self.next_preview {
            self.render_previews();
            self.next_preview = Instant::now() + Duration::from_millis(100);
        }
        let preview_due = if asking { Some(self.next_preview) } else { None };
        // Nothing to draw (paused, or every monitor is covered): just look again in a second.
        let visible = !self.paused
            && !self.mons.is_empty()
            && (self.covered.is_empty() || self.covered.iter().take(self.mons.len()).any(|c| !*c));
        if !visible {
            self.next_frame = now + Duration::from_millis(1000);
            el.set_control_flow(ControlFlow::WaitUntil(preview_due.map_or(self.next_frame, |p| p.min(self.next_frame))));
            return;
        }
        // Redraw at the configured rate, not as fast as the display refreshes (a wallpaper must stay cheap).
        if now >= self.next_frame {
            self.draw();
            // Clouds are the fastest thing on screen: draw (and present, which is the costly part
            // across GPUs) only when they have moved about one screen pixel; stars twinkle at
            // >= 8 fps, so never slower than that.
            let fastest = (self.cfg.scene.wind.abs() as f64 * hillview_core::sky::WIND_CM_PER_SEC).max(1e-6);
            let by_motion = (self.min_cm_per_px as f64 / fastest).min(0.125);
            let (rain, snow, music) = if self.cross_gpu { (14.0, 10.0, 14.0) } else { (16.0, 12.0, 16.0) };
            // On battery: no extra frame rate for rain or music.
            let by_fx = if self.on_battery { f64::MAX } else { match self.fx_kind {
                1 => 1.0 / rain,
                2 => 1.0 / snow,
                _ => f64::MAX,
            }
            .min(if self.audio_busy { 1.0 / music } else { f64::MAX }) };
            // Moving ripples on the lake: a steady, modest rate (lower when presenting across GPUs).
            let water = self.cfg.display.water_fps;
            let by_water = if self.on_battery || water == 0 { f64::MAX } else { 1.0 / (if self.cross_gpu { water.min(12) } else { water }) as f64 };
            let by_fx = by_fx.min(by_water);
            let fps = if self.on_battery { self.cfg.display.battery_fps.min(self.cfg.display.fps) } else { self.cfg.display.fps };
            let interval = Duration::from_secs_f64((1.0 / fps.max(1) as f64).max(by_motion.min(by_fx)));
            self.next_frame = (self.next_frame + interval).max(now);
        }
        el.set_control_flow(ControlFlow::WaitUntil(preview_due.map_or(self.next_frame, |p| p.min(self.next_frame))));
    }
}
