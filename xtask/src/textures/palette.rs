//! Colours. Every material gets its shades from [`shade`], which shifts shadows towards one plum
//! and lights towards one cream. That shared shift is what makes the textures look like one set.

pub type Rgb = [u8; 3];

const SHADOW: Rgb = hex(0x2B_1A36);
const LIGHT: Rgb = hex(0xFF_EDC4);

pub const fn hex(value: u32) -> Rgb {
    [(value >> 16) as u8, (value >> 8) as u8, value as u8]
}

/// For textures that are tinted at run time, which carry brightness only.
pub const fn grey(value: u8) -> Rgb {
    [value; 3]
}

/// `a` moved `t` hundredths of the way to `b`.
pub fn mix(a: Rgb, b: Rgb, t: u32) -> Rgb {
    debug_assert!(t <= 100);
    std::array::from_fn(|i| ((u32::from(a[i]) * (100 - t) + u32::from(b[i]) * t + 50) / 100) as u8)
}

/// The colour `steps` shades lighter (or darker, if negative) than `base`, each step going
/// `spread` hundredths of the way.
pub fn shade(base: Rgb, steps: i32, spread: u32) -> Rgb {
    let t = (steps.unsigned_abs() * spread).min(100);
    mix(base, if steps < 0 { SHADOW } else { LIGHT }, t)
}

/// Five shades from dark to light around `base`.
pub fn ramp(base: Rgb, spread: u32) -> [Rgb; 5] {
    std::array::from_fn(|i| shade(base, i as i32 - 2, spread))
}
