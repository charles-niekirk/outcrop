//! Places and sizes, in virtual pixels: whole ones, with x to the right and y down.

/// A rectangle. One without a width or a height is empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// Larger than any screen, and far from the limits of `i32`.
    pub(crate) const EVERYTHING: Self = Self::new(-(1 << 20), -(1 << 20), 1 << 21, 1 << 21);

    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub const fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub const fn contains(self, x: i32, y: i32) -> bool {
        self.x <= x && x < self.right() && self.y <= y && y < self.bottom()
    }

    /// The part that both have. Empty if there is none.
    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            w: self.right().min(other.right()).max(x) - x,
            h: self.bottom().min(other.bottom()).max(y) - y,
        }
    }

    /// Larger by `by` on every side, or smaller if that is negative.
    pub const fn grown(self, by: i32) -> Self {
        Self::new(self.x - by, self.y - by, self.w + 2 * by, self.h + 2 * by)
    }

    pub(crate) const fn moved(self, down: i32) -> Self {
        Self::new(self.x, self.y + down, self.w, self.h)
    }
}

/// Where something lies in the space around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// The left and the top edge of something of this size inside `area`. What does not fit
    /// sticks out to the right and at the bottom, so that its beginning can be seen.
    pub(crate) fn place(self, area: Rect, w: i32, h: i32) -> (i32, i32) {
        use Anchor as A;
        let (across, down) = match self {
            A::TopLeft => (0, 0),
            A::Top => (1, 0),
            A::TopRight => (2, 0),
            A::Left => (0, 1),
            A::Center => (1, 1),
            A::Right => (2, 1),
            A::BottomLeft => (0, 2),
            A::Bottom => (1, 2),
            A::BottomRight => (2, 2),
        };
        let x = area.x + (area.w - w).max(0) * across / 2;
        let y = area.y + (area.h - h).max(0) * down / 2;
        (x, y)
    }
}

/// How wide a cell of a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// In virtual pixels.
    Px(i32),
    /// This many parts of what the other cells leave over.
    Share(i32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_intersect() {
        let a = Rect::new(0, 0, 10, 10);
        assert_eq!(a.intersect(Rect::new(5, -5, 10, 10)), Rect::new(5, 0, 5, 5));
        assert!(a.intersect(Rect::new(10, 0, 5, 5)).is_empty());
        assert_eq!(a.intersect(Rect::EVERYTHING), a);
    }

    #[test]
    fn what_does_not_fit_shows_its_beginning() {
        let area = Rect::new(4, 4, 100, 50);
        assert_eq!(Anchor::Center.place(area, 20, 10), (44, 24));
        assert_eq!(Anchor::BottomRight.place(area, 20, 10), (84, 44));
        assert_eq!(Anchor::BottomRight.place(area, 200, 60), (4, 4));
    }
}
