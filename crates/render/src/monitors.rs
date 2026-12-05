//! The P0 test pattern: one flat rectangle per virtual monitor, drawn with a
//! single instanced call. Doubles as the template for the real passes:
//! shader hot reload keeps the previous pipeline if the new source is broken.

use crate::gpu::Gpu;
use crate::shaders::ShaderFile;
use hillview_core::layout::RectF;
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    window: [f32; 2],
    time: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    rect: [f32; 4],
    color: [f32; 4],
}

const MAX_MONITORS: usize = 16;
pub const CLEAR: wgpu::Color = wgpu::Color { r: 0.06, g: 0.06, b: 0.07, a: 1.0 };

pub struct MonitorsPass {
    gpu: Arc<Gpu>,
    format: wgpu::TextureFormat,
    shader: ShaderFile,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    /// The last shader error, shown to the user until the next good reload.
    pub last_error: Option<String>,
}

impl MonitorsPass {
    pub fn new(gpu: Arc<Gpu>, format: wgpu::TextureFormat, shader: ShaderFile) -> Result<Self, String> {
        let layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("monitors globals"),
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
            label: Some("globals"),
            contents: bytemuck::bytes_of(&Globals { window: [1.0, 1.0], time: 0.0, _pad: 0.0 }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("monitors bind group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let instances = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("monitor instances"),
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

    /// Rebuilds the pipeline if the shader file changed. A broken shader keeps
    /// the old pipeline running and is reported in `last_error`.
    /// Returns `true` when a new pipeline is active.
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

    /// Draws `rects` (window pixels) in `colors` into `view`, which is
    /// `size` pixels large.
    pub fn render(&self, view: &wgpu::TextureView, size: (u32, u32), rects: &[RectF], colors: &[[f32; 3]], time: f32) {
        let n = rects.len().min(MAX_MONITORS).min(colors.len());
        let inst: Vec<Instance> = (0..n)
            .map(|i| Instance {
                rect: [rects[i].x, rects[i].y, rects[i].w, rects[i].h],
                color: [colors[i][0], colors[i][1], colors[i][2], 1.0],
            })
            .collect();
        let q = &self.gpu.queue;
        q.write_buffer(
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals { window: [size.0 as f32, size.1 as f32], time, _pad: 0.0 }),
        );
        if !inst.is_empty() {
            q.write_buffer(&self.instances, 0, bytemuck::cast_slice(&inst));
        }
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("monitors") });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("monitors"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(CLEAR), store: wgpu::StoreOp::Store },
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
    // Validation errors are collected instead of aborting the program.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("monitors.wgsl"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("monitors"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("monitors"),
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
