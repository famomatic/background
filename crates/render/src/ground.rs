//! Ground bake + lighting (PLAN §4.1, §4.2).
//!
//! Per monitor: the worldgen triangles are rasterised once into a G-buffer (material, depth,
//! normal, emissive). A lighting pass turns the G-buffer into `lit` (rgba, alpha 0 = sky) and
//! only re-runs when the sun has moved a little, so a frame costs one textured quad.

use crate::gpu::Gpu;
use crate::shaders::ShaderFile;
use hillview_core::palette::Rgb;
use hillview_core::sky::GroundLight;
use hillview_worldgen::{GroundScene, Vertex};
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub const LIT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const MATERIAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Uint;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const EMISSIVE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

/// What to draw on one monitor: its pixel size and, if the horizon is on it, the scene.
/// `rev` changes whenever `scene` does, so the bake is redone only then.
#[derive(Clone)]
pub struct GroundDesc {
    pub size: (u32, u32),
    pub rev: u64,
    pub scene: Option<Arc<GroundScene>>,
    /// The part of the scene this monitor shows, as x fractions of the whole picture (a panorama
    /// bakes the same wide scene on every monitor, each its own slice). `[0, 1]` = all of it.
    pub slice: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LightUniform {
    dir: [f32; 4],
    key: [f32; 4],
    ambient: [f32; 4],
    haze: [f32; 4],
    sky: [f32; 4],
    misc: [f32; 4],
    /// x: wet surfaces, y: snow cover.
    wx: [f32; 4],
}

fn c4(c: Rgb, w: f32) -> [f32; 4] {
    [c.r, c.g, c.b, w]
}

struct Target {
    size: (u32, u32),
    rev: u64,
    slice: [f32; 2],
    /// UV y of the lake shore (the reflection axis), 0 = none.
    lake_top: f32,
    /// The whole `lit` texture (2D array): layer 0 mip 0 is the lit ground, layer 0 mip 1 the window
    /// glow (half size), layer 1 the light of the lit windows and lamps (premultiplied, alpha = a
    /// per-window id) that the sky pass adds, so it can modulate them every frame, layer 2 what the
    /// surface is (r = flat ground that rain splashes on, g = depth).
    lit_view: wgpu::TextureView,
    lit_mip0: wgpu::TextureView,
    emis_mip0: wgpu::TextureView,
    info_mip0: wgpu::TextureView,
    glow_mip: wgpu::TextureView,
    light_bg: wgpu::BindGroup,
    light_buf: wgpu::Buffer,
    last: Option<GroundLight>,
    dirty: bool,
}

pub struct GroundPass {
    gpu: Arc<Gpu>,
    bake_shader: ShaderFile,
    light_shader: ShaderFile,
    bake_pipeline: wgpu::RenderPipeline,
    bake_layout: wgpu::BindGroupLayout,
    light_pipeline: wgpu::RenderPipeline,
    glow_pipeline: wgpu::RenderPipeline,
    light_layout: wgpu::BindGroupLayout,
    targets: Vec<Option<Target>>,
    pub last_error: Option<String>,
}

fn tex(gpu: &Gpu, label: &str, size: (u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    tex_mips(gpu, label, size, format, usage, 1)
}

fn tex_mips(gpu: &Gpu, label: &str, size: (u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages, mips: u32) -> wgpu::Texture {
    tex_layers(gpu, label, size, format, usage, mips, 1)
}

fn tex_layers(gpu: &Gpu, label: &str, size: (u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages, mips: u32, layers: u32) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: layers },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

impl GroundPass {
    pub fn new(gpu: Arc<Gpu>, bake_shader: ShaderFile, light_shader: ShaderFile) -> Result<Self, String> {
        let float_tex = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let light_layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ground light"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                float_tex(1),
                float_tex(2),
                float_tex(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let bake_layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ground bake"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let bake_pipeline = build_bake(&gpu, &bake_layout, &bake_shader.source())?;
        let light_pipeline = build_light(&gpu, &light_layout, &light_shader.source(), "fs")?;
        let glow_pipeline = build_light(&gpu, &light_layout, &light_shader.source(), "fs_glow")?;
        Ok(Self { gpu, bake_shader, light_shader, bake_pipeline, bake_layout, light_pipeline, glow_pipeline, light_layout, targets: Vec::new(), last_error: None })
    }

    /// Rebuilds a pipeline when its shader file changed; a broken edit keeps the old one.
    /// Returns `true` when something was replaced (everything is then re-baked and re-lit).
    pub fn reload_if_changed(&mut self) -> bool {
        let mut changed = false;
        if let Some(src) = self.bake_shader.poll_changed() {
            match build_bake(&self.gpu, &self.bake_layout, &src) {
                Ok(p) => {
                    self.bake_pipeline = p;
                    self.last_error = None;
                    changed = true;
                }
                Err(e) => self.last_error = Some(e),
            }
        }
        if let Some(src) = self.light_shader.poll_changed() {
            let src = src;
            match build_light(&self.gpu, &self.light_layout, &src, "fs")
                .and_then(|p| build_light(&self.gpu, &self.light_layout, &src, "fs_glow").map(|g| (p, g)))
            {
                Ok((p, g)) => {
                    self.light_pipeline = p;
                    self.glow_pipeline = g;
                    self.last_error = None;
                    changed = true;
                }
                Err(e) => self.last_error = Some(e),
            }
        }
        if changed {
            for t in self.targets.iter_mut().flatten() {
                t.rev = u64::MAX; // forces a re-bake on the next sync
            }
        }
        changed
    }

    /// Brings the per-monitor targets in line with `descs`: new size or revision = re-bake.
    pub fn sync(&mut self, descs: &[GroundDesc]) {
        self.targets.resize_with(descs.len(), || None);
        for (i, d) in descs.iter().enumerate() {
            let Some(scene) = &d.scene else {
                self.targets[i] = None;
                continue;
            };
            let up_to_date = self.targets[i].as_ref().is_some_and(|t| t.size == d.size && t.rev == d.rev && t.slice == d.slice);
            if !up_to_date {
                self.targets[i] = Some(self.bake(d.size, d.rev, d.slice, scene));
            }
        }
    }

    pub fn lit_view(&self, i: usize) -> Option<&wgpu::TextureView> {
        self.targets.get(i)?.as_ref().map(|t| &t.lit_view)
    }

    /// Runs the lighting pass for monitor `i` if the light changed noticeably (about 0.1 degrees
    /// of sun movement, or a visible colour change) or the target was just baked.
    pub fn light(&mut self, i: usize, l: &GroundLight) {
        let Some(Some(t)) = self.targets.get_mut(i) else { return };
        let same = t.last.is_some_and(|p| {
            let dot = p.sun_dir[0] * l.sun_dir[0] + p.sun_dir[1] * l.sun_dir[1] + p.sun_dir[2] * l.sun_dir[2];
            let dc = |a: Rgb, b: Rgb| (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs());
            dot > 0.999_998 && dc(p.key, l.key) < 0.004 && dc(p.ambient, l.ambient) < 0.004 && dc(p.haze, l.haze) < 0.004 && (p.fog - l.fog).abs() < 0.01 && (p.windows - l.windows).abs() < 0.01 && (p.wet - l.wet).abs() < 0.02 && (p.snow - l.snow).abs() < 0.02
        });
        if same && !t.dirty {
            return;
        }
        let u = LightUniform {
            dir: [l.sun_dir[0], l.sun_dir[1], l.sun_dir[2], l.night],
            key: c4(l.key, 0.0),
            ambient: c4(l.ambient, 0.0),
            haze: c4(l.haze, 0.0),
            sky: c4(l.sky, 0.0),
            misc: [0.55 * (1.0 - 0.6 * l.fog), 0.85 + 0.15 * l.fog, l.fog, l.windows],
            wx: [l.wet, l.snow, t.lake_top, 0.0],
        };
        self.gpu.queue.write_buffer(&t.light_buf, 0, bytemuck::bytes_of(&u));
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ground light") });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ground light"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &t.lit_mip0,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &t.emis_mip0,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &t.info_mip0,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    }),
                ],
                ..Default::default()
            });
            pass.set_pipeline(&self.light_pipeline);
            pass.set_bind_group(0, &t.light_bg, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            // Window glow at half size, into mip 1 (nothing to do while no window is lit).
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ground glow"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.glow_mip,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            if l.windows > 0.01 {
                pass.set_pipeline(&self.glow_pipeline);
                pass.set_bind_group(0, &t.light_bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.gpu.queue.submit(Some(enc.finish()));
        t.last = Some(*l);
        t.dirty = false;
    }

    fn bake(&self, size: (u32, u32), rev: u64, slice: [f32; 2], scene: &GroundScene) -> Target {
        let gpu = &self.gpu;
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let mat = tex(gpu, "g material", size, MATERIAL_FORMAT, rt);
        let depth = tex(gpu, "g depth", size, DEPTH_FORMAT, rt);
        let normal = tex(gpu, "g normal", size, NORMAL_FORMAT, rt);
        let emis = tex(gpu, "g emissive", size, EMISSIVE_FORMAT, rt);
        let lit = tex_layers(gpu, "lit ground", size, LIT_FORMAT, rt, 2, 3);
        let views: Vec<wgpu::TextureView> = [&mat, &depth, &normal, &emis].iter().map(|t| t.create_view(&Default::default())).collect();
        let lit_view = lit.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let one = |mip: u32, layer: u32| {
            lit.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_mip_level: mip,
                mip_level_count: Some(1),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        let (lit_mip0, emis_mip0, info_mip0, glow_mip) = (one(0, 0), one(0, 1), one(0, 2), one(1, 0));

        let vbuf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ground vertices"),
            contents: bytemuck::cast_slice(&scene.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let span = (slice[1] - slice[0]).max(1e-4);
        let slice_buf = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ground bake slice"),
            contents: bytemuck::cast_slice(&[slice[0], 1.0 / span, 0.0f32, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let slice_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground bake slice"),
            layout: &self.bake_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: slice_buf.as_entire_binding() }],
        });
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ground bake") });
        {
            fn att(view: &wgpu::TextureView, c: wgpu::Color) -> Option<wgpu::RenderPassColorAttachment<'_>> {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(c), store: wgpu::StoreOp::Store },
                })
            }
            let zero = wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
            let flat = wgpu::Color { r: 0.5, g: 0.5, b: 0.0, a: 0.0 };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ground bake"),
                color_attachments: &[att(&views[0], zero), att(&views[1], zero), att(&views[2], flat), att(&views[3], zero)],
                ..Default::default()
            });
            pass.set_pipeline(&self.bake_pipeline);
            pass.set_bind_group(0, &slice_bg, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.draw(0..scene.vertices.len() as u32, 0..1);
        }
        gpu.queue.submit(Some(enc.finish()));

        let light_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ground light uniform"),
            size: std::mem::size_of::<LightUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let light_bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground light bind group"),
            layout: &self.light_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&views[0]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&views[1]) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[2]) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&views[3]) },
                wgpu::BindGroupEntry { binding: 4, resource: light_buf.as_entire_binding() },
            ],
        });
        // The G-buffer textures live on inside the bind group.
        Target { size, rev, slice, lake_top: scene.lake_top, lit_view, lit_mip0, emis_mip0, info_mip0, glow_mip, light_bg, light_buf, last: None, dirty: true }
    }
}

fn build_bake(gpu: &Gpu, bind_layout: &wgpu::BindGroupLayout, wgsl: &str) -> Result<wgpu::RenderPipeline, String> {
    let device = &gpu.device;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ground_bake.wgsl"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ground bake"),
        bind_group_layouts: &[Some(bind_layout)],
        immediate_size: 0,
    });
    let target = |format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ground bake"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32, 4 => Uint32, 5 => Float32x4
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[target(MATERIAL_FORMAT), target(DEPTH_FORMAT), target(NORMAL_FORMAT), target(EMISSIVE_FORMAT)],
        }),
        // Triangles come from the generator with mixed winding: draw both sides.
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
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

fn build_light(gpu: &Gpu, layout: &wgpu::BindGroupLayout, wgsl: &str, entry: &str) -> Result<wgpu::RenderPipeline, String> {
    let device = &gpu.device;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ground_light.wgsl"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let one = [Some(LIT_FORMAT.into())];
    let two = [Some(LIT_FORMAT.into()), Some(LIT_FORMAT.into()), Some(LIT_FORMAT.into())];
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ground light"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ground light"),
        layout: Some(&pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: if entry == "fs" { &two[..] } else { &one[..] },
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
