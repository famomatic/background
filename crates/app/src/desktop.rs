//! P0 spike: one wgpu window per monitor, parented to the desktop layer.
//! Draws the sky; each window shows its own monitor's part of the shared sky space.

use crate::{cli::Args, common};
use hillview_platform::win::embed;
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

struct Mon {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pass: common::Renderer,
}

struct App {
    args: Args,
    cfg: Config,
    /// 0 none, 1 rain, 2 snow: falling things need a steadier frame rate.
    fx_kind: u8,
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
    let mut app = App { args, cfg, fx_kind: 0, cross_gpu: false, audio, audio_busy: false, weather, min_cm_per_px: f32::MAX, time, space: None, mons: Vec::new(), started: Instant::now(), next_frame: Instant::now() };
    let r = event_loop.run_app(&mut app).map_err(|e| e.to_string());
    app.mons.clear();
    embed::refresh_wallpaper();
    r
}

impl App {
    fn setup(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let parent = embed::find_desktop_parent()?;
        eprintln!("desktop layer: {:?} ({:?})", parent.hwnd.0, parent.structure);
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
            let size = window.inner_size();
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
            let pass = common::Renderer::new(gpu, config.format, self.args.shader_dir.as_deref())?;
            self.mons.push(Mon { window, surface, config, pass });
        }
        self.space = Some(common::sky_space(&self.cfg, &cm));
        Ok(())
    }

    fn draw(&mut self) {
        let Some(space) = &self.space else { return };
        let real = self.started.elapsed().as_secs_f64();
        let t = real as f32;
        let mut frame = SkyFrame::compute(space, &self.cfg, self.time.now(), real);
        frame.apply_weather(&self.weather.current(self.time.is_real_time()), real, self.cfg.scene.view_azimuth);
        self.fx_kind = frame.fx.kind;
        frame.apply_audio(&self.audio.levels(real), &self.cfg.audio);
        self.audio_busy = frame.audio[3] > 0.0 && frame.audio[..3].iter().any(|l| *l > 0.03);
        for (i, m) in self.mons.iter_mut().enumerate() {
            let (w, h) = (m.config.width, m.config.height);
            let tex = match m.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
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
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.mons.is_empty() {
            return;
        }
        if let Err(e) = self.setup(el) {
            eprintln!("error: {e}");
            el.exit();
            return;
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => self.draw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let secs = self.args.seconds.unwrap_or(20);
        if secs > 0 && self.started.elapsed() >= Duration::from_secs(secs as u64) {
            el.exit();
            return;
        }
        // Redraw at the configured rate, not as fast as the display refreshes (a wallpaper must stay cheap).
        let now = Instant::now();
        if now >= self.next_frame {
            for m in &self.mons {
                m.window.request_redraw();
            }
            // Clouds are the fastest thing on screen: draw (and present, which is the costly part
            // across GPUs) only when they have moved about one screen pixel; stars twinkle at
            // >= 8 fps, so never slower than that.
            let fastest = (self.cfg.scene.wind.abs() as f64 * hillview_core::sky::WIND_CM_PER_SEC).max(1e-6);
            let by_motion = (self.min_cm_per_px as f64 / fastest).min(0.125);
            let (rain, snow, music) = if self.cross_gpu { (14.0, 10.0, 14.0) } else { (24.0, 15.0, 20.0) };
            let by_fx = match self.fx_kind {
                1 => 1.0 / rain,
                2 => 1.0 / snow,
                _ => f64::MAX,
            }
            .min(if self.audio_busy { 1.0 / music } else { f64::MAX });
            let interval = Duration::from_secs_f64((1.0 / self.cfg.display.fps.max(1) as f64).max(by_motion.min(by_fx)));
            self.next_frame = (self.next_frame + interval).max(now);
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}
