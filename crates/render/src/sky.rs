//! The sky pass (P1): one instanced draw, one quad per monitor, all sampling the same
//! sky space. Shader hot reload works like in `MonitorsPass`: a broken edit keeps the
//! previous pipeline and the error is reported.

use crate::gpu::Gpu;
use crate::shaders::ShaderFile;
use hillview_core::layout::RectF;
use hillview_core::palette::Rgb;
use hillview_core::sky::{SkyFrame, SkyMonitor};
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    win: [f32; 4],
    sun: [f32; 4],
    moon: [f32; 4],
    zenith: [f32; 4],
    horizon: [f32; 4],
    glow: [f32; 4],
    sun_col: [f32; 4],
    cloud_lit: [f32; 4],
    cloud_shade: [f32; 4],
    params: [f32; 4],
    dims: [f32; 4],
    /// Front layer: kind (0 none, 1 rain, 2 snow), intensity, slant, lightning flash.
    fx: [f32; 4],
    /// Audio: low, mid, high level and the reaction strength.
    audio: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    rect: [f32; 4],
    sky: [f32; 4],
    /// x: 1 when the monitor has a lit-ground texture.
    flags: [f32; 4],
}

const MAX_MONITORS: usize = 16;
/// Dynamic-offset stride of the per-monitor rectangle in its uniform buffer.
const MON_STRIDE: usize = 256;
const MAX_CLOUDS: usize = 96;

/// One cloud sprite in the sky (centimetres).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CloudInst {
    /// Centre x, base y, width, height.
    pos: [f32; 4],
    /// Atlas rectangle u0 v0 u1 v1.
    uv: [f32; 4],
    /// Distance haze 0..1, mirrored 0/1.
    extra: [f32; 4],
}

fn hash01(n: u32) -> f32 {
    let mut h = n.wrapping_mul(0x9E37_79B1) ^ 0x85EB_CA6B;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// The clouds of a sky `width` cm wide with `cover` 0..1 of it clouded: deterministic, far ones
/// first so nearer ones draw over them.
fn plan_clouds(width: f32, cover: f32) -> Vec<CloudInst> {
    let n = (((width / 60.0) * (1.1 + 6.0 * cover.clamp(0.0, 1.0))).round() as usize).clamp(2, MAX_CLOUDS);
    let aspect = crate::cloudgen::SPRITE_H as f32 / crate::cloudgen::SPRITE_W as f32;
    let mut v: Vec<(f32, CloudInst)> = (0..n as u32)
        .map(|i| {
            let r = |k: u32| hash01(i.wrapping_mul(131).wrapping_add(k));
            let far = r(1).powf(0.8);
            // Spread them along the sky with some jitter; near ones are big, far ones small.
            let x = (i as f32 + 0.15 + 0.7 * r(2)) / n as f32 * width;
            let w = (10.0 + 28.0 * r(3).powf(1.5)) * (1.0 - 0.5 * far);
            let base = 0.1 + 1.6 * r(4) + 5.5 * far * r(5);
            let spr = (r(6) * crate::cloudgen::SPRITES as f32) as usize % crate::cloudgen::SPRITES;
            (
                far,
                CloudInst {
                    pos: [x, base, w, w * aspect],
                    uv: crate::cloudgen::uv_rect(spr),
                    extra: [far, if r(7) > 0.5 { 1.0 } else { 0.0 }, 0.0, 0.0],
                },
            )
        })
        .collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter().map(|(_, c)| c).collect()
}
/// Target width of one lattice cell of the cloud noise (cm).
const CLOUD_CELL_CM: f32 = 13.0;
/// Softness of cloud edges (density units).
const CLOUD_EDGE_SOFTNESS: f32 = 0.025;

fn rgb4(c: Rgb, w: f32) -> [f32; 4] {
    [c.r, c.g, c.b, w]
}

/// Per-monitor cloud layer, drawn at a fraction of the monitor's resolution (soft edges do not
/// need more) and redrawn only when the clouds or the light have visibly changed.
struct CloudTarget {
    size: (u32, u32),
    view: wgpu::TextureView,
}

/// Clouds are drawn at this fraction of the width and height.
const CLOUD_SCALE: f32 = 0.65;
/// How far the clouds may drift before the layer is redrawn (cm); other inputs use `CLOUD_EPS`.
const CLOUD_WIND_STEP: f32 = 0.15;
const CLOUD_EPS: f32 = 0.01;

pub struct SkyPass {
    gpu: Arc<Gpu>,
    format: wgpu::TextureFormat,
    shader: ShaderFile,
    pipeline: wgpu::RenderPipeline,
    cloud_pipeline: wgpu::RenderPipeline,
    /// Cloud sprites: atlas, its bind group (atlas, sampler, per-monitor rectangle), the empty
    /// group 1 the pipeline layout needs, and the instance list.
    sprite_bg: wgpu::BindGroup,
    empty_bg: wgpu::BindGroup,
    sprite_layout: wgpu::BindGroupLayout,
    empty_layout: wgpu::BindGroupLayout,
    mon_buf: wgpu::Buffer,
    cloud_buf: wgpu::Buffer,
    cloud_count: u32,
    /// What the instance list was made for (sky width, cover), to tell when to make it again.
    cloud_plan: Option<(u32, u32)>,
    cloud_targets: Vec<Option<CloudTarget>>,
    /// The cloud inputs of the last cloud redraw, to tell when the layer is stale.
    cloud_key: Option<Globals>,
    /// Bumped on every shader reload so the clouds are redrawn with the new code.
    cloud_force: bool,
    layout: wgpu::BindGroupLayout,
    ground_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// A transparent 1x1 stand-in for monitors without ground.
    empty: wgpu::TextureView,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    pub last_error: Option<String>,
}

impl SkyPass {
    pub fn new(gpu: Arc<Gpu>, format: wgpu::TextureFormat, shader: ShaderFile) -> Result<Self, String> {
        let layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sky globals"),
            contents: bytemuck::bytes_of(&<Globals as bytemuck::Zeroable>::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky bind group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let instances = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky instances"),
            size: (MAX_MONITORS * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ground_layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky ground"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ground sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let empty_tex = gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("no ground"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 3 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &[0; 12],
        );
        let empty = empty_tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        // The cloud atlas (made once per process, see cloudgen.rs).
        let atlas = crate::cloudgen::atlas();
        let atlas_tex = gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("cloud atlas"),
                size: wgpu::Extent3d {
                    width: crate::cloudgen::ATLAS_W as u32,
                    height: crate::cloudgen::ATLAS_H as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &atlas.rgba,
        );
        let atlas_view = atlas_tex.create_view(&Default::default());
        let sprite_layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cloud sprites"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
            ],
        });
        let empty_layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("empty"), entries: &[] });
        let empty_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("empty"), layout: &empty_layout, entries: &[] });
        let mon_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cloud monitor rects"),
            size: (MAX_MONITORS * MON_STRIDE) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sprite_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloud sprites"),
            layout: &sprite_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &mon_buf, offset: 0, size: wgpu::BufferSize::new(16) }),
                },
            ],
        });
        let cloud_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cloud instances"),
            size: (MAX_CLOUDS * 2 * std::mem::size_of::<CloudInst>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (pipeline, cloud_pipeline) = build_pipelines(&gpu, &[&layout, &ground_layout], &empty_layout, &sprite_layout, format, &shader.source())?;
        Ok(Self {
            gpu,
            format,
            shader,
            pipeline,
            cloud_pipeline,
            sprite_bg,
            empty_bg,
            sprite_layout,
            empty_layout,
            mon_buf,
            cloud_buf,
            cloud_count: 0,
            cloud_plan: None,
            cloud_targets: Vec::new(),
            cloud_key: None,
            cloud_force: true,
            layout,
            ground_layout,
            sampler,
            empty,
            globals,
            bind_group,
            instances,
            last_error: None,
        })
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.gpu.queue
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.gpu.device
    }

    /// Rebuilds the pipeline if the shader file changed; a broken shader keeps the old one.
    pub fn reload_if_changed(&mut self) -> bool {
        let Some(src) = self.shader.poll_changed() else { return false };
        match build_pipelines(&self.gpu, &[&self.layout, &self.ground_layout], &self.empty_layout, &self.sprite_layout, self.format, &src) {
            Ok((p, c)) => {
                self.pipeline = p;
                self.cloud_pipeline = c;
                self.cloud_force = true;
                self.last_error = None;
                true
            }
            Err(e) => {
                self.last_error = Some(e);
                false
            }
        }
    }

    /// Draws one quad per entry of `rects` (window pixels), each showing the matching
    /// `monitors` entry of the sky space, with that monitor's lit ground (if any) on top.
    /// `time` is real seconds (star twinkle).
    pub fn render(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        rects: &[RectF],
        monitors: &[SkyMonitor],
        frame: &SkyFrame,
        time: f32,
        ground: &[Option<&wgpu::TextureView>],
    ) {
        let n = rects.len().min(monitors.len()).min(MAX_MONITORS);
        let inst: Vec<Instance> = (0..n)
            .map(|i| Instance {
                rect: [rects[i].x, rects[i].y, rects[i].w, rects[i].h],
                sky: [monitors[i].x0, monitors[i].y_top, monitors[i].w, monitors[i].h],
                flags: [if ground.get(i).is_some_and(|g| g.is_some()) { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            })
            .collect();
        // Cloud layer: (re)create targets on size changes, redraw when stale.
        self.cloud_targets.resize_with(n, || None);
        let mut resized = false;
        for i in 0..n {
            let want = (((rects[i].w * CLOUD_SCALE).round() as u32).max(16), ((rects[i].h * CLOUD_SCALE).round() as u32).max(16));
            if self.cloud_targets[i].as_ref().is_none_or(|t| t.size != want) {
                self.cloud_targets[i] = Some(self.new_cloud_target(want));
                resized = true;
            }
        }
        let cells = (frame.width / CLOUD_CELL_CM).round().max(3.0);
        let globals = Globals {
            win: [size.0 as f32, size.1 as f32, time, frame.deg_per_cm_v],
            sun: [frame.sun.x, frame.sun.y, frame.sun.visible, frame.bloom],
            moon: [frame.moon.x, frame.moon.y, frame.moon.visible, frame.moon_phase],
            zenith: rgb4(frame.zenith, 0.0),
            horizon: rgb4(frame.horizon, frame.sun_rays),
            glow: rgb4(frame.glow, frame.glow_strength),
            sun_col: rgb4(frame.sun_color, 0.0),
            cloud_lit: rgb4(frame.cloud_lit, 0.0),
            cloud_shade: rgb4(frame.cloud_shade, 0.0),
            params: [frame.star_alpha, frame.night, frame.cloud_cover, frame.wind_offset],
            dims: [frame.width, cells, CLOUD_EDGE_SOFTNESS, 0.0],
            fx: [frame.fx.kind as f32, frame.fx.intensity, frame.fx.slant, frame.fx.flash],
            audio: frame.audio,
        };
        let q = &self.gpu.queue;
        q.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        if !inst.is_empty() {
            q.write_buffer(&self.instances, 0, bytemuck::cast_slice(&inst));
        }
        for (i, it) in inst.iter().enumerate() {
            q.write_buffer(&self.mon_buf, (i * MON_STRIDE) as u64, bytemuck::bytes_of(&it.sky));
        }
        let plan_key = (frame.width.to_bits(), frame.cloud_cover.to_bits());
        if self.cloud_plan != Some(plan_key) {
            let clouds = plan_clouds(frame.width, frame.cloud_cover);
            // Every cloud twice in a row (the shader draws the second copy one sky-width over).
            let doubled: Vec<CloudInst> = clouds.iter().flat_map(|c| [*c, *c]).collect();
            q.write_buffer(&self.cloud_buf, 0, bytemuck::cast_slice(&doubled));
            self.cloud_count = clouds.len() as u32;
            self.cloud_plan = Some(plan_key);
            self.cloud_force = true;
        }
        if n > 0 && (resized || self.cloud_force || self.cloud_stale(&globals)) {
            self.draw_clouds(n);
            self.cloud_key = Some(globals);
            self.cloud_force = false;
        }
        // The layer is only redrawn every few pixels of drift; the rest is a sub-pixel scroll of it.
        let mut globals = globals;
        if let Some(k) = &self.cloud_key {
            globals.dims[3] = globals.params[3] - k.params[3];
            q.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        }
        let bind_groups: Vec<wgpu::BindGroup> = (0..n)
            .map(|i| {
                let v = ground.get(i).copied().flatten().unwrap_or(&self.empty);
                let c = &self.cloud_targets[i].as_ref().expect("cloud target").view;
                self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sky ground bind group"),
                    layout: &self.ground_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(v) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(c) },
                    ],
                })
            })
            .collect();
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("sky") });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sky"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(crate::monitors::CLEAR),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if n > 0 {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, self.instances.slice(..));
                for (i, bg) in bind_groups.iter().enumerate() {
                    pass.set_bind_group(1, bg, &[]);
                    pass.draw(0..6, i as u32..i as u32 + 1);
                }
            }
        }
        q.submit(Some(enc.finish()));
    }
}

impl SkyPass {
    fn new_cloud_target(&self, size: (u32, u32)) -> CloudTarget {
        let tex = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("clouds"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        CloudTarget { size, view: tex.create_view(&Default::default()) }
    }

    /// True when anything the cloud layer depends on moved visibly since it was last drawn.
    /// Everything except `win` (window size and star time) and the unused slots matters.
    fn cloud_stale(&self, g: &Globals) -> bool {
        let Some(k) = &self.cloud_key else { return true };
        let (a, b) = (bytemuck::cast_slice::<_, f32>(std::slice::from_ref(g)), bytemuck::cast_slice::<_, f32>(std::slice::from_ref(k)));
        // `win` is the first vec4 (size, time, degrees per cm): only the last of those matters.
        let wind_slot = 4 * 9 + 3; // params.w
        let shift_slot = 4 * 10 + 3; // dims.w: scroll since the last redraw, set per frame
        a.iter().zip(b).enumerate().any(|(i, (x, y))| match i {
            0..=2 => false,
            _ if i == shift_slot || i == 4 * 4 + 3 || i >= 4 * 11 => false, // (fx and audio are not in the cloud layer) // shift, and god rays (not in the cloud layer)
            _ if i == wind_slot => (x - y).abs() >= CLOUD_WIND_STEP,
            _ => (x - y).abs() > CLOUD_EPS,
        })
    }

    /// Redraws every monitor's cloud layer.
    fn draw_clouds(&self, n: usize) {
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("clouds") });
        for i in 0..n {
            let Some(t) = &self.cloud_targets[i] else { continue };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clouds"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            if self.cloud_count > 0 {
                pass.set_pipeline(&self.cloud_pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, &self.empty_bg, &[]);
                pass.set_bind_group(2, &self.sprite_bg, &[(i * MON_STRIDE) as u32]);
                pass.set_vertex_buffer(0, self.cloud_buf.slice(..));
                // Two copies of every cloud (see vs_sprite): instance 2k and 2k+1 share data k.
                pass.draw(0..6, 0..self.cloud_count * 2);
            }
        }
        self.gpu.queue.submit(Some(enc.finish()));
    }
}

fn build_pipelines(
    gpu: &Gpu,
    layouts: &[&wgpu::BindGroupLayout],
    empty: &wgpu::BindGroupLayout,
    sprites: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    wgsl: &str,
) -> Result<(wgpu::RenderPipeline, wgpu::RenderPipeline), String> {
    let main = build_pipeline(gpu, layouts, format, wgsl, "vs", "fs", "sky", None)?;
    // The cloud pass: globals, nothing in group 1, and the sprite atlas with the monitor's rectangle.
    let premultiplied = wgpu::BlendState {
        color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
        alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
    };
    let clouds = build_pipeline(
        gpu,
        &[layouts[0], empty, sprites],
        wgpu::TextureFormat::Rgba16Float,
        wgsl,
        "vs_sprite",
        "fs_sprite",
        "clouds",
        Some(premultiplied),
    )?;
    Ok((main, clouds))
}

fn build_pipeline(
    gpu: &Gpu,
    layouts: &[&wgpu::BindGroupLayout],
    format: wgpu::TextureFormat,
    wgsl: &str,
    vs: &str,
    fs: &str,
    label: &str,
    blend: Option<wgpu::BlendState>,
) -> Result<wgpu::RenderPipeline, String> {
    let device = &gpu.device;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sky.wgsl"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sky"),
        bind_group_layouts: &layouts.iter().map(|l| Some(*l)).collect::<Vec<_>>(),
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    match pollster::block_on(scope.pop()) {
        Some(e) => Err(e.to_string()),
        None => Ok(pipeline),
    }
}
