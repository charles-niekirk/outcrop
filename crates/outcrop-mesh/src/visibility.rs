//! Which faces of a section see each other through it, for skipping what lies behind rock.
//!
//! A flood fill through the blocks that do not occlude, starting from the outside of the section:
//! the faces that one connected space touches see each other. Spaces that touch no face, such as a
//! sealed cave in the middle, link nothing. A row of 32 blocks is one word, so that a whole run
//! is filled at once.

use outcrop_content::BlockRegistry;
use outcrop_types::{BlockState, Direction, SECTION_SIZE, SECTION_VOLUME};
use outcrop_world::Section;

const SIZE: usize = SECTION_SIZE as usize;
/// One row of blocks along `x` for each `y` and `z`, at `y * SIZE + z`. Bit `x` is set where the
/// block does not occlude.
type Rows = [u32; SIZE * SIZE];

const PAIRS: u16 = (1 << 15) - 1;
/// See [`connectivity`].
const KINDS_AT_ONCE: usize = 4;

/// Which faces of a section see each other, one bit for each of the 15 pairs.
///
/// The default is [`Self::ALL`]: what is not known counts as open.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FaceLinks(u16);

impl FaceLinks {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self(PAIRS);

    /// The bit of a pair of different faces. 0 for a face with itself.
    const fn pair(a: Direction, b: Direction) -> u16 {
        let (a, b) = (a.index(), b.index());
        let (low, high) = if a < b { (a, b) } else { (b, a) };
        if low == high {
            0
        } else {
            // Pairs (0, 1), (0, 2) .. (0, 5), (1, 2) .. in this order.
            1 << (low * (11 - low) / 2 + high - low - 1)
        }
    }

    /// Whether there is a way from `a` to `b` that leads only through blocks that do not occlude.
    /// Never for a face with itself.
    #[inline]
    pub const fn linked(self, a: Direction, b: Direction) -> bool {
        self.0 & Self::pair(a, b) != 0
    }

    /// The 15 bits.
    #[inline]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// From bits of [`Self::bits`].
    #[inline]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits & PAIRS)
    }

    /// The pairs that join face `to` with any of the faces in `from`, a set of bits by
    /// [`Direction::index`]. A link lies in `links` for such a pair if `links.bits()` has one of
    /// these.
    pub const fn pairs_between(from: u8, to: Direction) -> u16 {
        let mut pairs = 0;
        let mut i = 0;
        while i < 6 {
            if from >> i & 1 == 1 {
                pairs |= Self::pair(Direction::ALL[i], to);
            }
            i += 1;
        }
        pairs
    }

    /// Links all faces in `faces`, a set of bits by [`Direction::index`], with each other.
    fn join(&mut self, faces: u8) {
        self.0 |= WITHIN[usize::from(faces & 0x3F)];
    }
}

/// The pairs within each set of faces.
const WITHIN: [u16; 64] = {
    let mut within = [0; 64];
    let mut faces = 0;
    while faces < 64 {
        let mut i = 0;
        while i < 6 {
            if faces >> i & 1 == 1 {
                within[faces] |= FaceLinks::pairs_between(faces as u8, Direction::ALL[i]);
            }
            i += 1;
        }
        faces += 1;
    }
    within
};

impl Default for FaceLinks {
    fn default() -> Self {
        Self::ALL
    }
}

impl std::fmt::Debug for FaceLinks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut list = f.debug_set();
        for (i, a) in Direction::ALL.into_iter().enumerate() {
            for b in Direction::ALL.into_iter().skip(i + 1) {
                if self.linked(a, b) {
                    list.entry(&(a, b));
                }
            }
        }
        list.finish()
    }
}

/// The links of a section. Free for one that is filled with a single block.
pub fn connectivity(section: &Section, registry: &BlockRegistry) -> FaceLinks {
    let open = |state| !registry.props(state).occludes;
    if let Some(state) = section.as_uniform() {
        return if open(state) {
            FaceLinks::ALL
        } else {
            FaceLinks::NONE
        };
    }
    let mut blocks = [BlockState::AIR; SECTION_VOLUME];
    section.copy_to(&mut blocks);
    let (rows, _) = blocks.as_chunks::<SIZE>();
    links_of(|y, z| {
        let row = &rows[y * SIZE + z];
        // Rows hold few kinds of block. One look at the registry for each, followed by a
        // comparison that is done many blocks at a time.
        let (mut unknown, mut bits) = (u32::MAX, 0);
        for _ in 0..KINDS_AT_ONCE {
            if unknown == 0 {
                return bits;
            }
            let state = row[unknown.trailing_zeros() as usize];
            let same = row
                .iter()
                .enumerate()
                .fold(0, |same, (x, &s)| same | u32::from(s == state) << x);
            if open(state) {
                bits |= same;
            }
            unknown &= !same;
        }
        // A row with more kinds than that goes on block by block.
        while unknown != 0 {
            let x = unknown.trailing_zeros();
            bits |= u32::from(open(row[x as usize])) << x;
            unknown &= unknown - 1;
        }
        bits
    })
}

/// The links of a section whose open blocks `row(y, z)` gives, bit `x` for each.
pub(crate) fn links_of(row: impl Fn(usize, usize) -> u32) -> FaceLinks {
    let mut remaining: Rows = [0; SIZE * SIZE];
    let (mut any, mut all) = (0, u32::MAX);
    for (i, bits) in remaining.iter_mut().enumerate() {
        *bits = row(i / SIZE, i % SIZE);
        any |= *bits;
        all &= *bits;
    }
    if any == 0 {
        return FaceLinks::NONE;
    }
    if all == u32::MAX {
        return FaceLinks::ALL;
    }

    let mut links = FaceLinks::NONE;
    let mut flood = Flood::default();
    // Only spaces that reach the outside link anything.
    for r in 0..SIZE * SIZE {
        let (y, z) = (r / SIZE, r % SIZE);
        let edge = y == 0 || y == SIZE - 1 || z == 0 || z == SIZE - 1;
        let outside = if edge { u32::MAX } else { 1 | 1 << 31 };
        loop {
            let seeds = remaining[r] & outside;
            if seeds == 0 {
                break;
            }
            // The lowest one.
            let seed = seeds & seeds.wrapping_neg();
            // A space of one block, which has no open block next to it, links nothing unless it
            // lies on an edge. In the worst case there are thousands of these.
            if alone(&remaining, r, seed) {
                remaining[r] &= !seed;
                links.join(faces_of(r, seed));
                continue;
            }
            links.join(flood.fill(&mut remaining, r, seed));
            if links == FaceLinks::ALL {
                return links;
            }
        }
    }
    links
}

/// The faces that the blocks in `bits` of row `r` lie on.
#[inline]
fn faces_of(r: usize, bits: u32) -> u8 {
    let (y, z) = (r / SIZE, r % SIZE);
    let on = |face: Direction, is: bool| u8::from(is) << face.index();
    on(Direction::Down, y == 0)
        | on(Direction::Up, y == SIZE - 1)
        | on(Direction::North, z == 0)
        | on(Direction::South, z == SIZE - 1)
        | on(Direction::West, bits & 1 != 0)
        | on(Direction::East, bits >> 31 != 0)
}

/// Whether the block `seed` of row `r` has no block left next to it.
#[inline]
fn alone(remaining: &Rows, r: usize, seed: u32) -> bool {
    let (y, z) = (r / SIZE, r % SIZE);
    let mut near = remaining[r] & (seed << 1 | seed >> 1);
    if y > 0 {
        near |= remaining[r - SIZE] & seed;
    }
    if y < SIZE - 1 {
        near |= remaining[r + SIZE] & seed;
    }
    if z > 0 {
        near |= remaining[r - 1] & seed;
    }
    if z < SIZE - 1 {
        near |= remaining[r + 1] & seed;
    }
    near == 0
}

/// The runs of ones in `mask` that hold a bit of `seeds`, which lie in `mask`.
#[inline]
fn runs(mask: u32, seeds: u32) -> u32 {
    // Adding the seeds carries from each one upwards through its run.
    let up = |mask: u32, seeds: u32| ((mask.wrapping_add(seeds) ^ mask) & mask) | seeds;
    up(mask, seeds) | up(mask.reverse_bits(), seeds.reverse_bits()).reverse_bits()
}

/// The working memory of one fill: the rows that have blocks to spread from, each in the queue
/// once, and those blocks.
struct Flood {
    pending: Rows,
    queue: [u16; SIZE * SIZE],
}

impl Default for Flood {
    fn default() -> Self {
        Self {
            pending: [0; SIZE * SIZE],
            queue: [0; SIZE * SIZE],
        }
    }
}

impl Flood {
    /// Takes the space around `seeds` in row `from` out of `remaining`, and returns the faces
    /// that it touches.
    fn fill(&mut self, remaining: &mut Rows, from: usize, seeds: u32) -> u8 {
        const RING: usize = SIZE * SIZE;
        let start = runs(remaining[from], seeds);
        remaining[from] &= !start;
        self.pending[from] = start;
        self.queue[0] = from as u16;
        // A row is in the queue only while it has pending blocks, so the ring never overflows.
        let (mut head, mut len) = (0, 1);
        let mut faces = 0;
        while len > 0 {
            let r = usize::from(self.queue[head]);
            head = (head + 1) % RING;
            len -= 1;
            let bits = std::mem::take(&mut self.pending[r]);
            let (y, z) = (r / SIZE, r % SIZE);
            faces |= faces_of(r, bits);
            let neighbours = [
                (y > 0, r.wrapping_sub(SIZE)),
                (y < SIZE - 1, r + SIZE),
                (z > 0, r.wrapping_sub(1)),
                (z < SIZE - 1, r + 1),
            ];
            for (inside, n) in neighbours {
                if !inside {
                    continue;
                }
                let touched = bits & remaining[n];
                if touched != 0 {
                    let spread = runs(remaining[n], touched);
                    remaining[n] &= !spread;
                    if self.pending[n] == 0 {
                        self.queue[(head + len) % RING] = n as u16;
                        len += 1;
                    }
                    self.pending[n] |= spread;
                }
            }
        }
        faces
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, LazyLock};

    use outcrop_content::Content;
    use outcrop_types::{LocalPos, SectionPos};
    use outcrop_world::{Light, LightSection};
    use proptest::prelude::*;

    use super::*;
    use crate::{Neighbourhood, Scratch, SectionMesh, mesh_section};

    static CONTENT: LazyLock<Arc<Content>> = LazyLock::new(|| {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).expect("the base pack loads")
    });

    fn links(section: &Section) -> FaceLinks {
        connectivity(section, &CONTENT.blocks)
    }

    fn state(name: &str) -> BlockState {
        CONTENT.blocks.state(name).expect("in the base pack")
    }

    /// Rock, with the blocks cut out where `open` says so.
    fn carved(open: impl Fn(usize, usize, usize) -> bool) -> Section {
        let stone = state("stone");
        let mut blocks = [stone; SECTION_VOLUME];
        for (i, block) in blocks.iter_mut().enumerate() {
            let p = LocalPos::from_index(i).expect("inside");
            if open(p.x() as usize, p.y() as usize, p.z() as usize) {
                *block = BlockState::AIR;
            }
        }
        Section::from_blocks(&blocks)
    }

    fn pairs(of: &[(Direction, Direction)]) -> FaceLinks {
        of.iter().fold(FaceLinks::NONE, |links, &(a, b)| {
            FaceLinks(links.0 | FaceLinks::pair(a, b))
        })
    }

    use Direction::{Down, East, North, South, Up, West};

    /// The links that come with the mesh of a section, which the mesher works out on its own way.
    fn meshed(section: Section) -> FaceLinks {
        let section = Arc::new(section);
        let around = Neighbourhood::gather(SectionPos::new(0, 1, 0), |_| {
            Some((
                Arc::clone(&section),
                Arc::new(LightSection::uniform(Light::FULL_SKY)),
            ))
        });
        let mut mesh = SectionMesh {
            links: FaceLinks::NONE,
            ..SectionMesh::default()
        };
        mesh_section(&around, &CONTENT.blocks, &mut Scratch::default(), &mut mesh);
        mesh.links
    }

    #[test]
    fn the_mesh_says_the_same() {
        for name in ["air", "stone", "water", "glass"] {
            let Some(state) = CONTENT.blocks.state(name) else {
                continue;
            };
            let section = Section::uniform(state);
            assert_eq!(meshed(section.clone()), links(&section), "{name}");
        }
        let tunnel = carved(|_, y, z| y == 7 && z == 20);
        assert_eq!(meshed(tunnel), pairs(&[(West, East)]));
    }

    #[test]
    fn every_pair_has_its_own_bit() {
        let mut seen = 0;
        for (i, a) in Direction::ALL.into_iter().enumerate() {
            assert_eq!(FaceLinks::pair(a, a), 0);
            for b in Direction::ALL.into_iter().skip(i + 1) {
                let bit = FaceLinks::pair(a, b);
                assert_eq!(bit.count_ones(), 1);
                assert_eq!(bit, FaceLinks::pair(b, a));
                assert_eq!(seen & bit, 0);
                seen |= bit;
            }
        }
        assert_eq!(seen, PAIRS);
        assert_eq!(FaceLinks::default(), FaceLinks::ALL);
    }

    #[test]
    fn empty_and_solid_sections() {
        assert_eq!(links(&Section::uniform(BlockState::AIR)), FaceLinks::ALL);
        assert_eq!(links(&Section::uniform(state("stone"))), FaceLinks::NONE);
        // Blocks that can be seen through do not stop the flood.
        for name in ["water", "glass", "oak_leaves"] {
            let Some(state) = CONTENT.blocks.state(name) else {
                continue;
            };
            assert_eq!(links(&Section::uniform(state)), FaceLinks::ALL, "{name}");
        }
        // The same, block by block, so that the flood runs.
        assert_eq!(links(&carved(|_, _, _| true)), FaceLinks::ALL);
        assert_eq!(links(&carved(|_, _, _| false)), FaceLinks::NONE);
    }

    #[test]
    fn a_straight_tunnel_links_its_ends() {
        let along_x = carved(|_, y, z| y == 7 && z == 20);
        assert_eq!(links(&along_x), pairs(&[(West, East)]));
        let along_y = carved(|x, _, z| x == 0 && z == 3);
        // Along the side, so it touches the face there too.
        let want = pairs(&[(Down, Up), (Down, West), (Up, West)]);
        assert_eq!(links(&along_y), want);
        let along_z = carved(|x, y, _| (3..6).contains(&x) && (3..6).contains(&y));
        assert_eq!(links(&along_z), pairs(&[(North, South)]));
    }

    #[test]
    fn a_bend_links_the_two_faces_that_it_reaches() {
        // In from the west, then up.
        let bend = carved(|x, y, z| z == 10 && ((x <= 16 && y == 8) || (x == 16 && y >= 8)));
        assert_eq!(links(&bend), pairs(&[(West, Up)]));
        // A dog-leg that goes back on itself in the middle.
        let dog_leg = carved(|x, y, z| {
            z == 10
                && ((x <= 20 && y == 8)
                    || (x == 20 && (8..=20).contains(&y))
                    || ((4..=20).contains(&x) && y == 20)
                    || (x == 4 && y >= 20))
        });
        assert_eq!(links(&dog_leg), pairs(&[(West, Up)]));
    }

    #[test]
    fn two_tunnels_that_do_not_meet_stay_apart() {
        let two = carved(|x, y, z| (y == 4 && z == 4) || (x == 25 && z == 25));
        assert_eq!(links(&two), pairs(&[(West, East), (Down, Up)]));
        // And one that does not reach the outside adds nothing.
        let sealed = carved(|x, y, z| (y == 4 && z == 4) || [x, y, z] == [20, 20, 20]);
        assert_eq!(links(&sealed), pairs(&[(West, East)]));
    }

    #[test]
    fn blocks_that_touch_only_at_an_edge_do_not_link() {
        // A staircase of single blocks, each diagonal to the one before.
        let diagonal = carved(|x, y, z| z == 5 && x == y);
        assert_eq!(
            links(&diagonal),
            pairs(&[(Down, West), (Up, East)]),
            "only the two ends touch faces"
        );
    }

    proptest! {
        /// Against a flood that visits one block at a time.
        #[test]
        fn the_row_flood_matches_one_block_at_a_time(
            seed in any::<u64>(),
            // How much of the section is open, and whether it comes in layers.
            open_share in 0.02_f64..0.98,
            cell in prop_oneof![Just(1_usize), Just(2), Just(5), Just(9)],
            layers in any::<bool>(),
        ) {
            let noise = |x: usize, y: usize, z: usize| {
                let (x, y, z) = (x / cell, if layers { y } else { y / cell }, z / cell);
                let mut h = seed ^ (x as u64) << 40 ^ (y as u64) << 20 ^ z as u64;
                h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                h ^= h >> 31;
                h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                h ^= h >> 29;
                (h as f64 / u64::MAX as f64) < open_share
            };
            let section = carved(noise);
            let want = reference(noise);
            prop_assert_eq!(links(&section), want);
            prop_assert_eq!(meshed(section), want);
        }
    }

    /// The row build looks at a few kinds of block at once and at the rest one by one.
    #[test]
    fn rows_of_many_kinds() {
        const OPEN: [&str; 3] = ["air", "glass", "leaves"];
        const CLOSED: [&str; 8] = [
            "stone",
            "cobble",
            "dirt",
            "sand",
            "sandstone",
            "gravel",
            "clay",
            "planks",
        ];
        // A dog-leg from west to south through rows that hold a different block at every step.
        let open =
            |x: usize, y: usize, z: usize| y == 9 && (z == 3 && x <= 20 || x == 20 && z >= 3);
        let mut blocks = [state("stone"); SECTION_VOLUME];
        for (i, block) in blocks.iter_mut().enumerate() {
            let p = LocalPos::from_index(i).expect("inside");
            let (x, y, z) = (p.x() as usize, p.y() as usize, p.z() as usize);
            *block = state(if open(x, y, z) {
                OPEN[x % OPEN.len()]
            } else {
                CLOSED[(x + z) % CLOSED.len()]
            });
        }
        let section = Section::from_blocks(&blocks);
        assert_eq!(links(&section), pairs(&[(West, South)]));
        assert_eq!(meshed(section), pairs(&[(West, South)]));
    }

    /// Floods every space of open blocks, one block at a time.
    fn reference(open: impl Fn(usize, usize, usize) -> bool) -> FaceLinks {
        let mut links = FaceLinks::NONE;
        let mut seen = vec![false; SECTION_VOLUME];
        let index = |[x, y, z]: [usize; 3]| (y * SIZE + z) * SIZE + x;
        for start in 0..SECTION_VOLUME {
            let from = [start % SIZE, start / (SIZE * SIZE), start / SIZE % SIZE];
            if seen[start] || !open(from[0], from[1], from[2]) {
                continue;
            }
            seen[start] = true;
            let (mut stack, mut faces) = (vec![from], 0_u8);
            while let Some(at) = stack.pop() {
                for direction in Direction::ALL {
                    let axis = direction.axis() as usize;
                    let edge = if direction.is_positive() { SIZE - 1 } else { 0 };
                    if at[axis] == edge {
                        faces |= 1 << direction.index();
                        continue;
                    }
                    let mut next = at;
                    next[axis] = if direction.is_positive() {
                        at[axis] + 1
                    } else {
                        at[axis] - 1
                    };
                    if !seen[index(next)] && open(next[0], next[1], next[2]) {
                        seen[index(next)] = true;
                        stack.push(next);
                    }
                }
            }
            links.join(faces);
        }
        links
    }
}
