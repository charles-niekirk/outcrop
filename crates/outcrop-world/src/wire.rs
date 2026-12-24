//! Raw byte arrays for the hand-written serde code, checked before anything is allocated.

use std::fmt;

use serde::{
    Deserializer, Serialize, Serializer,
    de::{DeserializeSeed, Error, Visitor},
};

pub(crate) struct Bytes<'a>(pub &'a [u8]);

impl Serialize for Bytes<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

/// Reads a byte array with one of the given lengths. Any other length is an error.
pub(crate) struct BytesOfLen<'a>(pub &'a [usize]);

impl<'de> DeserializeSeed<'de> for BytesOfLen<'_> {
    type Value = Box<[u8]>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_bytes(self)
    }
}

impl Visitor<'_> for BytesOfLen<'_> {
    type Value = Box<[u8]>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a byte array with a length out of {:?}", self.0)
    }

    fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
        if self.0.contains(&bytes.len()) {
            Ok(bytes.into())
        } else {
            Err(E::invalid_length(bytes.len(), &self))
        }
    }
}
