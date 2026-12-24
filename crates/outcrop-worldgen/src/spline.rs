//! Smooth curves through a few points, which turn climate values into heights.

/// A cubic curve through `K` points.
///
/// Between two points it never leaves the range of their values, so the points alone tell how
/// high terrain can get. Outside the points it is constant.
#[derive(Clone, Debug)]
pub struct Spline<const K: usize> {
    x: [f32; K],
    y: [f32; K],
    slope: [f32; K],
}

impl<const K: usize> Spline<K> {
    /// Points are `(x, y)`, with `x` increasing.
    pub fn new(points: [(f32, f32); K]) -> Self {
        let x = points.map(|(x, _)| x);
        let y = points.map(|(_, y)| y);
        debug_assert!(x.is_sorted_by(|a, b| a < b));
        // The harmonic mean of the slopes on both sides, or level at a peak or a valley, is what
        // keeps the curve from overshooting. It is level at both ends too, where it meets the
        // constant part.
        let secant = |i: usize| (y[i + 1] - y[i]) / (x[i + 1] - x[i]);
        let slope = std::array::from_fn(|i| {
            if i == 0 || i + 1 == K {
                return 0.0;
            }
            let (before, after) = (secant(i - 1), secant(i));
            if before * after <= 0.0 {
                0.0
            } else {
                2.0 * before * after / (before + after)
            }
        });
        Self { x, y, slope }
    }

    pub fn at(&self, x: f32) -> f32 {
        let mut i = 0;
        while i + 2 < K && x >= self.x[i + 1] {
            i += 1;
        }
        let width = self.x[i + 1] - self.x[i];
        let t = ((x - self.x[i]) / width).clamp(0.0, 1.0);
        let u = 1.0 - t;
        let start = self.y[i] * (1.0 + 2.0 * t) + self.slope[i] * width * t;
        let end = self.y[i + 1] * (1.0 + 2.0 * u) - self.slope[i + 1] * width * u;
        start * (u * u) + end * (t * t)
    }

    /// The highest value the curve reaches.
    #[cfg(test)]
    pub fn max(&self) -> f32 {
        self.y.into_iter().fold(f32::MIN, f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POINTS: [(f32, f32); 5] = [
        (-1.0, 10.0),
        (-0.2, 60.0),
        (0.0, 64.0),
        (0.5, 64.0),
        (1.0, 20.0),
    ];

    #[test]
    fn passes_through_its_points_and_stays_between_them() {
        let spline = Spline::new(POINTS);
        for (x, y) in POINTS {
            assert!((spline.at(x) - y).abs() < 1e-4, "{x}");
        }
        for pair in POINTS.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            for i in 0..=100 {
                let y = spline.at(x0 + (x1 - x0) * i as f32 / 100.0);
                assert!(y >= y0.min(y1) - 1e-4 && y <= y0.max(y1) + 1e-4, "{y}");
            }
        }
        assert_eq!(spline.at(-5.0), 10.0);
        assert_eq!(spline.at(5.0), 20.0);
        assert_eq!(spline.max(), 64.0);
    }

    /// No kinks: they would show as straight lines in the terrain.
    #[test]
    fn slope_is_continuous() {
        let spline = Spline::new(POINTS);
        let slope = |x: f32| (spline.at(x + 0.005) - spline.at(x - 0.005)) / 0.01;
        for i in -1200..1200 {
            let x = i as f32 / 1000.0;
            let jump = (slope(x + 0.001) - slope(x)).abs();
            assert!(jump < 2.0, "{x}: {jump}");
        }
    }
}
