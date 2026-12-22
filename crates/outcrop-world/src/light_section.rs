use outcrop_types::{LocalPos, SECTION_VOLUME};
use serde::{Deserialize, Serialize};

/// Light at one voxel, packed as `sky << 4 | block`. Each channel runs from 0 to 15.
///
/// The channels stay separate so the shader can dim the sky at night without a remesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(transparent)]
#[serde(transparent)]
pub struct Light(pub u8);

impl Light {
    pub const DARK: Self = Self(0);
    /// Open sky, no block light.
    pub const FULL_SKY: Self = Self(0xF0);
    pub const MAX: u8 = 15;

    #[inline]
    pub const fn new(sky: u8, block: u8) -> Self {
        Self(((sky & 15) << 4) | (block & 15))
    }

    #[inline]
    pub const fn sky(self) -> u8 {
        self.0 >> 4
    }

    #[inline]
    pub const fn block(self) -> u8 {
        self.0 & 15
    }
}

/// Light for one 32³ section. Shared as `Arc`, edited through `Arc::make_mut`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightSection(Repr);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Repr {
    Uniform(Light),
    /// Invariant: holds exactly `SECTION_VOLUME` entries.
    Dense(#[serde(deserialize_with = "full_section")] Box<[Light]>),
}

fn full_section<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Box<[Light]>, D::Error> {
    let light = Box::<[Light]>::deserialize(d)?;
    if light.len() == SECTION_VOLUME {
        Ok(light)
    } else {
        Err(serde::de::Error::invalid_length(
            light.len(),
            &"32768 light values",
        ))
    }
}

impl Default for LightSection {
    fn default() -> Self {
        Self::uniform(Light::DARK)
    }
}

impl LightSection {
    pub const fn uniform(light: Light) -> Self {
        Self(Repr::Uniform(light))
    }

    #[inline]
    pub fn get(&self, pos: LocalPos) -> Light {
        match &self.0 {
            Repr::Uniform(light) => *light,
            Repr::Dense(values) => values[pos.index()],
        }
    }

    pub fn set(&mut self, pos: LocalPos, light: Light) {
        match &mut self.0 {
            Repr::Uniform(old) if *old == light => {}
            Repr::Uniform(old) => {
                let mut values = vec![*old; SECTION_VOLUME].into_boxed_slice();
                values[pos.index()] = light;
                self.0 = Repr::Dense(values);
            }
            Repr::Dense(values) => values[pos.index()] = light,
        }
    }

    #[inline]
    pub const fn as_uniform(&self) -> Option<Light> {
        match &self.0 {
            Repr::Uniform(light) => Some(*light),
            Repr::Dense(_) => None,
        }
    }

    /// Unpacks all values in [`LocalPos`] order.
    pub fn copy_to(&self, out: &mut [Light; SECTION_VOLUME]) {
        match &self.0 {
            Repr::Uniform(light) => out.fill(*light),
            Repr::Dense(values) => out.copy_from_slice(values),
        }
    }

    pub fn compact(&mut self) {
        if let Repr::Dense(values) = &self.0 {
            let first = values[0];
            if values.iter().all(|&v| v == first) {
                self.0 = Repr::Uniform(first);
            }
        }
    }

    pub fn heap_bytes(&self) -> usize {
        match &self.0 {
            Repr::Uniform(_) => 0,
            Repr::Dense(values) => values.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_do_not_mix() {
        for sky in 0..16 {
            for block in 0..16 {
                let l = Light::new(sky, block);
                assert_eq!((l.sky(), l.block()), (sky, block));
            }
        }
    }

    #[test]
    fn set_then_compact() {
        let pos = LocalPos::new(3, 4, 5);
        let mut s = LightSection::uniform(Light::FULL_SKY);
        s.set(pos, Light::new(2, 9));
        assert_eq!(s.get(pos), Light::new(2, 9));
        assert_eq!(s.get(LocalPos::new(0, 0, 0)), Light::FULL_SKY);
        s.set(pos, Light::FULL_SKY);
        s.compact();
        assert_eq!(s.as_uniform(), Some(Light::FULL_SKY));
        assert_eq!(s.heap_bytes(), 0);
    }
}
