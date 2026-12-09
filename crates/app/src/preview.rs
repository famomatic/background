//! The preview window: virtual monitors laid out inside an ordinary window.

use crate::{cli::Args, common};
use hillview_core::{config::Config, layout::Layout, time::TimeSource};
use hillview_core::sky::SkyFrame;
use hillview_render::Gpu;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Window, WindowId},
};

/// Speeds `[` and `]` step through.
const SCALES: [f64; 9] = [0.0, 1.0, 10.0, 60.0, 600.0, 3600.0, 21600.0, 86400.0, 604800.0];

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pass: common::Renderer,
}

struct App {
    args: Args,
    cfg: Config,
    weather: crate::live::WeatherSource,
    audio: crate::audio::Source,
    notes: Vec<String>,
    cfg_path: Option<PathBuf>,
    cfg_seen: Option<SystemTime>,
    layout: Layout,
    layout_seen: Option<SystemTime>,
    time: TimeSource,
    gfx: Option<Gfx>,
    started: Instant,
    last_poll: Instant,
    last_title: String,
    next_frame: Instant,
}

pub fn run(args: Args) -> Result<(), String> {
    let cfg_path = args.config.clone().or_else(common::default_config_path);
    let (cfg, notes) = common::load_config(cfg_path.as_deref());
    let layout = common::load_layout(args.layout.as_deref())?;
    let mut cfg = cfg;
    let audio = crate::audio::Source::new(&cfg, args.audio.as_deref())?;
    let (weather, wnotes) = crate::live::setup(&mut cfg, args.weather.as_deref(), true);
    let mut notes = notes;
    notes.extend(wnotes);
    let time = common::time_source_at(&mut cfg, args.at.as_deref())?;
    let mut app = App {
        weather,
        audio,
        cfg_seen: cfg_path.as_deref().and_then(common::mtime),
        layout_seen: args.layout.as_deref().and_then(common::mtime),
        args,
        cfg,
        notes,
        cfg_path,
        layout,
        time,
        gfx: None,
        started: Instant::now(),
        last_poll: Instant::now(),
        last_title: String::new(),
        next_frame: Instant::now(),
    };
    for n in &app.notes {
        eprintln!("config: {n}");
    }
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    event_loop.run_app(&mut app).map_err(|e| e.to_string())
}

impl App {
    fn frame_interval(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.cfg.display.fps.max(1) as f64)
    }

    /// Picks up edits of the config, the layout and the shader.
    fn poll_files(&mut self) {
        if self.last_poll.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_poll = Instant::now();
        if let Some(p) = self.cfg_path.clone() {
            let m = common::mtime(&p);
            if m != self.cfg_seen {
                self.cfg_seen = m;
                let (mut cfg, mut notes) = common::load_config(Some(&p));
                let (weather, wnotes) = crate::live::setup(&mut cfg, self.args.weather.as_deref(), true);
                self.weather = weather;
                notes.extend(wnotes);
                for n in &notes {
                    eprintln!("config: {n}");
                }
                self.notes = notes;
                // Keep the running virtual time; only the settings change.
                self.time.set_zone(cfg.zone());
                if (cfg.time.scale - self.cfg.time.scale).abs() > f64::EPSILON {
                    self.time.set_scale(cfg.time.scale);
                }
                self.cfg = cfg;
                eprintln!("config reloaded");
            }
        }
        if let Some(p) = self.args.layout.clone() {
            let m = common::mtime(&p);
            if m != self.layout_seen {
                self.layout_seen = m;
                match Layout::load(&p) {
                    Ok(l) => {
                        self.layout = l;
                        eprintln!("layout reloaded");
                    }
                    Err(e) => eprintln!("layout: {e} (keeping the previous one)"),
                }
            }
        }
        if let Some(g) = &mut self.gfx {
            let (changed, errors) = g.pass.reload_if_changed();
            if changed {
                eprintln!("shader reloaded");
            }
            for e in errors {
                eprintln!("shader error (previous shader kept):\n{e}");
            }
        }
    }

    fn step_scale(&mut self, up: bool) {
        let cur = self.time.scale();
        let next = if up {
            SCALES.iter().copied().find(|&s| s > cur).unwrap_or(*SCALES.last().unwrap())
        } else {
            SCALES.iter().rev().copied().find(|&s| s < cur).unwrap_or(0.0)
        };
        self.time.set_scale(next);
    }

    fn title(&self) -> String {
        let t = self.time.now_local().format("%Y-%m-%d %H:%M:%S %:z");
        let mode = if self.time.is_real_time() { "real time".to_string() } else { format!("x{}", self.time.scale()) };
        let warn = if self.notes.is_empty() { "" } else { "  [config warnings: see terminal]" };
        format!("Hillview preview — {} — {t} ({mode}){warn}", self.layout.name)
    }

    fn draw(&mut self) {
        let title = self.title();
        let Some(g) = &mut self.gfx else { return };
        if title != self.last_title {
            g.window.set_title(&title);
            self.last_title = title;
        }
        let (w, h) = (g.config.width, g.config.height);
        if w == 0 || h == 0 {
            return;
        }
        let tex = match g.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                g.surface.configure(&g.pass_device(), &g.config);
                return;
            }
            _ => return, // timeout, occluded, validation: try again next frame
        };
        let view = tex.texture.create_view(&Default::default());
        let rects = self.layout.fit_to_window(w, h, 20.0);
        let space = common::sky_space(&self.cfg, &common::layout_monitors(&self.layout));
        let real = self.started.elapsed().as_secs_f64();
        let mut frame = SkyFrame::compute(&space, &self.cfg, self.time.now(), real);
        frame.apply_weather(&self.weather.current(self.time.is_real_time()), real, self.cfg.scene.view_azimuth);
        frame.apply_audio(&self.audio.levels(real), &self.cfg.audio);
        g.pass.draw(&view, (w, h), &rects, &space.monitors, 0, &self.cfg, &frame, real as f32);
        g.window.pre_present_notify();
        g.pass.queue().present(tex);
    }
}

impl Gfx {
    fn pass_device(&self) -> wgpu::Device {
        self.pass.device().clone()
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let size = self.args.size.unwrap_or((1600, 600));
        let attrs = Window::default_attributes()
            .with_title("Hillview preview")
            .with_inner_size(winit::dpi::PhysicalSize::new(size.0, size.1));
        let window = match el.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("error: cannot create window: {e}");
                el.exit();
                return;
            }
        };
        let instance = wgpu::Instance::default();
        let surface = match instance.create_surface(window.clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: cannot create surface: {e}");
                el.exit();
                return;
            }
        };
        let gpu: Arc<Gpu> = match Gpu::with_instance(instance, Some(&surface)) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("error: {e}");
                el.exit();
                return;
            }
        };
        eprintln!("GPU: {}", gpu.describe());
        let inner = window.inner_size();
        let mut config = surface
            .get_default_config(&gpu.adapter, inner.width.max(1), inner.height.max(1))
            .expect("surface is supported by the adapter");
        // Colours are authored in sRGB and written as-is: use a non-sRGB format.
        let caps = surface.get_capabilities(&gpu.adapter);
        if let Some(f) = caps.formats.iter().copied().find(|f| !f.has_srgb_suffix()) {
            config.format = f;
        }
        surface.configure(&gpu.device, &config);
        let pass = match common::Renderer::new(gpu, config.format, self.args.shader_dir.as_deref()) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("error: shader: {e}");
                el.exit();
                return;
            }
        };
        self.gfx = Some(Gfx { window, surface, config, pass });
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + self.frame_interval()));
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => {
                if let Some(g) = &mut self.gfx {
                    g.config.width = s.width.max(1);
                    g.config.height = s.height.max(1);
                    g.surface.configure(&g.pass_device(), &g.config);
                    g.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && !event.repeat => {
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::Escape) => el.exit(),
                    Key::Named(NamedKey::Home) => self.time.follow_system(),
                    Key::Character("]") => self.step_scale(true),
                    Key::Character("[") => self.step_scale(false),
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => self.draw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.poll_files();
        // Redraw at the configured rate, not as fast as the display refreshes.
        let now = Instant::now();
        if now >= self.next_frame {
            if let Some(g) = &self.gfx {
                g.window.request_redraw();
            }
            self.next_frame = (self.next_frame + self.frame_interval()).max(now);
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}
