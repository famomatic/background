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
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    rect: [f32; 4],
    sky: [f32; 4],
}

const MAX_MONITORS: usize = 16;
/// Target width of one lattice cell of the cloud noise (cm).
const CLOUD_CELL_CM: f32 = 34.0;
/// Softness of cloud edges (density units).
const CLOUD_EDGE_SOFTNESS: f32 = 0.06;

fn rgb4(c: Rgb, w: f32) -> [f32; 4] {
    [c.r, c.g, c.b, w]
}

pub struct SkyPass {
    gpu: Arc<Gpu>,
    format: wgpu::TextureFormat,
    shader: ShaderFile,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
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
        let pipeline = build_pipeline(&gpu, &layout, format, &shader.source())?;
        Ok(Self { gpu, format, shader, pipeline, layout, globals, bind_group, instances, last_error: None })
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
        match build_pipeline(&self.gpu, &self.layout, self.format, &src) {
            Ok(p) => {
                self.pipeline = p;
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
    /// `monitors` entry of the sky space. `time` is real seconds (star twinkle).
    pub fn render(
        &self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        rects: &[RectF],
        monitors: &[SkyMonitor],
        frame: &SkyFrame,
        time: f32,
    ) {
        let n = rects.len().min(monitors.len()).min(MAX_MONITORS);
        let inst: Vec<Instance> = (0..n)
            .map(|i| Instance {
                rect: [rects[i].x, rects[i].y, rects[i].w, rects[i].h],
                sky: [monitors[i].x0, monitors[i].y_top, monitors[i].w, monitors[i].h],
            })
            .collect();
        let cells = (frame.width / CLOUD_CELL_CM).round().max(3.0);
        let globals = Globals {
            win: [size.0 as f32, size.1 as f32, time, frame.deg_per_cm_v],
            sun: [frame.sun.x, frame.sun.y, frame.sun.visible, 0.0],
            moon: [frame.moon.x, frame.moon.y, frame.moon.visible, frame.moon_phase],
            zenith: rgb4(frame.zenith, 0.0),
            horizon: rgb4(frame.horizon, 0.0),
            glow: rgb4(frame.glow, frame.glow_strength),
            sun_col: rgb4(frame.sun_color, 0.0),
            cloud_lit: rgb4(frame.cloud_lit, 0.0),
            cloud_shade: rgb4(frame.cloud_shade, 0.0),
            params: [frame.star_alpha, frame.night, frame.cloud_cover, frame.wind_offset],
            dims: [frame.width, cells, CLOUD_EDGE_SOFTNESS, 0.0],
        };
        let q = &self.gpu.queue;
        q.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        if !inst.is_empty() {
            q.write_buffer(&self.instances, 0, bytemuck::cast_slice(&inst));
        }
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
                pass.draw(0..6, 0..n as u32);
            }
        }
        q.submit(Some(enc.finish()));
    }
}

fn build_pipeline(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    wgsl: &str,
) -> Result<wgpu::RenderPipeline, String> {
    let device = &gpu.device;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sky.wgsl"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("sky"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sky"),
        layout: Some(&pl),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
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
