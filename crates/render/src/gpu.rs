use std::sync::Arc;

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Set when the device is lost (driver reset, GPU removed, resume from sleep): everything built
    /// on it must be made again.
    lost: Arc<std::sync::atomic::AtomicBool>,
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
        Self::with_instance_preferring(instance, surface, None)
    }

    /// `prefer` = PCI `(vendor, device)` of the GPU to use if it is available and can present to
    /// `surface`: the one that drives the monitors (see `embed::display_adapter`). Otherwise the
    /// fastest GPU is used (the user runs this on the dGPU).
    pub fn with_instance_preferring(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
        prefer: Option<(u32, u32)>,
    ) -> Result<Arc<Gpu>, String> {
        let preferred = prefer.and_then(|(vendor, device)| {
            pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all())).into_iter().find(|a| {
                let i = a.get_info();
                i.vendor == vendor && i.device == device && surface.is_none_or(|s| a.is_surface_supported(s))
            })
        });
        let adapter = match preferred {
            Some(a) => a,
            None => pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface,
                force_fallback_adapter: false,
                ..Default::default()
            }))
            .map_err(|e| format!("no usable GPU adapter: {e}"))?,
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("hillview"),
            ..Default::default()
        }))
        .map_err(|e| format!("cannot create GPU device: {e}"))?;
        let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, msg| {
            eprintln!("GPU device lost ({reason:?}): {msg}");
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        Ok(Arc::new(Gpu { instance, adapter, device, queue, lost }))
    }

    /// True once the device has been lost.
    pub fn is_lost(&self) -> bool {
        self.lost.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn describe(&self) -> String {
        let i = self.adapter.get_info();
        format!("{} ({:?}, {:?})", i.name, i.backend, i.device_type)
    }
}
