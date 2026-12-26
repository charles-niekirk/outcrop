use outcrop_types::{LocalPos, SECTION_VOLUME};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeSeed};

use crate::wire::{Bytes, BytesOfLen};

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightSection(Repr);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Repr {
    Uniform(Light),
    /// The bytes of [`Light`]. Invariant: holds exactly `SECTION_VOLUME` entries.
    Dense(Box<[u8]>),
}

/// Written as a byte array of [`Light`] values: one if uniform, otherwise one per voxel.
impl Serialize for LightSection {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Repr::Uniform(light) => Bytes(&[light.0]).serialize(s),
            Repr::Dense(values) => Bytes(values).serialize(s),
        }
    }
}

/// Rejects a wrong length, so a damaged save or message cannot cause a panic later.
impl<'de> Deserialize<'de> for LightSection {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let values = BytesOfLen(&[1, SECTION_VOLUME]).deserialize(d)?;
        Ok(Self(match *values {
            [light] => Repr::Uniform(Light(light)),
            _ => Repr::Dense(values),
        }))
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

    /// Takes light in [`LocalPos`] order. Collapses to uniform when possible.
    pub(crate) fn from_lights(lights: &[Light; SECTION_VOLUME]) -> Self {
        let mut section = Self(Repr::Dense(lights.iter().map(|light| light.0).collect()));
        section.compact();
        section
    }

    #[inline]
    pub fn get(&self, pos: LocalPos) -> Light {
        match &self.0 {
            Repr::Uniform(light) => *light,
            Repr::Dense(values) => Light(values[pos.index()]),
        }
    }

    #[inline]
    pub fn set(&mut self, pos: LocalPos, light: Light) {
        match &mut self.0 {
            Repr::Uniform(old) if *old == light => {}
            Repr::Uniform(old) => {
                let mut values = vec![old.0; SECTION_VOLUME].into_boxed_slice();
                values[pos.index()] = light.0;
                self.0 = Repr::Dense(values);
            }
            Repr::Dense(values) => values[pos.index()] = light.0,
        }
    }

    #[inline]
    pub const fn as_uniform(&self) -> Option<Light> {
        match &self.0 {
            Repr::Uniform(light) => Some(*light),
            Repr::Dense(_) => None,
        }
    }

    /// The bytes of [`Light`] in [`LocalPos`] order, if the section is not uniform.
    #[inline]
    pub(crate) fn as_dense(&self) -> Option<&[u8; SECTION_VOLUME]> {
        match &self.0 {
            Repr::Uniform(_) => None,
            Repr::Dense(values) => values.first_chunk(),
        }
    }

    /// Unpacks all values in [`LocalPos`] order.
    pub fn copy_to(&self, out: &mut [Light; SECTION_VOLUME]) {
        match &self.0 {
            Repr::Uniform(light) => out.fill(*light),
            Repr::Dense(values) => {
                for (out, &value) in out.iter_mut().zip(values) {
                    *out = Light(value);
                }
            }
        }
    }

    pub fn compact(&mut self) {
        if let Repr::Dense(values) = &self.0 {
            let first = values[0];
            // Without an exit inside a block, so that many are compared at a time.
            let same = |block: &[u8]| block.iter().fold(true, |same, &v| same & (v == first));
            if values.chunks(256).all(same) {
                self.0 = Repr::Uniform(Light(first));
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

    #[test]
    fn survives_encoding_and_rejects_other_lengths() {
        let uniform = LightSection::uniform(Light::new(3, 12));
        let mut dense = uniform.clone();
        for i in 0..SECTION_VOLUME {
            dense.set(LocalPos::from_index(i).unwrap(), Light(i as u8));
        }
        for section in [&uniform, &dense] {
            let bytes = postcard::to_stdvec(section).unwrap();
            assert_eq!(
                &postcard::from_bytes::<LightSection>(&bytes).unwrap(),
                section
            );
            assert!(postcard::from_bytes::<LightSection>(&bytes[..bytes.len() - 1]).is_err());
        }
        assert_eq!(postcard::to_stdvec(&uniform).unwrap().len(), 2);
        for len in [0, 2, SECTION_VOLUME - 1, SECTION_VOLUME + 1] {
            let bytes = postcard::to_stdvec(&Bytes(&vec![0; len])).unwrap();
            assert!(postcard::from_bytes::<LightSection>(&bytes).is_err());
        }

        let mut out = [Light::DARK; SECTION_VOLUME];
        dense.copy_to(&mut out);
        assert!(out.iter().enumerate().all(|(i, l)| l.0 == i as u8));
    }
}
