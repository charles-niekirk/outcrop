use pollster::FutureExt as _;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GpuError {
    #[error("no suitable graphics adapter: {0}")]
    NoAdapter(#[from] wgpu::RequestAdapterError),
    #[error("could not open the graphics device: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    #[error("could not create a surface for the window: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
    #[error("the window's surface is not supported by the adapter")]
    UnsupportedSurface,
    #[error("could not read back from the GPU: {0}")]
    ReadBack(String),
}

/// Used where the adapter has them. Code that depends on one asks `device.features()`.
const OPTIONAL_FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::INDIRECT_FIRST_INSTANCE);

/// The graphics device. Everything the renderer owns is created from this. Clones share it.
#[derive(Clone, Debug)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    /// Opens a device without a window, for tests, benchmarks and screenshots.
    ///
    /// `WGPU_BACKEND` and the other wgpu environment variables are honoured.
    pub fn headless() -> Result<Self, GpuError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        Self::open(instance, None)
    }

    pub(crate) fn open(
        instance: wgpu::Instance,
        compatible_surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, GpuError> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface,
                ..Default::default()
            })
            .block_on()?;
        let info = adapter.get_info();
        tracing::info!(name = %info.name, backend = ?info.backend, "graphics adapter");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("outcrop"),
                required_features: adapter.features() & OPTIONAL_FEATURES,
                required_limits: wgpu::Limits {
                    // A layer per block texture. The default stops at 256.
                    max_texture_array_layers: adapter.limits().max_texture_array_layers,
                    ..Default::default()
                },
                ..Default::default()
            })
            .block_on()?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }

    /// For logs and bug reports, for example "Apple M4 Pro (Metal)".
    pub fn describe(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} ({:?})", info.name, info.backend)
    }
}
