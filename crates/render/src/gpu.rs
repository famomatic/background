use std::sync::Arc;

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// The wgpu instance for a wallpaper window. On Windows it is DX12 only: a Vulkan
/// swapchain on a child of the desktop layer is never composited (verified on
/// 24H2), a DX12 one is. Elsewhere wgpu picks.
pub fn desktop_instance() -> wgpu::Instance {
    #[cfg(windows)]
    {
        wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        })
    }
    #[cfg(not(windows))]
    {
        wgpu::Instance::default()
    }
}

impl Gpu {
    /// `compatible_surface` is needed for a window; `None` renders offscreen.
    pub fn new(compatible_surface: Option<&wgpu::Surface<'_>>) -> Result<Arc<Gpu>, String> {
        let instance = wgpu::Instance::default();
        Self::with_instance(instance, compatible_surface)
    }

    pub fn with_instance(instance: wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Arc<Gpu>, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower, // a wallpaper must stay cheap
            compatible_surface: surface,
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .map_err(|e| format!("no usable GPU adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("hillview"),
            ..Default::default()
        }))
        .map_err(|e| format!("cannot create GPU device: {e}"))?;
        Ok(Arc::new(Gpu { instance, adapter, device, queue }))
    }

    pub fn describe(&self) -> String {
        let i = self.adapter.get_info();
        format!("{} ({:?}, {:?})", i.name, i.backend, i.device_type)
    }
}
