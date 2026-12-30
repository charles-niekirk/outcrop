use crate::{Gpu, GpuError};

/// A window's drawable surface.
#[derive(Debug)]
pub struct WindowSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

impl WindowSurface {
    /// Opens the device that can draw to `window`, and the surface itself.
    pub fn open(
        window: impl Into<wgpu::SurfaceTarget<'static>>,
        display: Box<dyn wgpu::wgt::WgpuHasDisplayHandle>,
        width: u32,
        height: u32,
    ) -> Result<(Gpu, Self), GpuError> {
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_with_display_handle_from_env(display),
        );
        let surface = instance.create_surface(window)?;
        let gpu = Gpu::open(instance, Some(&surface))?;
        let mut config = surface
            .get_default_config(&gpu.adapter, width.max(1), height.max(1))
            .ok_or(GpuError::UnsupportedSurface)?;
        // Blending and lighting assume linear values, so prefer a surface that encodes sRGB.
        if let Some(srgb) = surface
            .get_capabilities(&gpu.adapter)
            .formats
            .into_iter()
            .find(wgpu::TextureFormat::is_srgb)
        {
            config.format = srgb;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&gpu.device, &config);
        Ok((gpu, Self { surface, config }))
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Size in pixels of the images that [`Self::acquire`] returns.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Ignores zero sizes, which some systems report for minimised windows.
    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&gpu.device, &self.config);
        }
    }

    /// Whether a frame waits for the display before it is shown.
    pub fn set_vsync(&mut self, gpu: &Gpu, on: bool) {
        let mode = if on {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        if mode != self.config.present_mode {
            self.config.present_mode = mode;
            self.surface.configure(&gpu.device, &self.config);
        }
    }

    /// The next image to draw to, or `None` when this frame should be skipped, for example
    /// while the window is hidden. Present it with `gpu.queue.present`.
    pub fn acquire(&mut self, gpu: &Gpu) -> Option<wgpu::SurfaceTexture> {
        use wgpu::CurrentSurfaceTexture as Current;
        // Twice, so that a surface that only had to be configured anew costs no frame.
        for _ in 0..2 {
            match self.surface.get_current_texture() {
                Current::Success(texture) | Current::Suboptimal(texture) => return Some(texture),
                Current::Outdated | Current::Lost => {
                    self.surface.configure(&gpu.device, &self.config);
                }
                Current::Timeout | Current::Occluded | Current::Validation => return None,
            }
        }
        None
    }
}
