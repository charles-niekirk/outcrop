//! What the toolkit hands to the renderer.

use bytemuck::{Pod, Zeroable};

use crate::{
    Rect,
    art::{self, Slice},
};

/// sRGB and opacity.
pub(crate) type Colour = [u8; 4];

pub(crate) const WHITE: Colour = [255; 4];

/// The most quads that a [`Slice`] takes.
pub(crate) const SLICE_QUADS: usize = 9;

/// The texture that a [`Quad`] takes its pixels from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Sheet {
    /// The toolkit's own pictures and letters, [`Art::rgba`](crate::Art::rgba).
    Interface = 0,
    /// The pictures of items, which the renderer is given by whoever draws them.
    Icons = 1,
}

/// A rectangle with a part of a texture on it. The renderer reads these as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct Quad {
    /// The left and the top edge in virtual pixels.
    pub min: [i16; 2],
    pub size: [i16; 2],
    /// The part of the texture, in its pixels. It is stretched over the rectangle.
    pub from: [u16; 2],
    pub from_size: [u16; 2],
    /// Nothing is drawn outside of these corners. They cut the picture off, they do not squeeze it.
    pub clip_min: [i16; 2],
    pub clip_max: [i16; 2],
    /// What the texture is multiplied with: sRGB and opacity.
    pub colour: [u8; 4],
    /// A [`Sheet`].
    pub sheet: u32,
}

/// Everything to draw for one frame, in order: what comes later covers what came before.
#[derive(Clone, Debug, Default)]
pub struct DrawList {
    pub(crate) quads: Vec<Quad>,
    pub(crate) scale: u32,
}

/// Coordinates are limited to what a quad can hold, which is far outside of any screen.
fn short(value: i32) -> i16 {
    value.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

impl DrawList {
    pub fn quads(&self) -> &[Quad] {
        &self.quads
    }

    /// Pixels of the screen per virtual pixel, along each axis.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// Leaves out what the clip would cut off entirely.
    pub(crate) fn push(
        &mut self,
        rect: Rect,
        sheet: Sheet,
        from: [u16; 4],
        colour: Colour,
        clip: Rect,
    ) {
        if rect.intersect(clip).is_empty() {
            return;
        }
        let [u, v, w, h] = from;
        self.quads.push(Quad {
            min: [short(rect.x), short(rect.y)],
            size: [short(rect.w), short(rect.h)],
            from: [u, v],
            from_size: [w, h],
            clip_min: [short(clip.x), short(clip.y)],
            clip_max: [short(clip.right()), short(clip.bottom())],
            colour,
            sheet: sheet as u32,
        });
    }

    pub(crate) fn fill(&mut self, rect: Rect, colour: Colour, clip: Rect) {
        self.slice(rect, art::FILL, colour, clip);
    }

    /// Draws a picture whose border keeps its size while the rest is stretched.
    pub(crate) fn slice(&mut self, rect: Rect, slice: Slice, colour: Colour, clip: Rect) {
        if rect.is_empty() {
            return;
        }
        let Slice { x, y, w, h, border } = slice;
        if border == 0 {
            let from = [x, y, w, h];
            return self.push(rect, Sheet::Interface, from, colour, clip);
        }
        // Where the rectangle is too small for two borders they share it.
        let edge = |length: i32| i32::from(border).min(length / 2);
        let (ex, ey) = (edge(rect.w), edge(rect.h));
        let columns = [
            (rect.x, ex, x, ex as u16),
            (rect.x + ex, rect.w - 2 * ex, x + border, w - 2 * border),
            (rect.right() - ex, ex, x + w - ex as u16, ex as u16),
        ];
        let rows = [
            (rect.y, ey, y, ey as u16),
            (rect.y + ey, rect.h - 2 * ey, y + border, h - 2 * border),
            (rect.bottom() - ey, ey, y + h - ey as u16, ey as u16),
        ];
        for (y, h, v, vh) in rows {
            for (x, w, u, uw) in columns {
                let part = Rect::new(x, y, w, h);
                self.push(part, Sheet::Interface, [u, v, uw, vh], colour, clip);
            }
        }
    }

    /// Moves everything from quad `first` on, which was drawn without a clip around it, and then
    /// cuts it off at `clip`.
    pub(crate) fn settle(&mut self, first: usize, down: i32, clip: Rect) {
        let down = short(down);
        let min = [short(clip.x), short(clip.y)];
        let max = [short(clip.right()), short(clip.bottom())];
        for quad in &mut self.quads[first..] {
            quad.min[1] = quad.min[1].saturating_add(down);
            for corner in [&mut quad.clip_min, &mut quad.clip_max] {
                corner[1] = corner[1].saturating_add(down);
            }
            for i in 0..2 {
                quad.clip_min[i] = quad.clip_min[i].clamp(min[i], max[i]);
                quad.clip_max[i] = quad.clip_max[i].clamp(min[i], max[i]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: Rect = Rect::new(0, 0, 100, 100);

    #[test]
    fn a_slice_covers_its_rectangle_once() {
        let slice = Slice {
            x: 10,
            y: 20,
            w: 12,
            h: 12,
            border: 4,
        };
        for (w, h) in [(40, 20), (8, 8), (5, 3), (1, 1), (9, 100)] {
            let mut list = DrawList::default();
            list.slice(Rect::new(3, 7, w, h), slice, WHITE, Rect::EVERYTHING);
            let area: i32 = list
                .quads()
                .iter()
                .map(|q| i32::from(q.size[0]) * i32::from(q.size[1]))
                .sum();
            assert_eq!(area, w * h);
            for quad in list.quads() {
                let [u, v] = quad.from;
                let [w, h] = quad.from_size;
                assert!(u >= 10 && v >= 20 && u + w <= 22 && v + h <= 32);
                assert!(w > 0 && h > 0);
            }
        }
    }

    #[test]
    fn what_is_cut_off_is_left_out() {
        let mut list = DrawList::default();
        list.fill(Rect::new(100, 0, 5, 5), WHITE, CLIP);
        list.fill(Rect::new(0, 0, 0, 5), WHITE, CLIP);
        assert!(list.quads().is_empty());
        list.fill(Rect::new(99, 0, 5, 5), WHITE, CLIP);
        assert_eq!(list.quads().len(), 1);
    }
}
