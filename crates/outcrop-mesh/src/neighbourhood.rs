use std::sync::Arc;

use outcrop_content::BiomeTints;
use outcrop_types::{BiomeId, BlockState, MIN_SECTION_Y, SECTIONS_PER_COLUMN, SectionPos};
use outcrop_world::{LightSection, Section};

/// A snapshot of a section and the 26 around it: all that its mesh depends on.
///
/// Holding one keeps the sections alive but blocks nobody, since edits copy them.
#[derive(Clone, Debug)]
pub struct Neighbourhood {
    pos: SectionPos,
    /// In `y`, `z`, `x` order, like the voxels in a section.
    sections: [Option<(Arc<Section>, Arc<LightSection>)>; 27],
    biomes: Option<Biomes>,
}

/// Where the biomes around a section are, and what they look like.
#[derive(Clone, Debug)]
pub(crate) struct Biomes {
    /// Of 9 columns in `z`, `x` order, each by block column in the same order.
    pub ids: [Arc<[BiomeId]>; 9],
    pub tints: Arc<BiomeTints>,
}

/// One of the 27 places.
pub(crate) enum Place<'a> {
    Loaded(&'a Section, &'a LightSection),
    /// Above the world: air in full sky light.
    Sky,
    /// Not known, or below the world. Counts as solid, so no faces are made that would vanish as
    /// soon as the section arrives.
    Solid,
}

impl Neighbourhood {
    /// Asks `section` for each of the 27 places. Those it does not have count as open air in full
    /// sky light above the world, and as solid elsewhere.
    pub fn gather(
        pos: SectionPos,
        mut section: impl FnMut(SectionPos) -> Option<(Arc<Section>, Arc<LightSection>)>,
    ) -> Self {
        let sections = std::array::from_fn(|i| {
            let [dx, dy, dz] = offset(i);
            section(SectionPos::new(pos.x + dx, pos.y + dy, pos.z + dz))
        });
        Self {
            pos,
            sections,
            biomes: None,
        }
    }

    /// Adds the biomes of the column of the section and of the 8 around it, in `z`, `x` order.
    /// Without them, everything has the colours of [`DEFAULT_TINTS`].
    ///
    /// [`DEFAULT_TINTS`]: outcrop_content::DEFAULT_TINTS
    #[must_use]
    pub fn with_biomes(self, ids: [Arc<[BiomeId]>; 9], tints: Arc<BiomeTints>) -> Self {
        Self {
            biomes: Some(Biomes { ids, tints }),
            ..self
        }
    }

    pub(crate) fn biomes(&self) -> Option<&Biomes> {
        self.biomes.as_ref()
    }

    /// The section to mesh.
    pub const fn pos(&self) -> SectionPos {
        self.pos
    }

    /// Each of `dx`, `dy` and `dz` is -1, 0 or 1.
    pub(crate) fn place(&self, [dx, dy, dz]: [i32; 3]) -> Place<'_> {
        let index = (dy + 1) * 9 + (dz + 1) * 3 + (dx + 1);
        match &self.sections[index as usize] {
            Some((section, light)) => Place::Loaded(section, light),
            None if self.pos.y + dy >= MIN_SECTION_Y + SECTIONS_PER_COLUMN as i32 => Place::Sky,
            None => Place::Solid,
        }
    }

    /// Whether some block here may be one that `test` accepts. Cheap, and right when it says no.
    pub(crate) fn may_contain(&self, test: impl Fn(BlockState) -> bool) -> bool {
        let known = self.sections.iter().flatten();
        known
            .into_iter()
            .any(|(section, _)| section.may_contain(&test))
    }

    /// The places around the middle one.
    pub(crate) fn around() -> impl Iterator<Item = [i32; 3]> {
        (0..27).map(offset).filter(|&offset| offset != [0; 3])
    }
}

/// `dx`, `dy`, `dz` of a place.
fn offset(index: usize) -> [i32; 3] {
    let i = index as i32;
    [i % 3 - 1, i / 9 - 1, i / 3 % 3 - 1]
}
