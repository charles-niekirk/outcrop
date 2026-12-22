use crate::{Gpu, GpuError, Image};

/// A texture to render into, which can be read back as an [`Image`].
#[derive(Debug)]
pub struct Offscreen {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Offscreen {
    pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Waits for the GPU and copies the pixels out. Slow: for tests and screenshots only.
    pub fn read(&self, gpu: &Gpu) -> Result<Image, GpuError> {
        let (width, height) = (self.texture.width(), self.texture.height());
        let row = width * 4;
        let padded_row = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("offscreen read-back"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);

        let (sender, receiver) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            // The receiver only goes away if polling failed, which is reported below.
            let _ = sender.send(result);
        });
        let read_back = |e: &dyn std::fmt::Display| GpuError::ReadBack(e.to_string());
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| read_back(&e))?;
        receiver
            .recv()
            .map_err(|e| read_back(&e))?
            .map_err(|e| read_back(&e))?;

        let mapped = buffer.get_mapped_range(..).map_err(|e| read_back(&e))?;
        let mut rgba = Vec::with_capacity((row * height) as usize);
        for line in mapped.chunks_exact(padded_row as usize) {
            rgba.extend_from_slice(&line[..row as usize]);
        }
        Ok(Image {
            width,
            height,
            rgba,
        })
    }
}
