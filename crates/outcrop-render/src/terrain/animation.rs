//! Textures that move. The array holds every frame as a layer of its own, and the shaders pick
//! the layer by the time that the [`FrameInput`](crate::FrameInput) gives, so that nothing is
//! uploaded while they run.

use bytemuck::{Pod, Zeroable};

/// Where the frames of one texture lie, by `TextureId`. `Strip` in `terrain.wgsl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Strip {
    /// 1 for a still texture.
    frames: u32,
    /// How long each frame shows. Never 0.
    frame_ms: u32,
    /// The layer of the second frame, with the later ones behind it. The first one lies at the
    /// texture's own number.
    second: u32,
    _pad: u32,
}

impl Strip {
    pub(super) const STILL: Self = Self {
        frames: 1,
        frame_ms: 1,
        second: 0,
        _pad: 0,
    };

    pub(super) fn moving(frames: u32, frame_ms: u32, second: u32) -> Self {
        Self {
            frames: frames.max(1),
            frame_ms: frame_ms.max(1),
            second,
            _pad: 0,
        }
    }
}
