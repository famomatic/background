//! P0 spike: one wgpu window per monitor, parented to the desktop layer.
//! Draws the same flat colours as the preview so the result is easy to judge.

use crate::{cli::Args, common};
use hillview_platform::win::embed;
use hillview_render::{Gpu, MonitorsPass};
use hillview_core::layout::RectF;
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

const COLORS: [[f32; 3]; 4] = [[0.84, 0.34, 0.33], [0.30, 0.60, 0.85], [0.48, 0.75, 0.27], [0.90, 0.72, 0.19]];

struct Mon {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pass: MonitorsPass,
    color: [f32; 3],
}

struct App {
    args: Args,
    mons: Vec<Mon>,
    started: Instant,
}

pub fn run(args: Args) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    let mut app = App { args, mons: Vec::new(), started: Instant::now() };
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
                    let g = Gpu::with_instance(instance.clone(), Some(&surface))?;
                    eprintln!("GPU: {}", g.describe());
                    gpu = Some(g.clone());
                    g
                }
            };
            let size = window.inner_size();
            let mut config = surface
                .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
                .ok_or("surface not supported")?;
            let caps = surface.get_capabilities(&gpu.adapter);
            if let Some(f) = caps.formats.iter().copied().find(|f| !f.has_srgb_suffix()) {
                config.format = f;
            }
            eprintln!(
                "monitor {i}: rect {:?}, window {}x{}, format {:?}, alpha {:?}",
                rect, size.width, size.height, config.format, config.alpha_mode
            );
            surface.configure(&gpu.device, &config);
            let pass = MonitorsPass::new(gpu, config.format, common::shader_file(self.args.shader_dir.as_deref()))?;
            self.mons.push(Mon { window, surface, config, pass, color: COLORS[i % COLORS.len()] });
        }
        Ok(())
    }

    fn draw(&mut self) {
        let t = self.started.elapsed().as_secs_f32();
        for m in &mut self.mons {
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
            // Pulse the brightness a little so a frozen frame is distinguishable from a live one.
            let k = 0.85 + 0.15 * (t * 2.0).sin();
            let c = [m.color[0] * k, m.color[1] * k, m.color[2] * k];
            m.pass.render(&view, (w, h), &[RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 }], &[c], t);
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
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(33)));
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
        for m in &self.mons {
            m.window.request_redraw();
        }
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(33)));
    }
}
