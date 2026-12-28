//! Textures that move.
//!
//! An animated texture is a strip: its frames lie below each other in one image, 16 pixels wide
//! and 16 times their number high. The pack says in `data/animations` which textures these are
//! and how long each frame shows. The number of frames follows from the image, which only the
//! renderer reads.

use serde::Deserialize;

use crate::block::TextureId;
use crate::load::{Definition, Source, Sources, content_error};

/// The most frames of one strip. A strip of so many is 16 KiB of pixels.
pub const MAX_FRAMES: u32 = 64;

/// The shortest and the longest a frame can show, in milliseconds.
pub const MIN_FRAME_MS: u32 = 10;
pub const MAX_FRAME_MS: u32 = 60_000;

/// How an animated texture moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Animation {
    /// Milliseconds that each frame shows.
    pub frame_ms: u32,
}

/// An animation as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnimationDef {
    texture: String,
    frame_ms: u32,
}

impl Definition for AnimationDef {
    fn check(&self) -> Result<(), String> {
        if !(MIN_FRAME_MS..=MAX_FRAME_MS).contains(&self.frame_ms) {
            return Err(format!("frame_ms is {MIN_FRAME_MS} to {MAX_FRAME_MS}"));
        }
        Ok(())
    }
}

/// By [`TextureId`], for the sorted texture names of the blocks.
pub(crate) fn build(
    sources: Sources<AnimationDef>,
    textures: &[String],
) -> outcrop_types::Result<Vec<Option<Animation>>> {
    let mut animations = vec![None; textures.len()];
    for (name, Source { def, file }) in sources {
        let fail = |message: String| content_error(&file, format!("animation `{name}`: {message}"));
        let texture = textures
            .binary_search(&def.texture)
            .map_err(|_| fail(format!("no block uses the texture `{}`", def.texture)))?;
        let animation = Animation {
            frame_ms: def.frame_ms,
        };
        if animations[texture].replace(animation).is_some() {
            return Err(fail(format!(
                "the texture `{}` is animated twice",
                def.texture
            )));
        }
    }
    Ok(animations)
}

/// What [`crate::Content::animation`] looks up.
pub(crate) fn of(animations: &[Option<Animation>], texture: TextureId) -> Option<Animation> {
    animations.get(texture.index()).copied().flatten()
}
